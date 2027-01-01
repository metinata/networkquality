//! The measurement algorithm of draft-ietf-ippm-responsiveness-09 §5.4,
//! without any I/O: it is fed per-interval byte counts and probe results,
//! and decides when the goodput is saturated and the responsiveness stable.
//!
//! Keeping it pure makes it testable with synthetic data (see the tests at
//! the bottom, which simulate links of different shapes).

use std::time::Duration;

use serde::Serialize;

use crate::stats;

/// The parameters of Table 1 of the draft. Defaults follow the draft except
/// for the interval: see [`Params::default`].
#[derive(Debug, Clone)]
pub struct Params {
    /// MAD: moving-average distance, in intervals.
    pub mad: usize,
    /// ID: interval duration.
    pub interval: Duration,
    /// 100 − TMP: percentage of the worst probe results dropped.
    pub trim_percent: u32,
    /// SDT: standard deviation tolerance, as a fraction.
    pub sdt: f64,
    /// INP: load connections at the start, per direction.
    pub initial_connections: usize,
    /// INC: load connections added every interval, per direction.
    pub connections_per_interval: usize,
    /// MNP: most load connections per direction.
    pub max_connections: usize,
    /// Upper bound for probe pairs (one foreign + one self probe) per second.
    pub max_probe_pairs_per_sec: f64,
    /// PTC: share of the measured capacity the probes may use.
    pub probe_capacity_share: f64,
}

impl Default for Params {
    /// Draft -09 values, except ID = 1 s instead of 5 s: the editors call 5 s
    /// provisional, drafts -02 to -08 and Apple's tool use 1 s, and with 5 s
    /// a single direction would take at least 35 s.
    ///
    /// Probe pairs are capped at 10 per second (20 probes, well under the
    /// draft's MPS of 100): enough samples for a stable trimmed mean while
    /// being gentle with the public servers we use.
    fn default() -> Params {
        Params {
            mad: 4,
            interval: Duration::from_secs(1),
            trim_percent: 5,
            sdt: 0.05,
            initial_connections: 1,
            connections_per_interval: 1,
            max_connections: 16,
            max_probe_pairs_per_sec: 10.0,
            probe_capacity_share: 0.05,
        }
    }
}

/// Bytes on the wire for one foreign probe (handshakes and a 1-byte GET)
/// plus one self probe, as the draft estimates them (§5.3: ~5000 + ~1000).
const PROBE_PAIR_BITS: f64 = (5000.0 + 1000.0) * 8.0;

impl Params {
    /// Probe pairs per second for a measured goodput, so that the probes use
    /// at most PTC of the capacity; at least one pair per second.
    pub fn probe_pairs_per_sec(&self, goodput_bps: f64) -> f64 {
        let budget = goodput_bps.max(0.0) * self.probe_capacity_share / PROBE_PAIR_BITS;
        budget.clamp(1.0, self.max_probe_pairs_per_sec.max(1.0))
    }
}

/// The confidence levels of §5.4 ("the test's results are reported with a
/// confidence level").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Confidence {
    /// Fewer than MAD iterations were possible.
    Low,
    /// At least MAD iterations, but the value never became stable.
    Medium,
    /// The value became stable.
    High,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::Low => "Low",
            Confidence::Medium => "Medium",
            Confidence::High => "High",
        }
    }
}

/// Timings of one foreign probe, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ForeignSample {
    pub tcp_ms: f64,
    /// TLS handshake time divided by its round trips.
    pub tls_ms: f64,
    pub http_ms: f64,
}

impl ForeignSample {
    /// One round trip as a new connection sees it: the mean of its three
    /// round-trip measurements. The diagnosis uses this.
    pub fn rtt_ms(&self) -> f64 {
        (self.tcp_ms + self.tls_ms + self.http_ms) / 3.0
    }
}

/// Probe results of one or more intervals.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ProbeSet {
    pub foreign: Vec<ForeignSample>,
    /// `http_l`: GET latencies of self probes on load connections.
    pub self_ms: Vec<f64>,
}

