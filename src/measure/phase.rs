//! Drives the network for one load phase and for the idle measurement.
//!
//! The algorithm itself is in [`super::controller`]; this file opens the
//! load connections, sends the probes at the right rate and feeds the
//! results to the controller once per interval.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::Uri;
use http_body_util::BodyExt;
use hyper::client::conn::http2::SendRequest;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;

use super::controller::{Controller, Decision, ForeignSample, Params, ProbeSet, Summary};
use super::{Direction, LoadProgress};
use crate::config::TestConfig;
use crate::error::{Error, Result};
use crate::net::body::UploadBody;
use crate::net::meter::AckMeter;
use crate::net::{self, Connector, Purpose, ReqBody};

/// A probe that takes longer than this is abandoned (and not counted).
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Probes still running at once; protects against piling up when a heavily
/// bloated link makes every probe take seconds.
const MAX_PROBES_IN_FLIGHT: usize = 64;
/// Probe rate before the first interval has measured the capacity.
const INITIAL_PAIRS_PER_SEC: f64 = 4.0;

/// What every phase of one test shares.
pub(crate) struct Shared {
    pub connector: Arc<Connector>,
    pub addr: SocketAddr,
    pub config: TestConfig,
    pub params: Params,
    pub upload_chunk: Bytes,
    /// The start of the whole test; all offsets are measured from it.
    pub t0: Instant,
}

impl Shared {
    pub fn offset(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.t0)
    }
}

pub(crate) fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// One foreign probe: a new connection, timed handshakes, then a GET of the
/// small object (§5.3).
pub(crate) async fn foreign_probe(shared: &Shared) -> Result<ForeignSample> {
    let conn = shared
        .connector
        .connect(shared.addr, Purpose::Probe)
        .await?;
    let mut sender = conn.sender.clone();
    let started = Instant::now();
    let resp = sender.send_request(net::get(&shared.config.small)).await?;
    net::check_status(&resp, &shared.config.small)?;
    net::read_body(resp.into_body(), 64 * 1024).await?;
    let http = started.elapsed();
    Ok(ForeignSample {
        tcp_ms: ms(conn.timings.tcp),
        tls_ms: ms(conn.timings.tls_per_rtt()),
        http_ms: ms(http),
    })
}

/// One self probe: a GET of the small object on an existing connection.
pub(crate) async fn self_probe(mut sender: SendRequest<ReqBody>, small: Uri) -> Result<f64> {
    let started = Instant::now();
    let resp = sender.send_request(net::get(&small)).await?;
    net::check_status(&resp, &small)?;
    net::read_body(resp.into_body(), 64 * 1024).await?;
    Ok(ms(started.elapsed()))
}

/// The bytes one load connection has moved.
struct LoadBytes {
    /// Counted from the body: received for a download, handed to HTTP/2 for
    /// an upload.
    counted: Arc<AtomicU64>,
    /// For an upload, the bytes the server has acknowledged, where the
    /// system reports them: these leave out what still waits in buffers on
    /// this computer (see [`crate::net::meter`]).
    meter: Option<AckMeter>,
}

impl LoadBytes {
    fn get(&mut self) -> u64 {
        match &mut self.meter {
            Some(meter) => meter.acked(),
            None => self.counted.load(Ordering::Relaxed),
        }
    }
}

/// A load-generating connection: downloads the large object again and again,
/// or uploads an endless body, counting the bytes.
async fn load_connection(
    shared: Arc<Shared>,
    direction: Direction,
    track: usize,
    events: mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let purpose = match direction {
        Direction::Download => Purpose::Download,
        Direction::Upload => Purpose::Upload,
    };
    let mut conn = shared.connector.connect(shared.addr, purpose).await?;
    let counter = Arc::new(AtomicU64::new(0));
    let _ = events.send(Event::Connected {
        track,
        sender: conn.sender.clone(),
        bytes: LoadBytes {
            counted: counter.clone(),
            meter: conn.meter.take(),
        },
    });
    let mut sender = conn.sender.clone();
    loop {
        match direction {
            Direction::Download => {
                let uri = &shared.config.large;
                let resp = sender.send_request(net::get(uri)).await?;
                net::check_status(&resp, uri)?;
                let mut body = resp.into_body();
                while let Some(frame) = body.frame().await {
                    if let Some(data) = frame?.data_ref() {
                        counter.fetch_add(data.len() as u64, Ordering::Relaxed);
                    }
                }
                // The object ended; ask for it again on the same connection.
            }
            Direction::Upload => {
                let uri = &shared.config.upload;
                let body = UploadBody::new(shared.upload_chunk.clone(), counter.clone()).boxed();
                let resp = sender.send_request(net::post(uri, body)).await?;
                net::check_status(&resp, uri)?;
                let _ = net::read_body(resp.into_body(), 1 << 20).await;
                // The server ended this upload early; start another one.
            }
        }
    }
}

