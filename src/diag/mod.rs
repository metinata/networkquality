//! The diagnosis: how much latency the load adds, in which direction, where
//! the queue is, and what else could distort the result.
//!
//! [`analyze`] is a pure function of a [`Measurement`], so every rule here
//! is unit-tested with synthetic measurements.

pub mod gateway;
pub mod icmp;
pub mod iface;
pub mod router;

use std::net::IpAddr;
use std::time::Duration;

use serde::Serialize;

use crate::measure::{Confidence, Direction, Measurement, PhaseOutput, Unfinished};
use crate::stats;
use iface::{InterfaceInfo, LinkKind};

/// Waveform's grade bands (also used by LibreQoS), on the latency added by
/// load: the scale people already know from browser bufferbloat tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Grade {
    /// Ordered from worst to best, so `min` is the worse one.
    F,
    D,
    C,
    B,
    A,
    #[serde(rename = "A+")]
    APlus,
}

impl Grade {
    pub fn from_added_ms(ms: f64) -> Grade {
        match ms {
            x if x < 5.0 => Grade::APlus,
            x if x < 30.0 => Grade::A,
            x if x < 60.0 => Grade::B,
            x if x < 200.0 => Grade::C,
            x if x < 400.0 => Grade::D,
            _ => Grade::F,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Grade::APlus => "A+",
            Grade::A => "A",
            Grade::B => "B",
            Grade::C => "C",
            Grade::D => "D",
            Grade::F => "F",
        }
    }

    /// B and worse: worth looking for the cause.
    pub fn needs_attention(self) -> bool {
        self <= Grade::B
    }
}

/// Where the queue that causes the delay sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Location {
    /// Beyond the router: in the modem or at the provider. SQM fixes it.
    Upstream,
    /// Between this computer and the router: Wi-Fi, a mesh link, the
    /// computer itself, or the router's own processor.
    Local,
    /// Both.
    Both,
    /// Not known: the router did not answer, or there was nothing to locate.
    Unknown,
}

