//! Pings the default gateway (the router) throughout the test.
//!
//! If latency to the internet rises under load but latency to the router
//! does not, the queue is beyond the router: in the modem or at the ISP,
//! which Smart Queue Management fixes. If latency to the router rises too,
//! the queue is between this computer and the router (Wi-Fi, mostly), which
//! no router setting for the internet line can fix.

use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::icmp::IcmpPinger;
use crate::stats;

/// Ten pings per second.
const PING_INTERVAL: Duration = Duration::from_millis(100);
/// A ping waits this long for its answer.
pub const PING_TIMEOUT: Duration = Duration::from_millis(1500);
/// Threads that ping in turns: each sends a ping every `TURNS` intervals
/// (2 s), one interval after the thread before it, so that together they
/// send ten a second. A ping has [`PING_TIMEOUT`] for its answer, well within
/// a thread's turn, so a slow or lost answer holds up no other ping: every
/// part of the test gets its ten pings a second, however the router answers.
const TURNS: u32 = 20;
/// Fewer idle pings than this cannot tell how many the router leaves
/// unanswered.
const MIN_IDLE_PINGS: usize = 5;
/// After the load, the line is given this long to drain before its pings
/// count as idle ones.
pub const DRAIN: Duration = Duration::from_millis(500);
/// How long a router that left pings unanswered is pinged on after the load:
/// [`DRAIN`], then 1.5 s of idle pings (see [`GatewayTrace::idle_loss`]).
pub const AFTER_LOAD: Duration = Duration::from_secs(2);
/// Ports tried when the router does not answer ICMP.
const TCP_PORTS: [u16; 3] = [80, 443, 53];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PingMethod {
    Icmp,
    Tcp(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PingSample {
    /// When the ping was sent, from the start of the test.
    pub at: Duration,
    /// Round trip in milliseconds; `None` if no answer came.
    pub rtt_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayTrace {
    pub gateway: IpAddr,
    /// `None` if the router answered neither ping nor TCP.
    pub method: Option<PingMethod>,
    pub samples: Vec<PingSample>,
}

impl GatewayTrace {
    /// Round trips of answered pings sent in `[from, to)`.
    pub fn rtts(&self, from: Duration, to: Duration) -> Vec<f64> {
        self.samples
            .iter()
            .filter(|s| s.at >= from && s.at < to)
            .filter_map(|s| s.rtt_ms)
            .collect()
    }

    /// The share of pings the router leaves unanswered while the line is
    /// idle, for [`Self::window_rtts`]. Some routers answer only so many
    /// pings a second, often after a first burst, so the share is taken
    /// twice: from the pings sent before the load (before `until`), and from
    /// those sent after it (from `after`), when such a burst is long used up.
    /// The larger share counts. Each is smoothed, as if one more ping had
    /// been lost and one more answered, so that a router that answered a
    /// dozen pings is not taken to never lose one. `None` if neither period
    /// has enough pings to tell.
    pub fn idle_loss(&self, until: Duration, after: Duration) -> Option<f64> {
        let share = |pings: Vec<&PingSample>| {
            (pings.len() >= MIN_IDLE_PINGS).then(|| {
                let lost = pings.iter().filter(|s| s.rtt_ms.is_none()).count();
                (lost as f64 + 1.0) / (pings.len() as f64 + 2.0)
            })
        };
        let before = share(self.samples.iter().filter(|s| s.at < until).collect());
        let later = share(self.samples.iter().filter(|s| s.at >= after).collect());
        before.into_iter().chain(later).reduce(f64::max)
    }

    /// Round trips of every ping sent in `[from, to)`, where unanswered pings
    /// can count as the timeout. Under load a lost ping is as much a sign of
    /// a congested link as a slow answer, and leaving it out would make a
    /// struggling router look fast. But a router that limits its answers, or
    /// a link that loses a packet now and then, loses pings when idle too,
    /// and that is no queue. So lost pings count only when there are clearly
    /// more than `idle_loss` (see [`Self::idle_loss`]) leads one to expect,
    /// by over two standard deviations; then those beyond the expected
    /// number count. Without an idle share, every lost ping counts.
    pub fn window_rtts(&self, from: Duration, to: Duration, idle_loss: Option<f64>) -> Vec<f64> {
        let window: Vec<Option<f64>> = self
            .samples
            .iter()
            .filter(|s| s.at >= from && s.at < to)
            .map(|s| s.rtt_ms)
            .collect();
        let lost = window.iter().filter(|r| r.is_none()).count();
        let counted = match idle_loss {
            None => lost,
            Some(share) => {
                let expected = share * window.len() as f64;
                let margin = 2.0 * (expected * (1.0 - share)).sqrt();
                if lost as f64 > expected + margin {
                    lost.saturating_sub(expected.round() as usize)
                } else {
                    0
                }
            }
        };
        let timeout = PING_TIMEOUT.as_secs_f64() * 1000.0;
        window
            .iter()
            .flatten()
            .copied()
            .chain(std::iter::repeat_n(timeout, counted))
            .collect()
    }

    /// The router's idle latency: the median of the pings before `until`
    /// (the start of the first load phase), or, if fewer than three were
    /// answered before it, the fastest answer of the whole test (load only
    /// ever adds to a round trip).
    pub fn baseline_ms(&self, until: Duration) -> Option<f64> {
        let before = self.rtts(Duration::ZERO, until);
        if before.len() >= 3 {
            return stats::median(&before);
        }
        self.samples
            .iter()
            .filter_map(|s| s.rtt_ms)
            .min_by(f64::total_cmp)
    }
}

/// Background threads pinging the gateway until stopped.
pub struct Pinger {
    stop: Arc<Stop>,
    trace: Arc<Mutex<GatewayTrace>>,
    thread: Option<JoinHandle<()>>,
}

impl Pinger {
    pub fn start(gateway: IpAddr, t0: Instant) -> Pinger {
        let stop = Arc::new(Stop::default());
        let trace = Arc::new(Mutex::new(GatewayTrace {
            gateway,
            method: None,
            samples: Vec::new(),
        }));
        let (thread_stop, thread_trace) = (stop.clone(), trace.clone());
        let thread = std::thread::Builder::new()
            .name("gateway-ping".into())
            .spawn(move || run(gateway, t0, &thread_stop, &thread_trace))
            .ok();
        Pinger {
            stop,
            trace,
            thread,
        }
    }

    /// True if a ping has gone unanswered so far.
    pub fn has_lost_pings(&self) -> bool {
        self.trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .samples
            .iter()
            .any(|s| s.rtt_ms.is_none())
    }

    /// Stops pinging and returns what was measured, once the pings in flight
    /// have their answer or have timed out, which takes at most
    /// [`PING_TIMEOUT`]: on a congested link the last pings are the slow ones,
    /// and leaving them out would make the router look faster than it was.
    pub fn stop(mut self) -> GatewayTrace {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let mut trace = self
            .trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // The threads record each ping when it is answered or times out.
        trace.samples.sort_by_key(|s| s.at);
        trace
    }
}

impl Drop for Pinger {
    /// Also stops the threads when a test fails before [`Pinger::stop`];
    /// they end on their own once their pings are answered or time out.
    fn drop(&mut self) {
        self.stop.set();
    }
}

/// Tells the threads to stop, and wakes those waiting for their turn.
#[derive(Default)]
struct Stop {
    stopped: Mutex<bool>,
    wake: Condvar,
}

impl Stop {
    fn set(&self) {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    fn is_set(&self) -> bool {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `deadline`; true if told to stop first.
    fn wait_until(&self, deadline: Instant) -> bool {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        while !*stopped {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            stopped = match self.wake.wait_timeout(stopped, left) {
                Ok((guard, _)) => guard,
                Err(e) => e.into_inner().0,
            };
        }
        true
    }
}

/// One ping: its round trip, or `None` without an answer in time.
trait Probe: Send + 'static {
    fn probe(&mut self) -> Option<Duration>;
}

enum Prober {
    Icmp(IcmpPinger),
    Tcp(SocketAddr),
}

impl Prober {
    /// A prober of the kind [`choose`] found, for another thread.
    fn new(method: PingMethod, gateway: IpAddr) -> Option<Prober> {
        match (method, gateway) {
            (PingMethod::Icmp, IpAddr::V4(v4)) => IcmpPinger::new(v4).map(Prober::Icmp),
            (PingMethod::Icmp, IpAddr::V6(_)) => None,
            (PingMethod::Tcp(port), _) => Some(Prober::Tcp(SocketAddr::new(gateway, port))),
        }
    }
}

impl Probe for Prober {
    fn probe(&mut self) -> Option<Duration> {
        match self {
            Prober::Icmp(p) => p.ping(PING_TIMEOUT),
            Prober::Tcp(addr) => tcp_ping(*addr, PING_TIMEOUT),
        }
    }
}

/// Times a TCP handshake. A refused connection (RST) is also one round
/// trip, except on Windows, which retries refused connections internally.
fn tcp_ping(addr: SocketAddr, timeout: Duration) -> Option<Duration> {
    let started = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => Some(started.elapsed()),
        Err(e) if !cfg!(windows) && e.kind() == std::io::ErrorKind::ConnectionRefused => {
            Some(started.elapsed())
        }
        Err(_) => None,
    }
}

/// How the router answers: ICMP if it does, else a TCP port it accepts or
/// refuses. Gives up early when told to stop.
fn choose(gateway: IpAddr, stop: &Stop) -> Option<(Prober, PingMethod)> {
    if let IpAddr::V4(v4) = gateway
        && let Some(mut icmp) = IcmpPinger::new(v4)
    {
        for _ in 0..3 {
            if stop.is_set() {
                return None;
            }
            if icmp.ping(Duration::from_millis(500)).is_some() {
                return Some((Prober::Icmp(icmp), PingMethod::Icmp));
            }
        }
    }
    for port in TCP_PORTS {
        if stop.is_set() {
            return None;
        }
        let addr = SocketAddr::new(gateway, port);
        if tcp_ping(addr, Duration::from_millis(500)).is_some() {
            return Some((Prober::Tcp(addr), PingMethod::Tcp(port)));
        }
    }
    None
}

fn run(gateway: IpAddr, t0: Instant, stop: &Arc<Stop>, trace: &Arc<Mutex<GatewayTrace>>) {
    let Some((first, method)) = choose(gateway, stop) else {
        return;
    };
    trace.lock().unwrap_or_else(PoisonError::into_inner).method = Some(method);
    let others = (1..TURNS).filter_map(|_| Prober::new(method, gateway));
    ping_in_turns(std::iter::once(first).chain(others), t0, stop, trace);
}

/// Pings with each prober on its own thread, in turns (see [`TURNS`]), until
/// told to stop; then waits for the pings in flight.
fn ping_in_turns<P: Probe>(
    probers: impl IntoIterator<Item = P>,
    t0: Instant,
    stop: &Arc<Stop>,
    trace: &Arc<Mutex<GatewayTrace>>,
) {
    let start = Instant::now();
    let turn = PING_INTERVAL * TURNS;
    let threads: Vec<JoinHandle<()>> = probers
        .into_iter()
        .zip(0u32..)
        .filter_map(|(mut prober, k)| {
            let (stop, trace) = (stop.clone(), trace.clone());
            let mut due = start + PING_INTERVAL * k;
            std::thread::Builder::new()
                .name(format!("gateway-ping-{k}"))
                .spawn(move || {
                    while !stop.wait_until(due) {
                        let sent = Instant::now();
                        let rtt = prober.probe();
                        trace
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .samples
                            .push(PingSample {
                                at: sent.saturating_duration_since(t0),
                                rtt_ms: rtt.map(|d| d.as_secs_f64() * 1000.0),
                            });
                        due += turn;
                        // After a pause, such as a suspended computer, carry
                        // on from now instead of catching up.
                        let now = Instant::now();
                        while due < now {
                            due += turn;
                        }
                    }
                })
                .ok()
        })
        .collect();
    for thread in threads {
        let _ = thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(samples: &[(u64, Option<f64>)]) -> GatewayTrace {
        GatewayTrace {
            gateway: "192.168.1.1".parse().unwrap(),
            method: Some(PingMethod::Icmp),
            samples: samples
                .iter()
                .map(|&(ms, rtt)| PingSample {
                    at: Duration::from_millis(ms),
                    rtt_ms: rtt,
                })
                .collect(),
        }
    }

    #[test]
    fn selects_answered_pings_in_a_time_window() {
        let t = trace(&[
            (0, Some(1.0)),
            (100, None),
            (200, Some(3.0)),
            (300, Some(9.0)),
        ]);
        assert_eq!(
            t.rtts(Duration::ZERO, Duration::from_millis(300)),
            vec![1.0, 3.0]
        );
        assert_eq!(
            t.rtts(Duration::from_millis(300), Duration::from_secs(1)),
            vec![9.0]
        );
    }

    #[test]
    fn lost_pings_count_as_the_timeout_in_a_window() {
        let t = trace(&[(0, Some(4.0)), (100, None), (200, Some(5.0))]);
        assert_eq!(
            t.window_rtts(Duration::ZERO, Duration::from_secs(2), None),
            vec![4.0, 5.0, 1500.0]
        );
    }

    /// Pings every 100 ms from `from` ms on, `answered(k)` deciding the k-th.
    fn pings(from: u64, n: u64, answered: impl Fn(u64) -> bool) -> Vec<(u64, Option<f64>)> {
        (0..n)
            .map(|k| (from + 100 * k, answered(k).then_some(3.0)))
            .collect()
    }

    #[test]
    fn the_idle_share_is_the_larger_of_before_and_after_the_load() {
        // Every ping answered before the load: smoothed, 1 in 22.
        let mut samples = pings(0, 20, |_| true);
        samples.extend(pings(5000, 40, |_| true));
        let t = trace(&samples);
        let (until, after) = (Duration::from_secs(2), Duration::from_secs(9));
        assert_eq!(t.idle_loss(until, after), Some(1.0 / 22.0));
        // A router that answers five pings a second after a first burst: it
        // loses few pings before the load, and every other one after it.
        samples.extend(pings(9000, 15, |k| k % 2 == 0));
        let t = trace(&samples);
        assert_eq!(t.idle_loss(until, after), Some(8.0 / 17.0));
        // Too few pings in both periods to tell.
        assert_eq!(
            trace(&[(0, None), (100, None)]).idle_loss(until, after),
            None
        );
    }

    #[test]
    fn pings_lost_at_idle_too_are_no_sign_of_a_queue() {
        // A router that answers only every other ping, idle as under load.
        let mut samples = pings(0, 20, |k| k % 2 == 0);
        samples.extend(pings(5000, 40, |k| k % 2 == 0));
        let t = trace(&samples);
        let idle_loss = t.idle_loss(Duration::from_secs(2), Duration::MAX);
        assert_eq!(idle_loss, Some(0.5));
        let window = (Duration::from_secs(5), Duration::from_secs(9));
        assert_eq!(t.window_rtts(window.0, window.1, idle_loss), vec![3.0; 20]);
        // Three in four lost under load: clearly more, and the ten beyond
        // the twenty expected count.
        let mut more = t.clone();
        for s in more.samples.iter_mut().filter(|s| s.at >= window.0) {
            if s.at.as_millis() % 400 == 200 {
                s.rtt_ms = None;
            }
        }
        let rtts = more.window_rtts(window.0, window.1, idle_loss);
        assert_eq!(rtts.iter().filter(|&&r| r == 1500.0).count(), 10);
        // A few more lost than at idle is chance: none count.
        let mut few = t.clone();
        for s in few.samples.iter_mut().filter(|s| s.at >= window.0) {
            if s.at.as_millis() % 1600 == 200 {
                s.rtt_ms = None;
            }
        }
        let rtts = few.window_rtts(window.0, window.1, idle_loss);
        assert!(!rtts.contains(&1500.0), "{rtts:?}");
    }

    /// Answers every ping after a fixed time.
    struct SlowRouter(Duration);

    impl Probe for SlowRouter {
        fn probe(&mut self) -> Option<Duration> {
            std::thread::sleep(self.0);
            Some(self.0)
        }
    }

    #[test]
    fn slow_answers_do_not_thin_out_the_pings() {
        // A router that answers after 0.8 s. One ping after the other, that
        // was about 3 pings in 2 s; in turns, ten a second still go out, and
        // the pings in flight at the stop are waited for.
        let stop = Arc::new(Stop::default());
        let pinged = Arc::new(Mutex::new(trace(&[])));
        let t0 = Instant::now();
        let threads = {
            let (stop, pinged) = (stop.clone(), pinged.clone());
            std::thread::spawn(move || {
                let routers = (0..TURNS).map(|_| SlowRouter(Duration::from_millis(800)));
                ping_in_turns(routers, t0, &stop, &pinged);
            })
        };
        std::thread::sleep(Duration::from_secs(2));
        // On a busy machine the sleep can last longer: count what was due.
        let due = t0.elapsed().as_millis() as usize / 100 + 1;
        stop.set();
        threads.join().unwrap();
        let samples = pinged.lock().unwrap().samples.clone();
        assert!(
            (12..=due + 1).contains(&samples.len()),
            "{} pings, {due} due",
            samples.len()
        );
        assert!(samples.iter().all(|s| s.rtt_ms == Some(800.0)));
    }

    #[test]
    fn baseline_prefers_pings_before_the_load() {
        let t = trace(&[
            (0, Some(2.0)),
            (100, Some(3.0)),
            (200, Some(4.0)),
            (900, Some(80.0)),
        ]);
        assert_eq!(t.baseline_ms(Duration::from_millis(500)), Some(3.0));
        // Too few early pings: the fastest of all, even when most of them
        // came under load.
        let mut samples = vec![(0, Some(9.0))];
        samples.extend((1..60).map(|k| (600 + 100 * k, Some(50.0 + k as f64))));
        samples.push((7000, Some(2.0)));
        let t = trace(&samples);
        assert_eq!(t.baseline_ms(Duration::from_millis(500)), Some(2.0));
        assert_eq!(trace(&[]).baseline_ms(Duration::from_secs(1)), None);
        assert_eq!(trace(&[(0, None)]).baseline_ms(Duration::ZERO), None);
    }

    #[test]
    fn tcp_ping_measures_a_local_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(tcp_ping(addr, Duration::from_secs(2)).is_some());
    }
}