enum Event {
    Connected {
        track: usize,
        sender: SendRequest<ReqBody>,
        bytes: LoadBytes,
    },
    Foreign(u64, ForeignSample),
    /// A foreign probe ran into [`PROBE_TIMEOUT`], or its connection did not
    /// get through the TCP or TLS handshake in time.
    ForeignTimedOut(u64),
    /// A foreign probe failed: it says nothing about latency.
    ForeignFailed(u64),
    SelfProbe(f64),
}

/// A foreign probe that did not finish: given up (at [`PROBE_TIMEOUT`], or
/// when its handshake took too long), or still running when the phase ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unfinished {
    /// Offset from the start of the test.
    pub started: Duration,
    /// When it was given up: the timeout, or the end of the phase.
    pub ended: Duration,
}

impl Unfinished {
    /// The least its round trip can be, in milliseconds: a quarter of the
    /// time it ran. A probe waits for three or four round trips (TCP, TLS,
    /// which takes two with TLS 1.2 or a retried handshake, and HTTP), and
    /// its round trip is their average, so a quarter never overstates it.
    pub fn rtt_at_least_ms(&self) -> f64 {
        ms(self.ended.saturating_sub(self.started)) / 4.0
    }
}

/// The outcome of one load phase.
#[derive(Debug, Clone)]
pub struct PhaseOutput {
    pub directions: Vec<Direction>,
    pub summary: Summary,
    /// Load connections per direction that got through and carried load.
    pub flows: Vec<usize>,
    /// Bytes moved per direction.
    pub bytes: Vec<u64>,
    /// Every probe that completed during the phase.
    pub all_probes: ProbeSet,
    /// Foreign probes that did not finish. On a badly bloated line, probes
    /// can take longer than the phase; they must not drop out of the result.
    pub unfinished: Vec<Unfinished>,
    /// Offsets from the start of the test.
    pub started: Duration,
    pub ended: Duration,
    /// Start of the final MAD intervals (the working conditions).
    pub window_started: Duration,
    /// The upload was counted as it was handed to HTTP/2, because the system
    /// does not report the bytes the server has acknowledged: it may read
    /// high (see [`crate::net::meter`]).
    pub upload_from_body: bool,
}

impl PhaseOutput {
    pub fn duration(&self) -> Duration {
        self.ended.saturating_sub(self.started)
    }

    pub fn track(&self, direction: Direction) -> Option<usize> {
        self.directions.iter().position(|d| *d == direction)
    }
}

