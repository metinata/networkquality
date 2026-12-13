//! End-to-end tests: the real client against the built-in server, over
//! loopback. Short intervals keep each test to a few seconds.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

use networkquality::config::ConfigSource;
use networkquality::error::Error;
use networkquality::measure::{self, Direction, Mode, Options};
use networkquality::{advice, diag, report, server};

async fn local_server() -> server::Server {
    server::start(0, true)
        .await
        .expect("the test server starts")
}

fn options(config: &str) -> Options {
    let mut o = Options::new(ConfigSource::parse(config).expect("a valid configuration source"));
    o.insecure = true;
    o.local_checks = false;
    o.max_duration = Duration::from_secs(4);
    o.params.interval = Duration::from_millis(250);
    o.idle_rounds = 4;
    o
}

/// Runs one measurement at a time. A measurement loads the loopback network
/// and the CPU, so two at once slow each other down, and the timing tests
/// (such as the grade of a short queue) would fail at random.
async fn run(
    opts: &Options,
    progress: &mut dyn FnMut(&measure::Progress),
) -> networkquality::error::Result<measure::Measurement> {
    // tokio's Mutex, unlike std's, is not poisoned when a test fails.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _alone = ONE_AT_A_TIME.lock().await;
    measure::run(opts, progress).await
}