impl ProbeSet {
    pub fn extend(&mut self, other: &ProbeSet) {
        self.foreign.extend_from_slice(&other.foreign);
        self.self_ms.extend_from_slice(&other.self_ms);
    }

    pub fn tcp_ms(&self) -> Vec<f64> {
        self.foreign.iter().map(|f| f.tcp_ms).collect()
    }

    pub fn tls_ms(&self) -> Vec<f64> {
        self.foreign.iter().map(|f| f.tls_ms).collect()
    }

    pub fn http_ms(&self) -> Vec<f64> {
        self.foreign.iter().map(|f| f.http_ms).collect()
    }

    pub fn rtt_ms(&self) -> Vec<f64> {
        self.foreign.iter().map(ForeignSample::rtt_ms).collect()
    }
}

/// Responsiveness and its parts (§5.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rpm {
    pub rpm: f64,
    pub foreign_rpm: f64,
    pub loaded_rpm: f64,
    /// Trimmed means of the series, in milliseconds.
    pub tcp_ms: f64,
    pub tls_ms: f64,
    pub http_ms: f64,
    pub http_loaded_ms: f64,
}

impl Rpm {
    /// The formula of §5.3.1 for TLS connections:
    ///
    /// ```text
    /// Foreign_RPM = 60000 / ((TM(tcp_f) + TM(tls_f) + TM(http_f)) / 3)
    /// Loaded_RPM  = 60000 / TM(http_l)
    /// RPM         = (Foreign_RPM + Loaded_RPM) / 2
    /// ```
    ///
    /// where TM drops the worst `trim_percent` % of each series separately.
    /// `None` if either kind of probe is missing.
    pub fn compute(probes: &ProbeSet, trim_percent: u32) -> Option<Rpm> {
        let tcp = stats::trimmed_mean(&probes.tcp_ms(), trim_percent)?;
        let tls = stats::trimmed_mean(&probes.tls_ms(), trim_percent)?;
        let http = stats::trimmed_mean(&probes.http_ms(), trim_percent)?;
        let loaded = stats::trimmed_mean(&probes.self_ms, trim_percent)?;
        let foreign_latency = (tcp + tls + http) / 3.0;
        if foreign_latency <= 0.0 || loaded <= 0.0 {
            return None;
        }
        let foreign_rpm = 60_000.0 / foreign_latency;
        let loaded_rpm = 60_000.0 / loaded;
        Some(Rpm {
            rpm: (foreign_rpm + loaded_rpm) / 2.0,
            foreign_rpm,
            loaded_rpm,
            tcp_ms: tcp,
            tls_ms: tls,
            http_ms: http,
            http_loaded_ms: loaded,
        })
    }

    /// The latency the RPM stands for: 60000 / RPM.
    pub fn latency_ms(&self) -> f64 {
        60_000.0 / self.rpm
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Continue,
    /// Goodput saturated and responsiveness stable.
    Done,
}

/// Goodput bookkeeping of one direction.
#[derive(Debug, Clone, Default)]
struct Track {
    bytes: Vec<u64>,
    secs: Vec<f64>,
    /// Moving average in bytes per second, once MAD intervals exist.
    ma: Vec<Option<f64>>,
    saturated_at: Option<usize>,
}

impl Track {
    fn push(&mut self, bytes: u64, secs: f64, p: &Params) {
        self.bytes.push(bytes);
        self.secs.push(secs);
        let n = self.bytes.len();
        let ma = if n >= p.mad {
            let b: u64 = self.bytes[n - p.mad..].iter().sum();
            let s: f64 = self.secs[n - p.mad..].iter().sum();
            (s > 0.0).then_some(b as f64 / s)
        } else {
            None
        };
        self.ma.push(ma);
        if self.saturated_at.is_none() && n + 1 >= 2 * p.mad {
            let last: Option<Vec<f64>> = self.ma[n - p.mad..].iter().copied().collect();
            if let Some(last) = last {
                let current = last[p.mad - 1];
                let sd = stats::std_dev(&last).unwrap_or(f64::INFINITY);
                if current > 0.0 && sd < p.sdt * current {
                    self.saturated_at = Some(n - 1);
                }
            }
        }
    }