/// Runs one load phase in the given directions (one: sequential mode, two:
/// parallel mode) until the controller is done or `max` has passed.
pub(crate) async fn run_phase(
    shared: &Arc<Shared>,
    directions: &[Direction],
    max: Duration,
    progress: &mut dyn FnMut(&LoadProgress),
) -> Result<PhaseOutput> {
    let p = shared.params.clone();
    let started = Instant::now();
    let n = directions.len();
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    // Kept until the phase ends, also for connections that have closed: the
    // bytes they moved still count.
    let mut loads: Vec<Vec<LoadBytes>> = (0..n).map(|_| Vec::new()).collect();
    let read_totals = |loads: &mut [Vec<LoadBytes>]| -> Vec<u64> {
        loads
            .iter_mut()
            .map(|track| track.iter_mut().map(LoadBytes::get).sum())
            .collect()
    };
    let mut senders: Vec<Vec<SendRequest<ReqBody>>> = vec![Vec::new(); n];
    // Load connections started per direction, less those that failed.
    let mut flows = vec![0usize; n];
    // Directions that add no more load connections: a new one did not get
    // through its handshake in time (see below).
    let mut full = vec![false; n];
    let mut load: JoinSet<(usize, Result<()>)> = JoinSet::new();
    let mut probes: JoinSet<()> = JoinSet::new();
    let mut controller = Controller::new(p.clone(), n);
    let mut all = ProbeSet::default();
    let mut rng = Rng::seeded();
    let mut upload_from_body = false;
    // Foreign probes in flight, by id, with their start; and those given up.
    let mut foreign_started: std::collections::HashMap<u64, Instant> = Default::default();
    let mut next_foreign = 0u64;
    let mut unfinished = Vec::new();

    let spawn_load = |load: &mut JoinSet<(usize, Result<()>)>, k: usize| {
        let connection = load_connection(shared.clone(), directions[k], k, tx.clone());
        load.spawn(async move { (k, connection.await) });
    };
    for (k, flow) in flows.iter_mut().enumerate() {
        for _ in 0..p.initial_connections.min(p.max_connections) {
            spawn_load(&mut load, k);
            *flow += 1;
        }
    }

    let mut ticker = tokio::time::interval_at((started + p.interval).into(), p.interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_tick = started;
    let mut last_totals = vec![0u64; n];
    let mut interval_starts = vec![shared.offset(started)];
    let mut pairs_per_sec = INITIAL_PAIRS_PER_SEC.min(p.max_probe_pairs_per_sec.max(1.0));
    let probe_timer = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(probe_timer);
    let mut foreign_next = true;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let now = Instant::now();
                let secs = (now - last_tick).as_secs_f64();
                last_tick = now;
                let totals = read_totals(&mut loads);
                let bytes: Vec<u64> = totals.iter().zip(&last_totals).map(|(t, l)| t.saturating_sub(*l)).collect();
                last_totals = totals.clone();
                let decision = controller.end_interval(&bytes, secs);
                interval_starts.push(shared.offset(now));

                let goodput: Vec<f64> = (0..n).map(|k| controller.current_goodput_bps(k)).collect();
                progress(&LoadProgress {
                    directions: directions.to_vec(),
                    goodput_bps: goodput.clone(),
                    bytes: totals,
                    flows: connected(&loads),
                    rpm: controller.current_rpm().map(|r| r.rpm),
                    elapsed: now - started,
                });

                if decision == Decision::Done || now - started >= max {
                    break;
                }
                for (k, flow) in flows.iter_mut().enumerate() {
                    if full[k] {
                        continue;
                    }
                    let add = p.connections_per_interval.min(p.max_connections.saturating_sub(*flow));
                    for _ in 0..add {
                        spawn_load(&mut load, k);
                        *flow += 1;
                    }
                }
                pairs_per_sec = p.probe_pairs_per_sec(goodput.iter().sum());
            }
            () = &mut probe_timer => {
                // Foreign and self probes alternate, evenly spread (§5.3).
                // The next one is due a gap after this one was due, not after
                // it fired, so small delays do not add up and lower the rate;
                // after a long delay, probing carries on from now.
                let gap = Duration::from_secs_f64(1.0 / (2.0 * pairs_per_sec));
                let due = probe_timer.deadline() + gap;
                probe_timer.as_mut().reset(due.max(tokio::time::Instant::now()));
                if probes.len() < MAX_PROBES_IN_FLIGHT {
                    if foreign_next {
                        let shared = shared.clone();
                        let tx = tx.clone();
                        let id = next_foreign;
                        next_foreign += 1;
                        foreign_started.insert(id, Instant::now());
                        probes.spawn(async move {
                            let outcome = tokio::time::timeout(PROBE_TIMEOUT, foreign_probe(&shared)).await;
                            let _ = tx.send(foreign_event(id, outcome.ok()));
                        });
                    } else if let Some(sender) = pick_sender(&mut senders, &mut rng) {
                        let small = shared.config.small.clone();
                        let tx = tx.clone();
                        probes.spawn(async move {
                            if let Ok(Ok(ms)) = tokio::time::timeout(PROBE_TIMEOUT, self_probe(sender, small)).await {
                                let _ = tx.send(Event::SelfProbe(ms));
                            }
                        });
                    }
                }
                foreign_next = !foreign_next;
            }
            Some(event) = rx.recv() => match event {
                Event::Connected { track, sender, bytes } => {
                    if directions[track] == Direction::Upload && bytes.meter.is_none() {
                        upload_from_body = true;
                    }
                    senders[track].push(sender);
                    loads[track].push(bytes);
                }
                Event::Foreign(id, s) => {
                    foreign_started.remove(&id);
                    controller.record_foreign(s);
                    all.foreign.push(s);
                }
                Event::ForeignTimedOut(id) => {
                    if let Some(at) = foreign_started.remove(&id) {
                        unfinished.push(Unfinished {
                            started: shared.offset(at),
                            ended: shared.offset(Instant::now()),
                        });
                    }
                }
                Event::ForeignFailed(id) => {
                    foreign_started.remove(&id);
                }
                Event::SelfProbe(ms) => {
                    controller.record_self(ms);
                    all.self_ms.push(ms);
                }
            },
            Some(done) = load.join_next() => match done {
                Ok((_, Ok(()))) => {}
                // On a badly bloated line, a new connection can wait in the
                // queue for longer than its handshake may take. That is what
                // the test measures, not a reason to stop it: the direction
                // carries on with the connections it has, and adds none, as
                // the line is full.
                Ok((track, Err(e))) if e.is_timeout() && carries_load(&senders[track]) => {
                    flows[track] -= 1;
                    full[track] = true;
                }
                Ok((_, Err(e))) => return Err(load_error(e)),
                Err(e) if e.is_cancelled() => {}
                Err(e) => return Err(Error::LoadFailed(e.to_string())),
            },
            Some(_) = probes.join_next(), if !probes.is_empty() => {}
        }
    }
    load.abort_all();
    probes.abort_all();
    let ended = shared.offset(Instant::now());
    // Probes that finished or failed after the last interval closed are not
    // unfinished; one that timed out just now stays in the list.
    while let Ok(event) = rx.try_recv() {
        if let Event::Foreign(id, _) | Event::ForeignFailed(id) = event {
            foreign_started.remove(&id);
        }
    }
    unfinished.extend(foreign_started.into_values().map(|at| Unfinished {
        started: shared.offset(at),
        ended,
    }));
    unfinished.sort_by_key(|u| u.started);

    let summary = controller.finish();
    let window_started = interval_starts
        .get(summary.window_first_interval)
        .copied()
        .unwrap_or_default();
    Ok(PhaseOutput {
        directions: directions.to_vec(),
        summary,
        flows: connected(&loads),
        bytes: read_totals(&mut loads),
        all_probes: all,
        unfinished,
        started: shared.offset(started),
        ended,
        window_started,
        upload_from_body,
    })
}