/// The bufferbloat of one direction (or of both at once in parallel mode).
#[derive(Debug, Clone, Serialize)]
pub struct Bloat {
    /// `None` in parallel mode, where both directions load at once.
    pub direction: Option<Direction>,
    /// Median round trip of new connections at idle, ms.
    pub idle_ms: f64,
    /// 90th percentile of the round trips at idle, ms.
    pub idle_p90_ms: f64,
    /// Median round trip of new connections under load, ms.
    pub loaded_median_ms: f64,
    /// 90th percentile of the round trip of new connections under load, ms.
    pub loaded_ms: f64,
    /// What the load added: the larger of the rise of the median and the
    /// rise of the 90th percentile, at least 0. Comparing like with like
    /// keeps a line whose latency varies as much at idle as under load from
    /// being graded as bloated.
    pub added_ms: f64,
    /// Probes that had not finished count with the least their round trip
    /// can be, so the real delay may be higher than these numbers.
    pub at_least: bool,
    pub grade: Grade,
    /// Foreign probes under load that completed.
    pub samples: usize,
    /// Foreign probes under load that did not finish, counted at their least.
    pub unfinished: usize,
    /// Latency the load added to the router itself, ms.
    pub gateway_added_ms: Option<f64>,
    pub location: Location,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Note {
    /// A VPN carried the test.
    Vpn {
        name: String,
    },
    WeakWifi {
        signal_dbm: Option<i32>,
        quality_percent: Option<u32>,
    },
    /// 2.4 GHz Wi-Fi while the delay is local.
    Band24,
    /// The line was not idle when the test started.
    BusyAtStart {
        spread_ms: f64,
    },
    /// The server is far: low RPM without bloat.
    DistantServer {
        idle_ms: f64,
    },
    /// A result did not become stable.
    Unsettled,
    Cellular,
    /// Few probes completed under load.
    FewSamples {
        samples: usize,
    },
    /// The router answered neither ping nor TCP.
    GatewaySilent,
    /// The upload was counted as it was handed over, not from what the
    /// server acknowledged, which this system does not report.
    UploadFromBody,
    /// Probes under load took so long that they did not finish: the delay
    /// is at least what is shown.
    Unfinished {
        probes: usize,
    },
    /// The test server is on the local network (or this computer), so the
    /// test measured the way to it, not the internet line.
    LocalServer,
    /// The computer's gateway belongs to the provider (a public or
    /// carrier-grade NAT address): there is no router of the user's own in
    /// between, so the delay could not be located.
    DirectToProvider,
    /// The speed collapsed near the end of a load phase, after it had
    /// settled: it reads low.
    Stalled,
    /// A direction got no grade, as no probe finished while it was loaded,
    /// so the grade is the other direction's alone.
    Ungraded {
        direction: Direction,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct Diagnosis {
    /// The worse direction's grade.
    pub grade: Option<Grade>,
    pub download: Option<Bloat>,
    pub upload: Option<Bloat>,
    /// Parallel mode: both directions together.
    pub combined: Option<Bloat>,
    /// Median idle round trip, ms.
    pub idle_ms: Option<f64>,
    pub location: Location,
    pub link: Option<LinkKind>,
    /// The test server is on the local network or this computer.
    pub local_server: bool,
    pub notes: Vec<Note>,
}

impl Diagnosis {
    pub fn bloats(&self) -> impl Iterator<Item = &Bloat> {
        self.download
            .iter()
            .chain(self.upload.iter())
            .chain(self.combined.iter())
    }

    /// The direction with the most added latency.
    pub fn worst(&self) -> Option<&Bloat> {
        self.bloats()
            .max_by(|a, b| a.added_ms.total_cmp(&b.added_ms))
    }

    pub fn has_note(&self, f: impl Fn(&Note) -> bool) -> bool {
        self.notes.iter().any(f)
    }
}

/// Fewer probes than this under load make the result shaky.
const MIN_SAMPLES: usize = 8;
/// Pings to the router needed in a window to judge the location. The router
/// gets ten a second, however it answers, so fewer means it was not pinged
/// during the window, or answers too few pings even when idle.
const MIN_GATEWAY_SAMPLES: usize = 3;

/// True if the default gateway is most likely a router of the user's own,
/// whose pings stay on the home network. A mobile connection, or an IPv4
/// gateway with a public or carrier-grade NAT address (a computer plugged
/// straight into a bridged modem), means the gateway is the provider's: its
/// pings cross the loaded line and cannot tell where the queue is. IPv6
/// gateways use link-local addresses either way, so they are given the
/// benefit of the doubt.
pub fn gateway_is_home_router(i: &InterfaceInfo) -> bool {
    if i.kind == LinkKind::Cellular {
        return false;
    }
    match i.gateway {
        Some(IpAddr::V4(v4)) => v4.is_private(),
        Some(IpAddr::V6(_)) => true,
        None => false,
    }
}

/// True if the test server is on the local network or this computer
/// (private, link-local or loopback addresses), so a test against it
/// measures the home network rather than the internet line.
pub fn server_is_local(server: IpAddr) -> bool {
    match server {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => server_is_local(IpAddr::V4(v4)),
            None => {
                let first = v6.segments()[0];
                v6.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
            }
        },
    }
}

/// The round trips under load: the probes completed in the phase's final
/// window, and, at the least their round trip can be, the probes that did not
/// finish. Without them a line so bloated that probes take longer than the
/// test would lose its worst results, or its whole direction.
///
/// A probe that did not finish, while still running in the window, counts
/// once the least its round trip can be is above the 90th percentile of the
/// probes that finished in the window, or, when none did, above `idle_p90`:
/// it is then surely one of the slow ones. A probe that ran too briefly to
/// show that does not count. One cut off a moment after it started would
/// read as almost no delay, and pull the result down.
fn loaded_round_trips(phase: &PhaseOutput, idle_p90: f64) -> (Vec<f64>, Vec<f64>) {
    let completed = phase.summary.window.rtt_ms();
    let floor = stats::percentile(&completed, 90).map_or(idle_p90, |p| p.max(idle_p90));
    let censored = phase
        .unfinished
        .iter()
        .filter(|u| u.ended >= phase.window_started)
        .map(Unfinished::rtt_at_least_ms)
        .filter(|&ms| ms > floor)
        .collect();
    (completed, censored)
}

pub fn analyze(m: &Measurement) -> Diagnosis {
    let idle_rtts: Vec<f64> = m.idle.foreign.iter().map(|f| f.rtt_ms()).collect();
    let idle_ms = stats::median(&idle_rtts);
    let idle_p90 = stats::percentile(&idle_rtts, 90);
    let first_load = m.phases.first().map(|p| p.started).unwrap_or(Duration::MAX);
    let gateway_baseline = m.gateway.as_ref().and_then(|g| g.baseline_ms(first_load));
    let after_load = m
        .phases
        .last()
        .map_or(Duration::MAX, |p| p.ended.saturating_add(gateway::DRAIN));
    let gateway_idle_loss = m
        .gateway
        .as_ref()
        .and_then(|g| g.idle_loss(first_load, after_load));

    let bloat_of = |phase: &PhaseOutput, direction: Option<Direction>| -> Option<Bloat> {
        let (idle, idle_p90) = (idle_ms?, idle_p90?);
        let (completed, censored) = loaded_round_trips(phase, idle_p90);
        let all: Vec<f64> = completed.iter().chain(&censored).copied().collect();
        let loaded = stats::percentile(&all, 90)?;
        let loaded_median = stats::median(&all)?;
        let added = f64::max(loaded - idle_p90, loaded_median - idle).max(0.0);
        // A probe counted below a value could really be above it and raise
        // it; one above the 90th percentile cannot change either value.
        let at_least = censored.iter().any(|&c| c <= loaded);
        let gateway_added = match (&m.gateway, gateway_baseline) {
            (Some(g), Some(base)) => {
                let rtts = g.window_rtts(phase.window_started, phase.ended, gateway_idle_loss);
                (rtts.len() >= MIN_GATEWAY_SAMPLES)
                    .then(|| stats::percentile(&rtts, 90))
                    .flatten()
                    .map(|p| (p - base).max(0.0))
            }
            _ => None,
        };
        let grade = Grade::from_added_ms(added);
        Some(Bloat {
            direction,
            idle_ms: idle,
            idle_p90_ms: idle_p90,
            loaded_median_ms: loaded_median,
            loaded_ms: loaded,
            added_ms: added,
            at_least,
            grade,
            samples: completed.len(),
            unfinished: censored.len(),
            gateway_added_ms: gateway_added,
            location: locate(grade, added, gateway_added),
        })
    };

    let mut d = Diagnosis {
        grade: None,
        download: None,
        upload: None,
        combined: None,
        idle_ms,
        location: Location::Unknown,
        link: m.interface.as_ref().map(|i| i.kind),
        local_server: server_is_local(m.peer.ip()),
        notes: Vec::new(),
    };
    for phase in &m.phases {
        if phase.directions.len() == 1 {
            let dir = phase.directions[0];
            let b = bloat_of(phase, Some(dir));
            match dir {
                Direction::Download => d.download = b,
                Direction::Upload => d.upload = b,
            }
        } else {
            d.combined = bloat_of(phase, None);
        }
    }
    d.grade = d.bloats().map(|b| b.grade).min();
    d.location = overall_location(&d);
    d.notes = notes(m, &d, &idle_rtts);
    d
}

/// Where the queue is, from how much the load raised the router's latency
/// compared with the latency to the internet.
///
/// The router's own delay must be large to call the queue local: routers
/// answer pings with their processor, which a busy router does late even
/// when it forwards traffic quickly, so a small rise is not proof. And it
/// must be small in absolute terms to call the queue upstream: a router that
/// adds 290 ms has a local problem, however large the total.
fn locate(grade: Grade, added: f64, gateway_added: Option<f64>) -> Location {
    if !grade.needs_attention() {
        return Location::Unknown;
    }
    let Some(gw) = gateway_added else {
        return Location::Unknown;
    };
    if gw >= f64::max(30.0, 0.5 * added) {
        Location::Local
    } else if gw <= (0.25 * added).clamp(10.0, 30.0) {
        Location::Upstream
    } else {
        Location::Both
    }
}

fn overall_location(d: &Diagnosis) -> Location {
    let located: Vec<Location> = d
        .bloats()
        .filter(|b| b.grade.needs_attention())
        .map(|b| b.location)
        .filter(|l| *l != Location::Unknown)
        .collect();
    let any = |l: Location| located.contains(&l);
    if located.is_empty() {
        Location::Unknown
    } else if any(Location::Both) || (any(Location::Local) && any(Location::Upstream)) {
        Location::Both
    } else if any(Location::Local) {
        Location::Local
    } else {
        Location::Upstream
    }
}

fn notes(m: &Measurement, d: &Diagnosis, idle_rtts: &[f64]) -> Vec<Note> {
    let mut notes = Vec::new();
    if d.local_server {
        notes.push(Note::LocalServer);
    }
    if let Some(i) = &m.interface {
        if let Some(name) = &i.vpn {
            notes.push(Note::Vpn { name: name.clone() });
        }
        if i.kind == LinkKind::Cellular {
            notes.push(Note::Cellular);
        } else if !d.local_server
            && i.vpn.is_none()
            && i.gateway.is_some()
            && !gateway_is_home_router(i)
        {
            notes.push(Note::DirectToProvider);
        }
        if let Some(w) = &i.wifi {
            if w.is_weak() {
                notes.push(Note::WeakWifi {
                    signal_dbm: w.signal_dbm,
                    quality_percent: w.quality_percent,
                });
            }
            if w.band() == Some("2.4 GHz") && matches!(d.location, Location::Local | Location::Both)
            {
                notes.push(Note::Band24);
            }
        }
    }
    // A busy line at the start: the idle round trips vary a lot.
    if let (Some(med), Some(p90)) = (stats::median(idle_rtts), stats::percentile(idle_rtts, 90)) {
        let spread = p90 - med;
        if idle_rtts.len() >= 5 && spread > f64::max(20.0, med) {
            notes.push(Note::BusyAtStart { spread_ms: spread });
        }
    }
    // Far server: high idle latency, little bloat, so the RPM is low for
    // reasons no setting can change.
    if let (Some(idle), Some(grade)) = (d.idle_ms, d.grade)
        && idle >= 80.0
        && !grade.needs_attention()
    {
        notes.push(Note::DistantServer { idle_ms: idle });
    }
    let unsettled = m.phases.iter().any(|p| {
        p.summary.rpm_confidence == Confidence::Low
            || p.summary.goodput_confidence.contains(&Confidence::Low)
    });
    if unsettled {
        notes.push(Note::Unsettled);
    }
    if m.phases.iter().any(|p| p.summary.stalled) {
        notes.push(Note::Stalled);
    }
    // A direction that was tested but got no grade, while the other got one.
    if d.grade.is_some() {
        for (direction, bloat) in [
            (Direction::Download, &d.download),
            (Direction::Upload, &d.upload),
        ] {
            if bloat.is_none() && m.phases.iter().any(|p| p.directions == [direction]) {
                notes.push(Note::Ungraded { direction });
            }
        }
    }
    // Where probes did not finish, the note below says more than a count.
    if let Some(min) = d.bloats().filter(|b| !b.at_least).map(|b| b.samples).min()
        && min < MIN_SAMPLES
    {
        notes.push(Note::FewSamples { samples: min });
    }
    if d.bloats().any(|b| b.at_least) {
        notes.push(Note::Unfinished {
            probes: d.bloats().map(|b| b.unfinished).sum(),
        });
    }
    if let Some(g) = &m.gateway
        && g.method.is_none()
        && d.grade.is_some_and(Grade::needs_attention)
    {
        notes.push(Note::GatewaySilent);
    }
    if m.phases.iter().any(|p| p.upload_from_body) {
        notes.push(Note::UploadFromBody);
    }
    notes
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::measure::controller::Summary;
    use crate::measure::{ForeignSample, IdleOutput, Mode, Params, ProbeSet, ServerInfo};
    use gateway::{GatewayTrace, PingMethod, PingSample};
    use iface::{InterfaceInfo, WifiInfo};

    fn rtt(ms: f64) -> ForeignSample {
        ForeignSample {
            tcp_ms: ms,
            tls_ms: ms,
            http_ms: ms,
        }
    }

    fn phase(direction: Option<Direction>, start_s: u64, loaded: &[f64]) -> PhaseOutput {
        let directions = match direction {
            Some(d) => vec![d],
            None => vec![Direction::Download, Direction::Upload],
        };
        let n = directions.len();
        PhaseOutput {
            directions,
            summary: Summary {
                goodput_bps: vec![100e6; n],
                goodput_confidence: vec![Confidence::High; n],
                rpm: None,
                rpm_confidence: Confidence::High,
                window: ProbeSet {
                    foreign: loaded.iter().map(|&ms| rtt(ms)).collect(),
                    self_ms: vec![],
                },
                window_first_interval: 6,
                intervals: 10,
                stalled: false,
            },
            flows: vec![10; n],
            bytes: vec![100_000_000; n],
            all_probes: ProbeSet::default(),
            unfinished: vec![],
            started: Duration::from_secs(start_s),
            ended: Duration::from_secs(start_s + 10),
            window_started: Duration::from_secs(start_s + 6),
            upload_from_body: false,
        }
    }

    /// A sequential measurement: idle at 20 ms, download and upload loaded
    /// round trips as given (40 probes each).
    pub(crate) fn measurement(down_ms: f64, up_ms: f64) -> Measurement {
        let config = crate::config::parse(
            br#"{"version":1,"urls":{"small_download_url":"https://x.test/s",
            "large_download_url":"https://x.test/l","upload_url":"https://x.test/u"}}"#,
        )
        .unwrap();
        Measurement {
            config,
            server: ServerInfo::default(),
            local: "192.168.1.20:50000".parse().unwrap(),
            peer: "17.253.1.1:443".parse().unwrap(),
            tls_version: "TLS 1.3",
            mode: Mode::Sequential,
            params: Params::default(),
            idle: IdleOutput {
                foreign: vec![rtt(20.0); 10],
                warm_ms: vec![20.0; 10],
                started: Duration::from_millis(500),
                ended: Duration::from_millis(1500),
            },
            phases: vec![
                phase(Some(Direction::Download), 2, &[down_ms; 40]),
                phase(Some(Direction::Upload), 13, &[up_ms; 40]),
            ],
            gateway: None,
            interface: None,
            router: None,
            start_date: chrono::Local::now(),
            end_date: chrono::Local::now(),
            duration: Duration::from_secs(24),
        }
    }