    /// Bytes per second: the latest moving average, or the average so far.
    fn goodput(&self) -> f64 {
        match self.ma.last() {
            Some(Some(v)) => *v,
            _ => {
                let s: f64 = self.secs.iter().sum();
                if s > 0.0 {
                    self.bytes.iter().sum::<u64>() as f64 / s
                } else {
                    0.0
                }
            }
        }
    }

    /// True if the latest interval moved less than half the rate at which
    /// the goodput saturated: the link stalled or dropped (a Wi-Fi roam, a
    /// modem retraining) after it had settled, and the moving average now
    /// reads low.
    fn stalled(&self) -> bool {
        let (Some(s), Some(&bytes), Some(&secs)) =
            (self.saturated_at, self.bytes.last(), self.secs.last())
        else {
            return false;
        };
        match self.ma.get(s) {
            Some(Some(settled)) => secs > 0.0 && (bytes as f64 / secs) < 0.5 * settled,
            _ => false,
        }
    }

    fn confidence(&self, mad: usize) -> Confidence {
        if self.saturated_at.is_some() && !self.stalled() {
            Confidence::High
        } else if self.ma.iter().filter(|m| m.is_some()).count() >= mad {
            Confidence::Medium
        } else {
            Confidence::Low
        }
    }
}

/// The result of a load phase.
#[derive(Debug, Clone)]
pub struct Summary {
    /// Goodput per direction, bits per second.
    pub goodput_bps: Vec<f64>,
    pub goodput_confidence: Vec<Confidence>,
    pub rpm: Option<Rpm>,
    pub rpm_confidence: Confidence,
    /// Probes of the final MAD intervals: the "working conditions".
    pub window: ProbeSet,
    /// Index of the first interval of the final window.
    pub window_first_interval: usize,
    pub intervals: usize,
    /// The goodput of a direction collapsed in the last interval.
    pub stalled: bool,
}

pub struct Controller {
    p: Params,
    tracks: Vec<Track>,
    probes: Vec<ProbeSet>,
    current: ProbeSet,
    rpms: Vec<Option<Rpm>>,
    stable_at: Option<usize>,
}

impl Controller {
    /// `directions` is 1 for a sequential phase and 2 for a parallel one.
    pub fn new(params: Params, directions: usize) -> Controller {
        assert!(params.mad >= 1, "MAD must be at least 1");
        Controller {
            p: params,
            tracks: vec![Track::default(); directions],
            probes: Vec::new(),
            current: ProbeSet::default(),
            rpms: Vec::new(),
            stable_at: None,
        }
    }

    pub fn params(&self) -> &Params {
        &self.p
    }

    /// Records a probe that completed in the interval in progress.
    pub fn record_foreign(&mut self, sample: ForeignSample) {
        self.current.foreign.push(sample);
    }

    pub fn record_self(&mut self, ms: f64) {
        self.current.self_ms.push(ms);
    }

    /// Closes the interval in progress. `bytes` holds the bytes moved in this
    /// interval per direction, `secs` its actual length.
    pub fn end_interval(&mut self, bytes: &[u64], secs: f64) -> Decision {
        assert_eq!(
            bytes.len(),
            self.tracks.len(),
            "one byte count per direction"
        );
        for (track, &b) in self.tracks.iter_mut().zip(bytes) {
            track.push(b, secs, &self.p);
        }
        self.probes.push(std::mem::take(&mut self.current));
        let i = self.probes.len() - 1;
        let saturated_at = self.saturated_at();
        let rpm = match saturated_at {
            Some(_) => Rpm::compute(&self.window_probes(i), self.p.trim_percent),
            None => None,
        };
        self.rpms.push(rpm);

        // Not while the link stalls: the window still holds the probes from
        // before, and an interval without traffic must not pass as stable.
        let stalled = self.tracks.iter().any(Track::stalled);
        if let (None, Some(s), false) = (self.stable_at, saturated_at, stalled) {
            let mad = self.p.mad;
            if i + 1 >= s + mad {
                let last: Option<Vec<f64>> = self.rpms[i + 1 - mad..=i]
                    .iter()
                    .map(|r| r.map(|r| r.rpm))
                    .collect();
                if let Some(last) = last {
                    let current = last[mad - 1];
                    let sd = stats::std_dev(&last).unwrap_or(f64::INFINITY);
                    if current > 0.0 && sd < self.p.sdt * current {
                        self.stable_at = Some(i);
                    }
                }
            }
        }
        if self.stable_at.is_some() {
            Decision::Done
        } else {
            Decision::Continue
        }
    }