/// Errors the user should see as they are (a busy server, a TLS problem)
/// stay as they are; others are reported as a failed load connection.
fn load_error(e: Error) -> Error {
    match e {
        Error::Status { .. }
        | Error::Tls { .. }
        | Error::NoHttp2 { .. }
        | Error::Connect { .. }
        | Error::Timeout { .. }
        | Error::Interface(_) => e,
        other => Error::LoadFailed(other.to_string()),
    }
}

/// What a foreign probe's outcome says; `None` when it ran into
/// [`PROBE_TIMEOUT`].
fn foreign_event(id: u64, outcome: Option<Result<ForeignSample>>) -> Event {
    match outcome {
        Some(Ok(s)) => Event::Foreign(id, s),
        // A handshake that took too long is a slow probe, the very thing
        // to measure, not a failed one.
        Some(Err(e)) if e.is_timeout() => Event::ForeignTimedOut(id),
        Some(Err(_)) => Event::ForeignFailed(id),
        None => Event::ForeignTimedOut(id),
    }
}

/// Load connections per direction that got through: those that closed since
/// still count, for the load they carried.
fn connected(loads: &[Vec<LoadBytes>]) -> Vec<usize> {
    loads.iter().map(Vec::len).collect()
}

/// Whether a direction still has an open load connection.
fn carries_load(senders: &[SendRequest<ReqBody>]) -> bool {
    senders.iter().any(|s| !s.is_closed())
}