    /// Pings every 100 ms: `idle` before 2 s, `down` during the download
    /// window, `up` during the upload window.
    pub(crate) fn gateway(idle: f64, down: f64, up: f64) -> GatewayTrace {
        let samples = (0..240)
            .map(|k| {
                let at = Duration::from_millis(100 * k);
                let s = at.as_secs_f64();
                let rtt = if (8.0..12.0).contains(&s) {
                    down
                } else if (19.0..23.0).contains(&s) {
                    up
                } else {
                    idle
                };
                PingSample {
                    at,
                    rtt_ms: Some(rtt),
                }
            })
            .collect();
        GatewayTrace {
            gateway: "192.168.1.1".parse().unwrap(),
            method: Some(PingMethod::Icmp),
            samples,
        }
    }

    pub(crate) fn wifi_interface(signal_dbm: i32, mhz: u32) -> InterfaceInfo {
        InterfaceInfo {
            name: "{GUID}".into(),
            display_name: "Wi-Fi".into(),
            description: Some("Intel(R) Wi-Fi 6E AX211 160MHz".into()),
            kind: LinkKind::Wifi,
            gateway: Some("192.168.1.1".parse().unwrap()),
            gateway_mac: None,
            vpn: None,
            wifi: Some(WifiInfo {
                signal_dbm: Some(signal_dbm),
                quality_percent: None,
                frequency_mhz: Some(mhz),
                standard: None,
                rx_mbps: None,
                tx_mbps: None,
            }),
            mtu: Some(1500),
        }
    }