#[tokio::test(flavor = "multi_thread")]
async fn sequential_test_measures_both_directions() {
    let server = local_server().await;
    let mut progress = Vec::new();
    let m = run(&options(&server.local_config_url()), &mut |p| {
        progress.push(format!("{p:?}"))
    })
    .await
    .unwrap();

    assert_eq!(m.mode, Mode::Sequential);
    assert_eq!(m.phases.len(), 2);
    for dir in [Direction::Download, Direction::Upload] {
        let v = m.direction(dir).unwrap();
        assert!(v.goodput_bps() > 1e6, "{dir:?}: {} bit/s", v.goodput_bps());
        assert!(v.bytes() > 0 && v.flows() >= 1);
    }
    assert!(m.phases.iter().all(|p| p.summary.rpm.is_some()));
    let idle = m.idle_latency_ms().unwrap();
    assert!(idle > 0.0 && idle < 1000.0, "{idle}");
    assert_eq!(m.tls_version, "TLS 1.3");
    assert!(m.peer.ip().is_loopback());
    // No router checks on loopback.
    assert!(m.gateway.is_none() && m.router.is_none());

    assert!(progress[0].starts_with("Config"), "{progress:?}");
    assert!(progress[1].starts_with("Idle"), "{progress:?}");
    assert!(progress.iter().any(|p| p.starts_with("Load")));

    let d = diag::analyze(&m);
    assert!(d.grade.is_some());
    assert!(d.download.is_some() && d.upload.is_some() && d.combined.is_none());
    let a = advice::advise(&m, &d);
    assert!(!a.headline.is_empty());

    let summary = report::summary(&m);
    for needle in [
        "Uplink capacity: ",
        "Downlink capacity: ",
        "Uplink Responsiveness: ",
        "Downlink Responsiveness: ",
        "Idle Latency: ",
    ] {
        assert!(summary.contains(needle), "missing {needle:?} in\n{summary}");
    }
    let text = report::diagnosis(&m, &d, &a, None);
    assert!(
        text.starts_with("==== DIAGNOSIS ====\nBufferbloat: "),
        "{text}"
    );
    let verbose = report::verbose(&m, &d);
    assert!(
        verbose.contains("Protocol: HTTP/2, TLS 1.3, IPv4"),
        "{verbose}"
    );

    let json = report::json::document(&m, &d, &a, None);
    for key in [
        "base_rtt",
        "dl_throughput",
        "ul_throughput",
        "dl_responsiveness",
        "ul_responsiveness",
        "il_h2_req_resp",
        "lud_foreign_dl_h2_req_resp",
        "lud_foreign_ul_tcp_handshake_443",
        "lud_self_ul_h2_req_resp",
        "os_version",
    ] {
        assert!(json.get(key).is_some(), "missing {key}");
    }
    let back: serde_json::Value = serde_json::from_str(&report::json::to_string(&json)).unwrap();
    assert_eq!(back, json);
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_test_loads_both_directions_at_once() {
    let server = local_server().await;
    let mut opts = options(&server.local_config_url());
    opts.mode = Mode::Parallel;
    let m = run(&opts, &mut |_| {}).await.unwrap();
    assert_eq!(m.phases.len(), 1);
    assert_eq!(
        m.phases[0].directions,
        [Direction::Download, Direction::Upload]
    );
    assert!(m.direction(Direction::Upload).unwrap().goodput_bps() > 1e6);

    let d = diag::analyze(&m);
    assert!(d.combined.is_some() && d.download.is_none() && d.upload.is_none());
    let json = report::json::document(&m, &d, &advice::advise(&m, &d), None);
    assert!(json.get("responsiveness").is_some());
    assert!(json.get("lud_foreign_h2_req_resp").is_some());
    assert!(json.get("dl_responsiveness").is_none());
    assert!(report::summary(&m).contains("\nResponsiveness: "));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_direction_only() {
    let server = local_server().await;
    let mut opts = options(&server.local_config_url());
    opts.upload = false;
    opts.max_duration = Duration::from_secs(2);
    let m = run(&opts, &mut |_| {}).await.unwrap();
    assert_eq!(m.phases.len(), 1);
    assert!(m.direction(Direction::Download).is_some());
    assert!(m.direction(Direction::Upload).is_none());
    assert!(!report::summary(&m).contains("Uplink"));
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_from_a_file() {
    let server = local_server().await;
    let dir = std::env::temp_dir().join(format!("networkquality-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("nq.json");
    let base = format!("https://127.0.0.1:{}", server.port());
    let config = serde_json::json!({
        "version": 1,
        "urls": {
            "small_download_url": format!("{base}/small"),
            "large_download_url": format!("{base}/large"),
            "upload_url": format!("{base}/slurp"),
        }
    });
    std::fs::write(&path, config.to_string()).unwrap();

    let mut opts = options(path.to_str().unwrap());
    opts.download = false;
    opts.max_duration = Duration::from_secs(2);
    let m = run(&opts, &mut |_| {}).await.unwrap();
    assert!(
        m.server.config_source.ends_with("nq.json"),
        "{}",
        m.server.config_source
    );
    assert!(m.direction(Direction::Upload).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn self_signed_certificates_need_k() {
    let server = local_server().await;
    let mut opts = options(&server.local_config_url());
    opts.insecure = false;
    let err = run(&opts, &mut |_| {}).await.unwrap_err();
    assert!(matches!(err, Error::Tls { .. }), "{err}");
    assert!(err.to_string().contains("use -k"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_configuration_is_reported() {
    let server = local_server().await;
    let url = format!("https://127.0.0.1:{}/nope", server.port());
    let err = run(&options(&url), &mut |_| {}).await.unwrap_err();
    assert!(matches!(err, Error::Status { status: 404, .. }), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_ports_are_reported() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("https://127.0.0.1:{port}/.well-known/nq");
    let err = run(&options(&url), &mut |_| {}).await.unwrap_err();
    assert!(matches!(err, Error::Connect { .. }), "{err}");
    assert_eq!(err.exit_code(), 1);
}

/// A line so full that new connections no longer get through, as when a
/// handshake waits in a bloated queue for longer than the client allows. The
/// proxy relays at full speed until the server has sent `after` bytes through
/// it; from then on it takes new connections but sends them nowhere.
async fn jam_after(target: SocketAddr, after: u64) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let carried = Arc::new(AtomicU64::new(0));
    tokio::spawn(async move {
        let mut stuck = Vec::new();
        while let Ok((client, _)) = listener.accept().await {
            if carried.load(Ordering::Relaxed) >= after {
                stuck.push(client);
                continue;
            }
            let carried = carried.clone();
            tokio::spawn(async move {
                let Ok(server) = TcpStream::connect(target).await else {
                    return;
                };
                let (mut from_client, mut to_client) = client.into_split();
                let (mut from_server, mut to_server) = server.into_split();
                let up = async move {
                    let _ = tokio::io::copy(&mut from_client, &mut to_server).await;
                    let _ = to_server.shutdown().await;
                };
                let down = async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    while let Ok(n) = from_server.read(&mut buf).await {
                        if n == 0 || to_client.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                        carried.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    let _ = to_client.shutdown().await;
                };
                tokio::join!(up, down);
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_too_full_for_new_connections_is_still_measured() {
    // After the first megabyte, no new connection gets through: neither the
    // load connections added later nor the probes. The test must carry on
    // with the connection it has, and count the stuck probes as slow ones,
    // not end in an error or leave them out.
    let server = local_server().await;
    let target = SocketAddr::from(([127, 0, 0, 1], server.port()));
    let proxy = jam_after(target, 1 << 20).await;
    let mut opts = options(&format!(
        "https://127.0.0.1:{}/.well-known/nq",
        proxy.port()
    ));
    opts.upload = false;
    // Longer than the 10 seconds a handshake may take.
    opts.max_duration = Duration::from_secs(12);
    let m = run(&opts, &mut |_| {}).await.expect("the test carries on");

    let v = m.direction(Direction::Download).unwrap();
    assert!(v.flows() <= 2, "{} connections got through", v.flows());
    assert!(v.goodput_bps() > 1e6, "{} bit/s", v.goodput_bps());
    let d = diag::analyze(&m);
    let down = d.download.as_ref().expect("a download diagnosis");
    assert!(down.at_least && down.loaded_ms > 2000.0, "{down:?}");
    assert_eq!(down.grade, diag::Grade::F);
}

/// A slow uplink with a queue, as at a home router. What clients send waits
/// in one first-in-first-out queue of `queue` bytes, shared by all
/// connections, and leaves it at `rate` bytes per second. What the server
/// sends passes at full speed. A full queue stops the senders, as a full TCP
/// window would.
#[derive(Clone)]
struct Uplink {
    rate: f64,
    queue: f64,
    /// When the last byte booked so far leaves the queue.
    free_at: Arc<Mutex<Instant>>,
}

impl Uplink {
    /// Starts a proxy in front of `target` and returns its address.
    async fn start(target: SocketAddr, rate: f64, queue: usize) -> SocketAddr {
        let link = Uplink {
            rate,
            queue: queue as f64,
            free_at: Arc::new(Mutex::new(Instant::now())),
        };
        let socket = TcpSocket::new_v4().unwrap();
        // Data waiting outside the queue stays a few kilobytes per connection.
        socket.set_recv_buffer_size(4 * 1024).unwrap();
        socket.bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        let listener = socket.listen(64).unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                tokio::spawn(link.clone().relay(client, target));
            }
        });
        addr
    }

    /// Queues n bytes and returns when they will have left the queue; waits
    /// while the queue has no room for them.
    async fn book(&self, n: usize) -> Instant {
        let n = n as f64;
        loop {
            let wait = {
                let mut free_at = self.free_at.lock().unwrap();
                let now = Instant::now();
                let queued = free_at.saturating_duration_since(now).as_secs_f64() * self.rate;
                if queued + n <= self.queue.max(n) {
                    *free_at = (*free_at).max(now) + Duration::from_secs_f64(n / self.rate);
                    return *free_at;
                }
                Duration::from_secs_f64((queued + n - self.queue) / self.rate)
            };
            tokio::time::sleep(wait).await;
        }
    }

    async fn relay(self, client: TcpStream, target: SocketAddr) {
        let Ok(server) = TcpStream::connect(target).await else {
            return;
        };
        let (mut from_client, mut to_client) = client.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        let (queued, mut leaving) = tokio::sync::mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
        let up = async move {
            let mut buf = vec![0u8; 4 * 1024];
            while let Ok(n) = from_client.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let leaves = self.book(n).await;
                if queued.send((leaves, buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        };
        let deliver = async move {
            while let Some((leaves, data)) = leaving.recv().await {
                tokio::time::sleep_until(leaves.into()).await;
                if to_server.write_all(&data).await.is_err() {
                    break;
                }
            }
            let _ = to_server.shutdown().await;
        };
        let down = async move {
            let _ = tokio::io::copy(&mut from_server, &mut to_client).await;
            let _ = to_client.shutdown().await;
        };
        tokio::join!(up, deliver, down);
    }
}

/// 16 Mbit/s, in bytes per second.
const UPLINK_RATE: f64 = 2_000_000.0;

/// Whether the operating system reports the bytes the server has
/// acknowledged. Elsewhere (macOS), an upload is counted as it is handed to
/// HTTP/2, which includes what waits in buffers on this computer: there it
/// reads high, by an amount that depends on the system, and the results say
/// so in a note.
const ACK_COUNTS: bool = cfg!(any(target_os = "linux", target_os = "android", windows));

/// Checks that the note about an upload counted at the hand-over appears
/// exactly where acknowledged bytes cannot be read.
fn check_upload_note(d: &diag::Diagnosis) {
    assert_eq!(
        d.notes.contains(&diag::Note::UploadFromBody),
        !ACK_COUNTS,
        "{:?}",
        d.notes
    );
}

/// An upload-only test through an [`Uplink`] with a queue of `queue` bytes.
async fn upload_through(queue: usize) -> measure::Measurement {
    let server = local_server().await;
    let target = SocketAddr::from(([127, 0, 0, 1], server.port()));
    let proxy = Uplink::start(target, UPLINK_RATE, queue).await;
    let mut opts = options(&format!(
        "https://127.0.0.1:{}/.well-known/nq",
        proxy.port()
    ));
    opts.download = false;
    opts.max_duration = Duration::from_secs(5);
    run(&opts, &mut |_| {}).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_speed_is_right_on_a_slow_uplink() {
    // Each new upload connection fills buffers on this computer at once
    // (HTTP/2, TLS, the socket); counting those bytes as sent would add them
    // to the speed of every interval in which a connection opens.
    // 64 KB is 32 ms of queue: enough to keep the link busy across a coarse
    // timer tick (15.6 ms on Windows by default).
    let m = upload_through(64 * 1024).await;
    let measured = m.direction(Direction::Upload).unwrap().goodput_bps();
    let link = UPLINK_RATE * 8.0;
    let most = if ACK_COUNTS { 1.10 } else { f64::INFINITY };
    assert!(
        measured > 0.85 * link && measured < most * link,
        "measured {:.2} Mbit/s on a {:.2} Mbit/s uplink",
        measured / 1e6,
        link / 1e6
    );
    check_upload_note(&diag::analyze(&m));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bloated_uplink_gets_a_bad_grade_and_shaper_speeds() {
    // 1.5 MB at 2 MB/s: 750 ms of queue, as in a modem with a big buffer. A
    // probe's TLS handshake and its request each wait the full queue, its TCP
    // handshake ends at the proxy: about two thirds of 750 ms on average.
    let mut m = upload_through(1_500_000).await;
    // The proxy on this computer stands in for an internet line: diagnose it
    // as one (a server on the local network gets advice for that network).
    m.peer = "203.0.113.10:443".parse().unwrap();
    let d = diag::analyze(&m);
    let up = d.upload.as_ref().expect("an upload diagnosis");
    assert!(up.added_ms > 300.0, "added {} ms", up.added_ms);
    assert!(
        matches!(up.grade, diag::Grade::D | diag::Grade::F),
        "{:?}",
        up.grade
    );
    assert_eq!(d.grade, Some(up.grade));

    // The advice sets the shaper below the measured speed.
    let a = advice::advise(&m, &d);
    let rates = a
        .steps
        .iter()
        .find_map(|s| s.rates.as_ref())
        .expect("shaper speeds in the advice");
    let measured = m.direction(Direction::Upload).unwrap().goodput_bps() / 1e6;
    let shaper = rates.upload_mbps.expect("an upload speed");
    assert!(
        shaper < measured && shaper > 0.8 * measured,
        "shaper {shaper} Mbit/s for a measured {measured} Mbit/s"
    );
    if ACK_COUNTS {
        assert!(
            measured < 1.2 * UPLINK_RATE * 8.0 / 1e6,
            "measured {measured} Mbit/s"
        );
    }
    check_upload_note(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_queue_gets_a_good_grade() {
    // 48 KB at 2 MB/s: 24 ms of queue, short as with SQM, but longer than a
    // coarse timer tick so that the link stays busy.
    let m = upload_through(48 * 1024).await;
    let d = diag::analyze(&m);
    let up = d.upload.as_ref().expect("an upload diagnosis");
    assert!(
        matches!(
            up.grade,
            diag::Grade::APlus | diag::Grade::A | diag::Grade::B
        ),
        "{:?}: added {} ms",
        up.grade,
        up.added_ms
    );
}