/// A random open load connection for a self probe (§5.3: "a randomly
/// selected load-generating connection").
fn pick_sender(
    senders: &mut [Vec<SendRequest<ReqBody>>],
    rng: &mut Rng,
) -> Option<SendRequest<ReqBody>> {
    for list in senders.iter_mut() {
        list.retain(|s| !s.is_closed());
    }
    let total: usize = senders.iter().map(Vec::len).sum();
    if total == 0 {
        return None;
    }
    let mut pick = rng.below(total);
    for list in senders.iter() {
        if pick < list.len() {
            return Some(list[pick].clone());
        }
        pick -= list.len();
    }
    None
}

/// The idle measurement before any load: foreign probes and GETs on an
/// already open ("warm") connection, started every 100 ms.
#[derive(Debug, Clone, Default)]
pub struct IdleOutput {
    pub foreign: Vec<ForeignSample>,
    /// GET latency on the warm connection: one network round trip plus
    /// server time, the cleanest baseline.
    pub warm_ms: Vec<f64>,
    pub started: Duration,
    pub ended: Duration,
}

pub(crate) async fn run_idle(
    shared: &Arc<Shared>,
    warm: SendRequest<ReqBody>,
    rounds: usize,
) -> Result<IdleOutput> {
    let started = Instant::now();
    let mut tasks: JoinSet<(usize, Option<ForeignSample>, Option<f64>)> = JoinSet::new();
    for i in 0..rounds {
        let shared = shared.clone();
        let warm = warm.clone();
        tasks.spawn(async move {
            tokio::time::sleep(Duration::from_millis(100) * i as u32).await;
            let small = shared.config.small.clone();
            let (f, s) = tokio::join!(
                tokio::time::timeout(PROBE_TIMEOUT, foreign_probe(&shared)),
                tokio::time::timeout(PROBE_TIMEOUT, self_probe(warm, small)),
            );
            (i, f.ok().and_then(|r| r.ok()), s.ok().and_then(|r| r.ok()))
        });
    }
    let mut results = Vec::with_capacity(rounds);
    let mut first_error = None;
    while let Some(done) = tasks.join_next().await {
        if let Ok(r) = done {
            results.push(r);
        }
    }
    results.sort_by_key(|r| r.0);
    let mut out = IdleOutput {
        started: shared.offset(started),
        ..IdleOutput::default()
    };
    for (_, f, s) in results {
        out.foreign.extend(f);
        out.warm_ms.extend(s);
    }
    if out.foreign.is_empty() {
        // Repeat one probe to report why it fails. A server that never
        // answers must not hang the test here.
        if let Ok(Err(e)) = tokio::time::timeout(PROBE_TIMEOUT, foreign_probe(shared)).await {
            first_error = Some(e);
        }
        return Err(first_error.unwrap_or_else(|| {
            Error::Measurement("Could not measure the idle latency: every probe timed out.".into())
        }));
    }
    out.ended = shared.offset(Instant::now());
    Ok(out)
}

/// xorshift64*, seeded from the clock; picks the self-probe connection.
struct Rng(u64);

impl Rng {
    fn seeded() -> Rng {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Rng(nanos | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_whose_handshake_times_out_did_not_finish() {
        let timeout = Error::Timeout {
            target: "x.test (192.0.2.1:443)".into(),
            step: "connect",
            limit: Duration::from_secs(10),
        };
        assert!(matches!(
            foreign_event(1, Some(Err(timeout))),
            Event::ForeignTimedOut(1)
        ));
        assert!(matches!(foreign_event(2, None), Event::ForeignTimedOut(2)));
        // A refused connection says nothing about the delay.
        let refused = Error::Connect {
            target: "x.test".into(),
            detail: "refused".into(),
        };
        assert!(matches!(
            foreign_event(3, Some(Err(refused))),
            Event::ForeignFailed(3)
        ));
        let sample = ForeignSample {
            tcp_ms: 10.0,
            tls_ms: 10.0,
            http_ms: 10.0,
        };
        assert!(matches!(
            foreign_event(4, Some(Ok(sample))),
            Event::Foreign(4, _)
        ));
    }
}