    #[test]
    fn grade_bands_match_waveform() {
        assert_eq!(Grade::from_added_ms(0.0), Grade::APlus);
        assert_eq!(Grade::from_added_ms(4.9), Grade::APlus);
        assert_eq!(Grade::from_added_ms(5.0), Grade::A);
        assert_eq!(Grade::from_added_ms(29.9), Grade::A);
        assert_eq!(Grade::from_added_ms(30.0), Grade::B);
        assert_eq!(Grade::from_added_ms(60.0), Grade::C);
        assert_eq!(Grade::from_added_ms(200.0), Grade::D);
        assert_eq!(Grade::from_added_ms(400.0), Grade::F);
        assert!(Grade::F < Grade::APlus);
        assert!(Grade::B.needs_attention());
        assert!(!Grade::A.needs_attention());
    }

    #[test]
    fn grades_read_the_same_in_json() {
        assert_eq!(serde_json::to_string(&Grade::APlus).unwrap(), r#""A+""#);
        assert_eq!(serde_json::to_string(&Grade::C).unwrap(), r#""C""#);
    }

    #[test]
    fn grades_each_direction_and_takes_the_worse() {
        let d = analyze(&measurement(94.0, 418.0));
        let down = d.download.as_ref().unwrap();
        let up = d.upload.as_ref().unwrap();
        assert_eq!(down.added_ms, 74.0);
        assert_eq!(down.grade, Grade::C);
        assert_eq!(up.added_ms, 398.0);
        assert_eq!(up.grade, Grade::D);
        assert_eq!(d.grade, Some(Grade::D));
        assert_eq!(d.worst().unwrap().direction, Some(Direction::Upload));
        // Without router pings there is no location.
        assert_eq!(d.location, Location::Unknown);
    }

    #[test]
    fn uses_the_90th_percentile_of_loaded_round_trips() {
        let mut m = measurement(20.0, 20.0);
        // 36 good probes and 4 slow ones: p90 is the 36th value, still good.
        let mut probes = vec![rtt(22.0); 36];
        probes.extend([rtt(500.0); 4]);
        m.phases[0].summary.window.foreign = probes.clone();
        let d = analyze(&m);
        assert_eq!(d.download.unwrap().loaded_ms, 22.0);
        // One more slow probe moves p90 onto the slow ones.
        probes[0] = rtt(500.0);
        m.phases[0].summary.window.foreign = probes;
        assert_eq!(analyze(&m).download.unwrap().loaded_ms, 500.0);
    }

    #[test]
    fn flat_router_latency_means_the_queue_is_upstream() {
        let mut m = measurement(250.0, 420.0);
        m.gateway = Some(gateway(2.0, 3.0, 4.0));
        let d = analyze(&m);
        assert_eq!(d.download.as_ref().unwrap().gateway_added_ms, Some(1.0));
        assert_eq!(d.download.as_ref().unwrap().location, Location::Upstream);
        assert_eq!(d.upload.as_ref().unwrap().location, Location::Upstream);
        assert_eq!(d.location, Location::Upstream);
    }

    #[test]
    fn rising_router_latency_means_the_queue_is_local() {
        let mut m = measurement(220.0, 30.0);
        m.gateway = Some(gateway(3.0, 180.0, 5.0));
        m.interface = Some(wifi_interface(-60, 2437));
        let d = analyze(&m);
        assert_eq!(d.download.as_ref().unwrap().location, Location::Local);
        // Upload is fine (A), so it does not count for the location.
        assert_eq!(d.upload.as_ref().unwrap().grade, Grade::A);
        assert_eq!(d.location, Location::Local);
        // On 2.4 GHz with a local queue, say so.
        assert!(d.notes.contains(&Note::Band24));
    }

    #[test]
    fn partly_rising_router_latency_means_both() {
        let mut m = measurement(320.0, 20.0);
        // 300 ms added to the internet, 100 ms to the router.
        m.gateway = Some(gateway(2.0, 102.0, 2.0));
        let d = analyze(&m);
        assert_eq!(d.download.as_ref().unwrap().location, Location::Both);
        assert_eq!(d.location, Location::Both);
    }

    #[test]
    fn mixed_directions_mean_both() {
        let mut m = measurement(220.0, 420.0);
        m.gateway = Some(gateway(2.0, 200.0, 3.0));
        let d = analyze(&m);
        assert_eq!(d.download.as_ref().unwrap().location, Location::Local);
        assert_eq!(d.upload.as_ref().unwrap().location, Location::Upstream);
        assert_eq!(d.location, Location::Both);
    }

    #[test]
    fn good_results_need_no_location() {
        let mut m = measurement(24.0, 28.0);
        m.gateway = Some(gateway(2.0, 2.0, 2.0));
        let d = analyze(&m);
        assert_eq!(d.grade, Some(Grade::A));
        assert_eq!(d.location, Location::Unknown);
        assert!(d.notes.is_empty(), "{:?}", d.notes);
    }

    #[test]
    fn far_servers_are_called_out_when_there_is_no_bloat() {
        let mut m = measurement(130.0, 135.0);
        m.idle.foreign = vec![rtt(120.0); 10];
        let d = analyze(&m);
        assert_eq!(d.grade, Some(Grade::A));
        assert!(d.notes.contains(&Note::DistantServer { idle_ms: 120.0 }));
    }

    #[test]
    fn a_busy_start_is_noticed() {
        let mut m = measurement(30.0, 30.0);
        m.idle.foreign = vec![
            rtt(20.0),
            rtt(22.0),
            rtt(21.0),
            rtt(140.0),
            rtt(160.0),
            rtt(20.0),
            rtt(23.0),
            rtt(150.0),
            rtt(21.0),
            rtt(155.0),
        ];
        let d = analyze(&m);
        assert!(d.has_note(|n| matches!(n, Note::BusyAtStart { .. })));
    }

    #[test]
    fn vpn_weak_wifi_and_few_samples() {
        let mut m = measurement(300.0, 30.0);
        let mut i = wifi_interface(-78, 5180);
        i.vpn = Some("WireGuard Tunnel".into());
        m.interface = Some(i);
        m.phases[1].summary.window.foreign.truncate(5);
        let d = analyze(&m);
        assert!(d.notes.contains(&Note::Vpn {
            name: "WireGuard Tunnel".into()
        }));
        assert!(d.has_note(|n| matches!(
            n,
            Note::WeakWifi {
                signal_dbm: Some(-78),
                ..
            }
        )));
        assert!(d.notes.contains(&Note::FewSamples { samples: 5 }));
        assert!(!d.notes.contains(&Note::Band24));
    }

    #[test]
    fn parallel_mode_has_one_combined_result() {
        let mut m = measurement(0.0, 0.0);
        m.mode = Mode::Parallel;
        m.phases = vec![phase(None, 2, &[120.0; 40])];
        let d = analyze(&m);
        assert!(d.download.is_none() && d.upload.is_none());
        let c = d.combined.unwrap();
        assert_eq!(c.direction, None);
        assert_eq!(c.added_ms, 100.0);
        assert_eq!(d.grade, Some(Grade::C));
    }

    #[test]
    fn silent_router_is_reported_when_it_matters() {
        let mut m = measurement(300.0, 30.0);
        m.gateway = Some(GatewayTrace {
            gateway: "192.168.1.1".parse().unwrap(),
            method: None,
            samples: vec![],
        });
        assert!(analyze(&m).notes.contains(&Note::GatewaySilent));
    }

    #[test]
    fn a_stall_at_the_end_is_reported() {
        let mut m = measurement(30.0, 30.0);
        assert!(!analyze(&m).notes.contains(&Note::Stalled));
        m.phases[1].summary.stalled = true;
        assert!(analyze(&m).notes.contains(&Note::Stalled));
    }

    #[test]
    fn an_upload_counted_at_the_hand_over_is_reported() {
        let mut m = measurement(30.0, 30.0);
        assert!(!analyze(&m).notes.contains(&Note::UploadFromBody));
        m.phases[1].upload_from_body = true;
        assert!(analyze(&m).notes.contains(&Note::UploadFromBody));
    }

    /// A probe of the upload phase (13 to 23 s) that ran from `from` to `to`
    /// seconds without finishing.
    fn stuck(from: f64, to: f64) -> Unfinished {
        Unfinished {
            started: Duration::from_secs_f64(from),
            ended: Duration::from_secs_f64(to),
        }
    }

    #[test]
    fn a_direction_whose_probes_never_finish_is_still_graded() {
        // Seconds of delay: no probe of the upload finished, in the window or
        // before it. It must not drop out and leave the download's A+.
        let mut m = measurement(24.0, 20.0);
        m.phases[1].summary.window.foreign.clear();
        m.phases[1].unfinished = (0..10).map(|k| stuck(13.0 + k as f64, 23.0)).collect();
        let d = analyze(&m);
        let up = d.upload.as_ref().expect("the upload keeps its result");
        // The oldest probe ran 10 s, so its round trip is at least 2.5 s.
        assert!(up.loaded_ms > 2000.0, "{up:?}");
        assert!(up.at_least);
        assert_eq!(up.grade, Grade::F);
        assert_eq!(d.grade, Some(Grade::F));
        assert!(d.notes.contains(&Note::Unfinished { probes: 10 }));
        // The count note would say "0 completed": the note above says more.
        assert!(!d.has_note(|n| matches!(n, Note::FewSamples { .. })));
    }

    #[test]
    fn a_probe_cut_off_as_it_started_says_nothing() {
        // No probe of the upload finished (they failed at once), and one was
        // still running at the end, 5 ms after it started: that is no sign of
        // a fast line. The upload gets no grade, and the report says so.
        let mut m = measurement(24.0, 20.0);
        m.phases[1].summary.window.foreign.clear();
        m.phases[1].unfinished = vec![stuck(22.995, 23.0)];
        let d = analyze(&m);
        assert!(d.upload.is_none(), "{:?}", d.upload);
        assert_eq!(d.grade, Some(Grade::APlus));
        assert!(d.notes.contains(&Note::Ungraded {
            direction: Direction::Upload
        }));
        assert!(!d.has_note(|n| matches!(n, Note::Unfinished { .. })));
        // Both graded: no such note.
        assert!(
            !analyze(&measurement(24.0, 20.0)).has_note(|n| matches!(n, Note::Ungraded { .. }))
        );
    }

    #[test]
    fn probes_stuck_since_before_the_window_raise_the_result() {
        // A queue that drains now and then: the probes that finished were
        // quick, but a third of them never finished.
        let mut m = measurement(24.0, 30.0);
        m.phases[1].summary.window.foreign = vec![rtt(30.0); 20];
        // Probes stuck since 14 to 18 s count, at least (23 − start) / 4.
        // Probes started a moment before the end do not: at least 15 to
        // 25 ms is no more than the finished ones took.
        m.phases[1].unfinished = (0..10)
            .map(|k| stuck(14.0 + 0.4 * k as f64, 23.0))
            .chain((0..5).map(|k| stuck(22.9 + 0.01 * k as f64, 23.0)))
            .collect();
        let d = analyze(&m);
        let up = d.upload.as_ref().unwrap();
        assert_eq!((up.samples, up.unfinished), (20, 10));
        assert!(up.loaded_ms > 1500.0, "{up:?}");
        assert_eq!(up.grade, Grade::F);
        assert!(up.at_least);
        // Without the stuck probes it would have read as good.
        m.phases[1].unfinished.clear();
        let up = analyze(&m).upload.unwrap();
        assert_eq!((up.grade, up.at_least, up.unfinished), (Grade::A, false, 0));
    }

    #[test]
    fn a_short_test_still_counts_probes_that_never_finished() {
        // With -M 6, a direction lasts 3 s, so its window is all of it. No
        // probe of the upload finished; they ran up to 3 s.
        let mut m = measurement(24.0, 20.0);
        let up = &mut m.phases[1];
        (up.started, up.ended) = (Duration::from_secs(13), Duration::from_secs(16));
        up.window_started = up.started;
        up.summary.window.foreign.clear();
        up.unfinished = (0..11)
            .map(|k| stuck(13.0 + 0.3 * k as f64, 16.0))
            .collect();
        let d = analyze(&m);
        let up = d.upload.as_ref().expect("the upload keeps its result");
        // The one started as the test ended does not count.
        assert_eq!(up.unfinished, 10);
        assert!(up.at_least);
        assert_eq!(up.grade, Grade::F);
        assert_eq!(d.grade, Some(Grade::F));
    }

    #[test]
    fn a_few_slow_stragglers_above_the_90th_percentile_change_nothing() {
        let mut m = measurement(24.0, 30.0);
        m.phases[1].summary.window.foreign = vec![rtt(30.0); 40];
        m.phases[1].unfinished = vec![stuck(14.0, 23.0)];
        let up = analyze(&m).upload.unwrap();
        assert_eq!(up.loaded_ms, 30.0);
        assert_eq!(up.unfinished, 1);
        assert!(!up.at_least);
    }

    #[test]
    fn latency_that_varies_as_much_at_idle_is_not_bloat() {
        // A mobile or satellite link: the same spread idle and loaded.
        let spread = [30.0, 32.0, 35.0, 38.0, 40.0, 41.0, 45.0, 55.0, 72.0, 75.0];
        let mut m = measurement(0.0, 0.0);
        m.idle.foreign = spread.iter().map(|&ms| rtt(ms)).collect();
        for p in &mut m.phases {
            p.summary.window.foreign = spread.iter().cycle().take(40).map(|&ms| rtt(ms)).collect();
        }
        let d = analyze(&m);
        // Before, p90 loaded (72) minus the idle median (40.5) read +32: B.
        assert!(!d.grade.unwrap().needs_attention(), "{:?}", d.download);
        assert!(d.download.unwrap().added_ms < 5.0);
    }

    #[test]
    fn a_busy_start_does_not_hide_a_bloated_line() {
        // Two slow idle probes raise the idle 90th percentile, but the median
        // still shows how much the load adds.
        let mut m = measurement(24.0, 300.0);
        let mut idle = vec![rtt(20.0); 8];
        idle.extend([rtt(260.0), rtt(280.0)]);
        m.idle.foreign = idle;
        let up = analyze(&m).upload.unwrap();
        assert_eq!(up.added_ms, 280.0);
        assert_eq!(up.grade, Grade::D);
    }

    /// Pings as the pinger sends them: ten a second, however the router
    /// answers, from the start of the test to the end of the upload (23 s),
    /// each answered after `rtt_at(t)` ms or lost.
    fn router_pings(mut rtt_at: impl FnMut(f64) -> Option<f64>) -> GatewayTrace {
        GatewayTrace {
            gateway: "192.168.1.1".parse().unwrap(),
            method: Some(PingMethod::Icmp),
            samples: (0..230)
                .map(|k| {
                    let t = k as f64 / 10.0;
                    PingSample {
                        at: Duration::from_secs_f64(t),
                        rtt_ms: rtt_at(t),
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn a_router_that_answers_slowly_is_still_seen_as_the_queue() {
        // Wi-Fi so congested during the upload that the router answers only
        // after 0.9 to 1.4 s, or not at all.
        for slow in [Some(900.0), Some(1400.0), None] {
            let mut m = measurement(25.0, 20.0 + slow.unwrap_or(1500.0) + 50.0);
            m.interface = Some(wifi_interface(-60, 5180));
            m.gateway = Some(router_pings(|t| {
                if (13.0..23.0).contains(&t) {
                    slow
                } else {
                    Some(3.0)
                }
            }));
            let d = analyze(&m);
            assert_eq!(d.upload.unwrap().location, Location::Local, "{slow:?} ms");
            assert_eq!(d.location, Location::Local);
        }
    }

    #[test]
    fn lost_router_pings_do_not_make_the_wifi_look_fine() {
        // Under load one ping in four is lost and the rest answer in 4 ms:
        // before, only the answers counted, and the verdict was that the
        // queue was upstream, not in the Wi-Fi.
        let mut m = measurement(25.0, 600.0);
        m.interface = Some(wifi_interface(-60, 5180));
        let mut k = 0;
        m.gateway = Some(router_pings(|t| {
            k += 1;
            match (13.0..23.0).contains(&t) {
                true if k % 4 == 0 => None,
                true => Some(4.0),
                false => Some(3.0),
            }
        }));
        let d = analyze(&m);
        assert_eq!(d.upload.unwrap().location, Location::Local);
    }

    #[test]
    fn a_few_lost_router_pings_do_not_move_the_queue() {
        // The upload adds 600 ms upstream; the router answers in 3 ms but
        // misses two pings in the last four seconds. When each lost ping held
        // up the next ones for 1.5 s, those two made up a sixth of the window
        // and read as a local queue.
        let mut m = measurement(25.0, 620.0);
        m.gateway = Some(router_pings(|t| {
            (!(20.0..20.05).contains(&t) && !(21.5..21.55).contains(&t)).then_some(3.0)
        }));
        let d = analyze(&m);
        assert_eq!(d.upload.unwrap().location, Location::Upstream);
    }

    #[test]
    fn a_router_that_limits_its_answers_is_not_the_queue() {
        // The router answers five pings a second, after a first burst of
        // five, loaded or not, and pings go on for 2 s after the load. The
        // upload adds 600 ms upstream. Before the load the router loses few
        // pings; after it, as many as under load.
        let mut m = measurement(25.0, 620.0);
        // Half an answer a ping at ten pings a second, up to five saved up.
        let mut tokens: f64 = 5.0;
        let samples = (0..255)
            .map(|k| {
                tokens = (tokens + 0.5).min(5.0);
                let answered = tokens >= 1.0;
                if answered {
                    tokens -= 1.0;
                }
                PingSample {
                    at: Duration::from_millis(100 * k),
                    rtt_ms: answered.then_some(3.0),
                }
            })
            .collect();
        m.gateway = Some(GatewayTrace {
            samples,
            ..router_pings(|_| None)
        });
        let d = analyze(&m);
        assert_eq!(d.upload.as_ref().unwrap().location, Location::Upstream);
        assert_eq!(d.location, Location::Upstream);
    }

    #[test]
    fn a_router_that_loses_a_few_pings_at_any_time_is_not_the_queue() {
        // One ping in five lost, idle or loaded: the upload adds 600 ms
        // upstream.
        let mut m = measurement(25.0, 620.0);
        let mut k = 0;
        m.gateway = Some(router_pings(|_| {
            k += 1;
            (k % 5 != 0).then_some(3.0)
        }));
        assert_eq!(analyze(&m).upload.unwrap().location, Location::Upstream);
    }

    #[test]
    fn a_router_that_skips_pings_at_idle_too_is_not_the_queue() {
        // Some routers answer only some pings, loaded or not. Here every
        // other one goes unanswered from the start: that is the router, not a
        // queue, while the upload adds 600 ms upstream.
        let mut m = measurement(25.0, 620.0);
        let mut k = 0;
        m.gateway = Some(router_pings(|_| {
            k += 1;
            (k % 2 == 0).then_some(3.0)
        }));
        let d = analyze(&m);
        assert_eq!(d.upload.as_ref().unwrap().location, Location::Upstream);
        // Losing three in four under load is more than the router's habit.
        let mut k = 0;
        m.gateway = Some(router_pings(|t| {
            k += 1;
            let lost = if (13.0..23.0).contains(&t) {
                k % 4 != 0
            } else {
                k % 2 == 1
            };
            (!lost).then_some(3.0)
        }));
        assert_eq!(analyze(&m).upload.unwrap().location, Location::Local);
    }

    #[test]
    fn small_router_rises_are_not_proof_and_large_ones_are_not_upstream() {
        // B: +32 ms in all, the router +16 ms. Router pings are noisy under
        // load, so this is not a clear local verdict any more.
        assert_eq!(locate(Grade::B, 32.0, Some(16.0)), Location::Both);
        // +1.2 s in all, the router +290 ms: a local problem as well.
        assert_eq!(locate(Grade::F, 1200.0, Some(290.0)), Location::Both);
        assert_eq!(locate(Grade::F, 1200.0, Some(25.0)), Location::Upstream);
        assert_eq!(locate(Grade::C, 100.0, Some(60.0)), Location::Local);
        assert_eq!(locate(Grade::C, 100.0, Some(29.0)), Location::Both);
        assert_eq!(locate(Grade::A, 20.0, Some(20.0)), Location::Unknown);
    }

    #[test]
    fn only_a_private_gateway_counts_as_the_home_router() {
        let mut i = wifi_interface(-50, 5180);
        assert!(gateway_is_home_router(&i));
        for (gw, home) in [
            ("10.0.0.1", true),
            ("172.16.0.1", true),
            ("100.64.0.1", false),
            ("203.0.113.1", false),
            ("fe80::1", true),
        ] {
            i.gateway = Some(gw.parse().unwrap());
            assert_eq!(gateway_is_home_router(&i), home, "{gw}");
        }
        i.gateway = Some("192.168.1.1".parse().unwrap());
        i.kind = LinkKind::Cellular;
        assert!(!gateway_is_home_router(&i));
    }

    #[test]
    fn local_test_servers_are_recognized() {
        for (addr, local) in [
            ("192.168.1.10", true),
            ("10.1.2.3", true),
            ("127.0.0.1", true),
            ("169.254.1.1", true),
            ("::1", true),
            ("fd00::1", true),
            ("fe80::1", true),
            ("::ffff:192.168.1.10", true),
            ("17.253.1.1", false),
            ("2001:db8::1", false),
            ("100.64.0.1", false),
        ] {
            assert_eq!(server_is_local(addr.parse().unwrap()), local, "{addr}");
        }
        let mut m = measurement(30.0, 30.0);
        assert!(!analyze(&m).local_server);
        m.peer = "192.168.1.10:4043".parse().unwrap();
        let d = analyze(&m);
        assert!(d.local_server);
        assert!(d.notes.contains(&Note::LocalServer));
    }

    #[test]
    fn a_computer_straight_on_the_providers_network_is_told_so() {
        let mut m = measurement(30.0, 300.0);
        let mut i = wifi_interface(-50, 5180);
        i.kind = LinkKind::Ethernet;
        i.wifi = None;
        i.gateway = Some("100.64.12.1".parse().unwrap());
        m.interface = Some(i.clone());
        assert!(analyze(&m).notes.contains(&Note::DirectToProvider));
        i.kind = LinkKind::Cellular;
        m.interface = Some(i);
        let d = analyze(&m);
        assert!(d.notes.contains(&Note::Cellular));
        assert!(!d.notes.contains(&Note::DirectToProvider));
    }
}