    /// The interval at which every direction's goodput was saturated.
    pub fn saturated_at(&self) -> Option<usize> {
        self.tracks
            .iter()
            .map(|t| t.saturated_at)
            .collect::<Option<Vec<_>>>()
            .and_then(|v| v.into_iter().max())
    }

    pub fn intervals(&self) -> usize {
        self.probes.len()
    }

    /// Probes of the MAD intervals ending at interval `i`.
    fn window_probes(&self, i: usize) -> ProbeSet {
        let first = (i + 1).saturating_sub(self.p.mad);
        let mut set = ProbeSet::default();
        for p in &self.probes[first..=i] {
            set.extend(p);
        }
        set
    }

    /// Current goodput of direction `k`, bits per second (for progress).
    pub fn current_goodput_bps(&self, k: usize) -> f64 {
        self.tracks[k].goodput() * 8.0
    }

    /// Responsiveness over the last MAD intervals, saturated or not (for
    /// progress display).
    pub fn current_rpm(&self) -> Option<Rpm> {
        let n = self.probes.len();
        if n == 0 {
            return None;
        }
        Rpm::compute(&self.window_probes(n - 1), self.p.trim_percent)
    }

    pub fn finish(&self) -> Summary {
        let n = self.probes.len();
        let mad = self.p.mad;
        let window = if n == 0 {
            ProbeSet::default()
        } else {
            self.window_probes(n - 1)
        };
        let rpm = match self.stable_at {
            Some(i) => self.rpms[i],
            None => Rpm::compute(&window, self.p.trim_percent),
        };
        let rpm_confidence = if self.stable_at.is_some() {
            Confidence::High
        } else {
            match self.saturated_at() {
                Some(s) if n >= s + mad => Confidence::Medium,
                _ => Confidence::Low,
            }
        };
        Summary {
            goodput_bps: self.tracks.iter().map(|t| t.goodput() * 8.0).collect(),
            goodput_confidence: self.tracks.iter().map(|t| t.confidence(mad)).collect(),
            rpm,
            rpm_confidence,
            window,
            window_first_interval: n.saturating_sub(mad),
            intervals: n,
            stalled: self.tracks.iter().any(Track::stalled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn foreign(ms: f64) -> ForeignSample {
        ForeignSample {
            tcp_ms: ms,
            tls_ms: ms,
            http_ms: ms,
        }
    }

    /// Feeds one interval: `bytes` per direction and `probes` foreign probes
    /// of `foreign_ms` plus as many self probes of `self_ms`.
    fn feed(
        c: &mut Controller,
        bytes: &[u64],
        probes: usize,
        foreign_ms: f64,
        self_ms: f64,
    ) -> Decision {
        for _ in 0..probes {
            c.record_foreign(foreign(foreign_ms));
            c.record_self(self_ms);
        }
        c.end_interval(bytes, 1.0)
    }

    #[test]
    fn rpm_formula_matches_the_draft() {
        let probes = ProbeSet {
            foreign: vec![ForeignSample {
                tcp_ms: 10.0,
                tls_ms: 20.0,
                http_ms: 30.0,
            }],
            self_ms: vec![60.0],
        };
        let r = Rpm::compute(&probes, 5).unwrap();
        // Foreign: 60000 / 20 = 3000. Loaded: 60000 / 60 = 1000.
        assert_eq!(r.foreign_rpm, 3000.0);
        assert_eq!(r.loaded_rpm, 1000.0);
        assert_eq!(r.rpm, 2000.0);
        assert_eq!(r.latency_ms(), 30.0);
    }

    #[test]
    fn rpm_needs_both_kinds_of_probes() {
        let only_foreign = ProbeSet {
            foreign: vec![foreign(10.0)],
            self_ms: vec![],
        };
        assert_eq!(Rpm::compute(&only_foreign, 5), None);
        assert_eq!(Rpm::compute(&ProbeSet::default(), 5), None);
    }

    #[test]
    fn rpm_drops_the_worst_five_percent_of_each_series() {
        let mut probes = ProbeSet::default();
        for _ in 0..38 {
            probes.foreign.push(foreign(20.0));
            probes.self_ms.push(60.0);
        }
        // Two outliers out of 40 are exactly the 5 % that are dropped.
        probes.foreign.push(foreign(5000.0));
        probes.foreign.push(foreign(9000.0));
        probes.self_ms.push(4000.0);
        probes.self_ms.push(7000.0);
        let r = Rpm::compute(&probes, 5).unwrap();
        assert_eq!(r.rpm, 2000.0);
    }

    #[test]
    fn steady_link_saturates_after_2mad_minus_1_and_stabilizes_mad_later() {
        let mut c = Controller::new(Params::default(), 1);
        let mut done_at = None;
        for i in 0..30 {
            if feed(&mut c, &[1_000_000], 10, 20.0, 60.0) == Decision::Done {
                done_at = Some(i);
                break;
            }
        }
        // MA exists from interval 3; four equal MAs exist at interval 6.
        assert_eq!(c.saturated_at(), Some(6));
        // RPM values exist from interval 6; four of them at interval 9.
        assert_eq!(done_at, Some(9));
        let s = c.finish();
        assert_eq!(s.goodput_bps, vec![8_000_000.0]);
        assert_eq!(s.goodput_confidence, vec![Confidence::High]);
        assert_eq!(s.rpm_confidence, Confidence::High);
        assert_eq!(s.rpm.unwrap().rpm, 2000.0);
        assert_eq!(s.intervals, 10);
        assert_eq!(s.window_first_interval, 6);
        assert_eq!(s.window.foreign.len(), 40);
    }

    #[test]
    fn a_link_that_stalls_after_settling_is_not_called_stable() {
        let mut c = Controller::new(Params::default(), 1);
        for _ in 0..7 {
            assert_eq!(
                feed(&mut c, &[1_000_000], 10, 20.0, 60.0),
                Decision::Continue
            );
        }
        assert_eq!(c.saturated_at(), Some(6));
        // Nothing moves and no probe completes: the window still holds the
        // probes from before, but that is no reason to stop.
        for _ in 0..6 {
            assert_eq!(feed(&mut c, &[0], 0, 20.0, 60.0), Decision::Continue);
        }
        let s = c.finish();
        assert!(s.stalled);
        assert_eq!(s.goodput_confidence, vec![Confidence::Medium]);
        // Once the link is back, the test can settle again.
        let mut done = false;
        for _ in 0..10 {
            done |= feed(&mut c, &[1_000_000], 10, 20.0, 60.0) == Decision::Done;
        }
        assert!(done);
        assert!(!c.finish().stalled);
    }

    #[test]
    fn ramp_up_delays_saturation_until_the_link_is_full() {
        // TCP slow start: doubling for five intervals, then a full link.
        let shape = [50_000u64, 100_000, 200_000, 400_000, 800_000];
        let mut c = Controller::new(Params::default(), 1);
        for i in 0..40 {
            let bytes = shape.get(i).copied().unwrap_or(1_000_000);
            if feed(&mut c, &[bytes], 10, 20.0, 60.0) == Decision::Done {
                break;
            }
        }
        // Flat from interval 5, so the MAs are flat from interval 8. At
        // interval 10 the last four MAs are 950k, 1M, 1M, 1M: their standard
        // deviation (21.7k) is within 5 % of 1M. At 9 it was not (82k).
        assert_eq!(c.saturated_at(), Some(10));
        assert_eq!(c.finish().goodput_bps, vec![8_000_000.0]);
    }

    #[test]
    fn growing_goodput_never_saturates_and_reports_medium_confidence() {
        let mut c = Controller::new(Params::default(), 1);
        let mut bytes = 1_000_000.0;
        for _ in 0..20 {
            assert_eq!(
                feed(&mut c, &[bytes as u64], 10, 20.0, 60.0),
                Decision::Continue
            );
            bytes *= 1.1;
        }
        assert_eq!(c.saturated_at(), None);
        let s = c.finish();
        assert_eq!(s.goodput_confidence, vec![Confidence::Medium]);
        assert_eq!(s.rpm_confidence, Confidence::Low);
        // A result is still given, from the last four intervals.
        assert_eq!(s.rpm.unwrap().rpm, 2000.0);
    }

    #[test]
    fn short_tests_report_low_confidence() {
        let mut c = Controller::new(Params::default(), 1);
        for _ in 0..3 {
            feed(&mut c, &[1_000_000], 5, 20.0, 60.0);
        }
        let s = c.finish();
        assert_eq!(s.goodput_confidence, vec![Confidence::Low]);
        assert_eq!(s.rpm_confidence, Confidence::Low);
        // Without a moving average yet, goodput is the average so far.
        assert_eq!(s.goodput_bps, vec![8_000_000.0]);
    }

    #[test]
    fn worsening_latency_never_stabilizes() {
        let mut c = Controller::new(Params::default(), 1);
        let mut latency = 20.0;
        for _ in 0..25 {
            assert_eq!(
                feed(&mut c, &[1_000_000], 10, latency, latency * 3.0),
                Decision::Continue
            );
            latency *= 1.15;
        }
        assert_eq!(c.saturated_at(), Some(6));
        let s = c.finish();
        assert_eq!(s.goodput_confidence, vec![Confidence::High]);
        assert_eq!(s.rpm_confidence, Confidence::Medium);
    }

    #[test]
    fn parallel_phase_waits_for_both_directions() {
        let mut c = Controller::new(Params::default(), 2);
        let up_shape = [10_000u64, 20_000, 40_000, 80_000, 160_000, 320_000];
        let mut done = false;
        for i in 0..40 {
            let up = up_shape.get(i).copied().unwrap_or(400_000);
            if feed(&mut c, &[1_000_000, up], 10, 20.0, 60.0) == Decision::Done {
                done = true;
                break;
            }
        }
        assert!(done);
        // Download saturates at 6. Upload MAs: ... 320k, 380k, 400k, 400k at
        // interval 11, within 5 % (sd 8.7k < 20k); at 10 they were not.
        assert_eq!(c.saturated_at(), Some(11));
        let s = c.finish();
        assert_eq!(s.goodput_bps, vec![8_000_000.0, 3_200_000.0]);
    }

    #[test]
    fn no_traffic_never_counts_as_saturated() {
        let mut c = Controller::new(Params::default(), 1);
        for _ in 0..12 {
            feed(&mut c, &[0], 2, 20.0, 60.0);
        }
        assert_eq!(c.saturated_at(), None);
        assert_eq!(c.finish().goodput_bps, vec![0.0]);
    }

    #[test]
    fn missing_probes_postpone_stability() {
        let mut c = Controller::new(Params::default(), 1);
        // Seven intervals of traffic without any probe: saturated, no RPM.
        for _ in 0..7 {
            assert_eq!(feed(&mut c, &[1_000_000], 0, 0.0, 0.0), Decision::Continue);
        }
        assert_eq!(c.saturated_at(), Some(6));
        assert_eq!(c.current_rpm(), None);
        let mut done_at = None;
        for i in 7..30 {
            if feed(&mut c, &[1_000_000], 10, 20.0, 60.0) == Decision::Done {
                done_at = Some(i);
                break;
            }
        }
        // RPM values exist from 7 on; four of them at 10.
        assert_eq!(done_at, Some(10));
    }

    #[test]
    fn probe_rate_follows_the_capacity_budget() {
        let p = Params::default();
        assert_eq!(p.probe_pairs_per_sec(0.0), 1.0);
        // 5 % of 4.8 Mbit/s is 240 kbit/s, five 48-kbit pairs.
        assert!((p.probe_pairs_per_sec(4_800_000.0) - 5.0).abs() < 1e-9);
        assert_eq!(p.probe_pairs_per_sec(1e9), 10.0);
    }
}
