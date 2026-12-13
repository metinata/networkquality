//! A small local record of past results, so that after changing a router
//! setting the next run can say "before: F, now: A".
//!
//! A run is compared only with earlier runs of the same kind on the same
//! network: the same router (known by its MAC address), the same kind of
//! link (Wi-Fi or cable), the same directions and mode, and the same test
//! server. The file stores that only as a salted hash, with a secret made
//! for this computer, so it does not reveal the router's MAC address, which
//! Wi-Fi location databases could place on a map. Nothing leaves the
//! computer; `--no-history` turns it off.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::diag::{Diagnosis, Grade, Note};
use crate::measure::{Direction, Measurement, Mode};

/// Entries kept in the file.
const KEEP: usize = 50;
/// Older results are not compared.
const MAX_AGE_DAYS: i64 = 60;
/// The layout of the file.
const VERSION: u32 = 2;
const SALT_LEN: usize = 32;
/// PBKDF2 rounds for the network's hash: slow enough that guessing a MAC
/// address from a shared file takes a long time, quick enough to go
/// unnoticed once per run.
const ROUNDS: u32 = 100_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub date: DateTime<Local>,
    /// The salted hash of the network and the kind of run.
    pub network: String,
    pub grade: String,
    /// Latency added by load in the worse direction, ms.
    pub added_ms: f64,
    /// The delay was at least `added_ms`: probes did not finish.
    #[serde(default)]
    pub at_least: bool,
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Fixed,
    Better,
    Same,
    Worse,
}

#[derive(Debug, Clone)]
pub struct Comparison {
    pub previous: Entry,
    pub verdict: Verdict,
    /// The current result is a lower bound.
    pub now_at_least: bool,
}

/// "+398 ms", or "+2250 ms or more".
fn added_text(ms: f64, at_least: bool) -> String {
    let more = if at_least { " or more" } else { "" };
    format!("+{ms:.0} ms{more}")
}

impl Comparison {
    pub fn text(&self, grade: Grade, added_ms: f64) -> String {
        let p = &self.previous;
        let when = p.date.format("%Y-%m-%d %H:%M");
        let before = format!("{} ({})", p.grade, added_text(p.added_ms, p.at_least));
        let now = format!(
            "{} ({})",
            grade.label(),
            added_text(added_ms, self.now_at_least)
        );
        match self.verdict {
            Verdict::Fixed => format!("Before ({when}): {before}. Now: {now}. Fixed!"),
            Verdict::Better => format!("Better than last time ({when}): {before} -> {now}."),
            Verdict::Same => format!("About the same as last time ({when}): {before} -> {now}."),
            Verdict::Worse => format!("Worse than last time ({when}): {before} -> {now}."),
        }
    }

    /// For the JSON output: the earlier result without the network's hash,
    /// as people share that output.
    pub fn json(&self) -> Value {
        let p = &self.previous;
        json!({
            "previous": {
                "date": p.date,
                "grade": p.grade,
                "added_ms": p.added_ms,
                "at_least": p.at_least,
                "download_mbps": p.download_mbps,
                "upload_mbps": p.upload_mbps,
            },
            "verdict": self.verdict,
        })
    }
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NETWORKQUALITY_HISTORY") {
        return Some(PathBuf::from(p));
    }
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
    }?;
    Some(base.join("networkquality").join("history.json"))
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&text[k..k + 2], 16).ok())
        .collect()
}

fn random_bytes(n: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; n];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

/// PBKDF2-HMAC-SHA256 of `key` with this computer's `salt`.
fn hash(salt: &[u8], key: &str) -> String {
    let mut out = [0u8; 16];
    let rounds = NonZeroU32::new(ROUNDS).expect("ROUNDS is not zero");
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        rounds,
        salt,
        key.as_bytes(),
        &mut out,
    );
    to_hex(&out)
}

/// What makes two runs comparable: the router, and the kind of run. Without
/// the router's MAC address there is no key: an address such as
/// 192.168.1.1 is the same on countless networks, which must not be
/// compared with each other.
pub fn run_key(m: &Measurement) -> Option<String> {
    let iface = m.interface.as_ref()?;
    let mac = iface.gateway_mac.as_deref()?;
    let directions: Vec<&str> = [Direction::Download, Direction::Upload]
        .into_iter()
        .filter(|&d| m.direction(d).is_some())
        .map(|d| match d {
            Direction::Download => "download",
            Direction::Upload => "upload",
        })
        .collect();
    let mode = match m.mode {
        Mode::Sequential => "sequential",
        Mode::Parallel => "parallel",
    };
    Some(format!(
        "mac:{}|{}|{mode}|{}|{}",
        mac.to_ascii_lowercase(),
        iface.kind.label(),
        directions.join("+"),
        m.config.host.to_ascii_lowercase()
    ))
}

/// Compares `current` with the latest earlier entry of the same network and
/// kind. The verdict follows the change in milliseconds, with a margin for
/// the noise of two runs, so that +31 ms against +29 ms is not "fixed".
pub fn compare(entries: &[Entry], current: &Entry) -> Option<Comparison> {
    let previous = entries
        .iter()
        .filter(|e| e.network == current.network && e.date < current.date)
        .filter(|e| (current.date - e.date).num_days() <= MAX_AGE_DAYS)
        .max_by_key(|e| e.date)?
        .clone();
    let before_grade = grade_from_label(&previous.grade)?;
    let now_grade = grade_from_label(&current.grade)?;
    let (before, now) = (previous.added_ms, current.added_ms);
    let margin = f64::max(10.0, 0.2 * before.max(now));
    // A lower bound proves only what it can: a better result if the earlier
    // one was the lower bound, a worse one if the new one is.
    let improved = !current.at_least && now < before - margin;
    let worsened = !previous.at_least && now > before + margin;
    let verdict = if improved && before_grade.needs_attention() && !now_grade.needs_attention() {
        Verdict::Fixed
    } else if improved {
        Verdict::Better
    } else if worsened {
        Verdict::Worse
    } else {
        Verdict::Same
    };
    Some(Comparison {
        previous,
        verdict,
        now_at_least: current.at_least,
    })
}

fn grade_from_label(label: &str) -> Option<Grade> {
    Some(match label {
        "A+" => Grade::APlus,
        "A" => Grade::A,
        "B" => Grade::B,
        "C" => Grade::C,
        "D" => Grade::D,
        "F" => Grade::F,
        _ => return None,
    })
}

enum Loaded {
    History {
        salt: Vec<u8>,
        entries: Vec<Entry>,
    },
    /// Written by a newer version, or not readable: leave it alone.
    Untouchable,
}

/// The history file's salt and entries. A missing file starts a new
/// history. A file that does not parse is kept as `history.json.bak`
/// instead of being overwritten, and an entry that does not parse is
/// skipped, so one bad write never loses the whole record.
fn load(path: &Path) -> Option<Loaded> {
    #[derive(Deserialize)]
    struct Raw {
        version: u32,
        salt: String,
        entries: Vec<Value>,
    }
    let fresh = || {
        Some(Loaded::History {
            salt: random_bytes(SALT_LEN)?,
            entries: Vec::new(),
        })
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return fresh(),
        Err(_) => return Some(Loaded::Untouchable),
    };
    let raw = serde_json::from_slice::<Raw>(&bytes).ok();
    if raw.as_ref().is_some_and(|r| r.version > VERSION) {
        return Some(Loaded::Untouchable);
    }
    let salt = raw
        .as_ref()
        .filter(|r| r.version == VERSION)
        .and_then(|r| from_hex(&r.salt))
        .filter(|s| s.len() == SALT_LEN);
    match (raw, salt) {
        (Some(raw), Some(salt)) => Some(Loaded::History {
            salt,
            entries: raw
                .entries
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect(),
        }),
        _ => {
            let _ = std::fs::rename(path, path.with_extension("json.bak"));
            fresh()
        }
    }
}

/// Writes the file through a temporary file of its own, so a reader never
/// sees half a file and two runs that end together do not collide.
fn save(path: &Path, salt: &[u8], entries: &[Entry]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = json!({ "version": VERSION, "salt": to_hex(salt), "entries": entries });
    let Ok(json) = serde_json::to_vec_pretty(&file) else {
        return;
    };
    let unique = random_bytes(4).map(|b| to_hex(&b)).unwrap_or_default();
    let tmp = path.with_extension(format!("json.{}{unique}.tmp", std::process::id()));
    if std::fs::write(&tmp, json).is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Reads the history, compares, and saves the new entry. Errors are
/// ignored: history is a convenience and must never break a test. A test
/// against a server on the local network measured that network, not the
/// line, so it is neither compared nor kept.
pub fn record(m: &Measurement, d: &Diagnosis) -> Option<Comparison> {
    if d.local_server {
        return None;
    }
    let path = path()?;
    record_at(&path, m, d)
}

fn record_at(path: &Path, m: &Measurement, d: &Diagnosis) -> Option<Comparison> {
    // A run whose other direction got no grade would compare its one
    // direction with whole runs, and hide a delay that was not measured.
    if d.has_note(|n| matches!(n, Note::Ungraded { .. })) {
        return None;
    }
    let key = run_key(m)?;
    let (grade, worst) = (d.grade?, d.worst()?);
    let Loaded::History { salt, mut entries } = load(path)? else {
        return None;
    };
    let entry = Entry {
        date: m.start_date,
        network: hash(&salt, &key),
        grade: grade.label().to_string(),
        added_ms: worst.added_ms,
        at_least: worst.at_least,
        download_mbps: m
            .direction(Direction::Download)
            .map(|v| v.goodput_bps() / 1e6),
        upload_mbps: m
            .direction(Direction::Upload)
            .map(|v| v.goodput_bps() / 1e6),
    };
    let comparison = compare(&entries, &entry);
    entries.push(entry);
    let skip = entries.len().saturating_sub(KEEP);
    save(path, &salt, &entries[skip..]);
    comparison
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::analyze;
    use crate::diag::iface::LinkKind;
    use crate::diag::tests::{measurement, wifi_interface};
    use chrono::TimeZone;

    fn entry(day: u32, network: &str, grade: &str, added: f64) -> Entry {
        Entry {
            date: Local.with_ymd_and_hms(2026, 12, day, 21, 4, 0).unwrap(),
            network: network.into(),
            grade: grade.into(),
            added_ms: added,
            at_least: false,
            download_mbps: Some(94.9),
            upload_mbps: Some(19.2),
        }
    }

    fn verdict(before: (&str, f64), now: (&str, f64)) -> Verdict {
        let prev = [entry(11, "home", before.0, before.1)];
        compare(&prev, &entry(13, "home", now.0, now.1))
            .unwrap()
            .verdict
    }

    /// A folder of its own for a test's files.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("networkquality-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn home_measurement() -> Measurement {
        let mut m = measurement(30.0, 420.0);
        let mut i = wifi_interface(-50, 5180);
        i.gateway_mac = Some("AA:BB:CC:DD:EE:FF".into());
        m.interface = Some(i);
        m
    }

    #[test]
    fn compares_with_the_latest_result_of_the_same_network() {
        let entries = vec![
            entry(10, "home", "C", 120.0),
            entry(11, "home", "F", 398.0),
            entry(12, "cafe", "A", 10.0),
        ];
        let now = entry(13, "home", "A", 22.0);
        let c = compare(&entries, &now).unwrap();
        assert_eq!(c.previous.grade, "F");
        assert_eq!(c.verdict, Verdict::Fixed);
        assert_eq!(
            c.text(Grade::A, 22.0),
            "Before (2026-12-11 21:04): F (+398 ms). Now: A (+22 ms). Fixed!"
        );
        assert!(compare(&[], &now).is_none());
        assert!(compare(&[entry(11, "other", "F", 400.0)], &now).is_none());
    }

    #[test]
    fn verdicts_follow_the_milliseconds_with_a_margin() {
        assert_eq!(verdict(("D", 250.0), ("C", 150.0)), Verdict::Better);
        assert_eq!(verdict(("D", 250.0), ("D", 240.0)), Verdict::Same);
        assert_eq!(verdict(("F", 401.0), ("F", 2400.0)), Verdict::Worse);
        // Across a band edge, but within the noise of two runs.
        assert_eq!(verdict(("B", 31.0), ("A", 29.0)), Verdict::Same);
        assert_eq!(verdict(("A+", 4.6), ("A", 5.4)), Verdict::Same);
        assert_eq!(verdict(("A", 20.0), ("C", 80.0)), Verdict::Worse);
        assert_eq!(verdict(("C", 80.0), ("A", 12.0)), Verdict::Fixed);
        let same = compare(
            &[entry(11, "home", "D", 250.0)],
            &entry(13, "home", "D", 240.0),
        );
        assert_eq!(
            same.unwrap().text(Grade::D, 240.0),
            "About the same as last time (2026-12-11 21:04): D (+250 ms) -> D (+240 ms)."
        );
    }

    #[test]
    fn lower_bounds_prove_only_one_way() {
        let mut stuck = entry(11, "home", "F", 2000.0);
        stuck.at_least = true;
        // The earlier delay was at least 2 s: 0.5 s now is better.
        assert_eq!(
            compare(&[stuck.clone()], &entry(13, "home", "F", 500.0))
                .unwrap()
                .verdict,
            Verdict::Better
        );
        // But 3 s now is not proven worse than "2 s or more".
        assert_eq!(
            compare(&[stuck], &entry(13, "home", "F", 3000.0))
                .unwrap()
                .verdict,
            Verdict::Same
        );
        let mut now = entry(13, "home", "F", 2000.0);
        now.at_least = true;
        let c = compare(&[entry(11, "home", "F", 3000.0)], &now).unwrap();
        assert_eq!(c.verdict, Verdict::Same);
        assert_eq!(
            c.text(Grade::F, 2000.0),
            "About the same as last time (2026-12-11 21:04): F (+3000 ms) -> F (+2000 ms or more)."
        );
    }

    #[test]
    fn hashes_hide_addresses_behind_this_computers_secret() {
        let (salt, other) = ([1u8; SALT_LEN], [2u8; SALT_LEN]);
        let h = hash(&salt, "mac:aa:bb:cc:dd:ee:ff");
        assert_eq!(h.len(), 32);
        assert!(!h.contains("aa:bb"));
        assert_eq!(h, hash(&salt, "mac:aa:bb:cc:dd:ee:ff"));
        assert_ne!(h, hash(&salt, "mac:aa:bb:cc:dd:ee:fe"));
        assert_ne!(h, hash(&other, "mac:aa:bb:cc:dd:ee:ff"));
        assert_eq!(from_hex(&to_hex(&salt)).unwrap(), salt);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("abc"), None);
    }

    #[test]
    fn only_runs_of_the_same_kind_share_a_key() {
        let m = home_measurement();
        let key = run_key(&m).unwrap();
        assert_eq!(
            key,
            "mac:aa:bb:cc:dd:ee:ff|Wi-Fi|sequential|download+upload|x.test"
        );
        let mut cable = home_measurement();
        cable.interface.as_mut().unwrap().kind = LinkKind::Ethernet;
        let mut upload_only = home_measurement();
        upload_only.phases.remove(0);
        let mut parallel = home_measurement();
        parallel.mode = Mode::Parallel;
        let mut server = home_measurement();
        server.config.host = "nq.example.net".into();
        for other in [cable, upload_only, parallel, server] {
            assert_ne!(run_key(&other).unwrap(), key);
        }
        // Without the router's MAC address there is nothing to compare.
        let mut unknown = home_measurement();
        unknown.interface.as_mut().unwrap().gateway_mac = None;
        assert_eq!(run_key(&unknown), None);
    }

    #[test]
    fn the_file_keeps_its_history_across_runs() {
        let path = scratch("runs").join("history.json");
        let m = home_measurement();
        let d = analyze(&m);
        assert!(record_at(&path, &m, &d).is_none());
        let mut later = home_measurement();
        later.start_date = m.start_date + chrono::Duration::hours(1);
        let c = record_at(&path, &later, &analyze(&later)).unwrap();
        assert_eq!(c.verdict, Verdict::Same);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("aa:bb"), "{text}");
        assert!(!text.to_lowercase().contains("aa:bb"), "{text}");
        let Some(Loaded::History { entries, .. }) = load(&path) else {
            panic!("unreadable: {text}");
        };
        assert_eq!(entries.len(), 2);
        // No temporary files are left behind.
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1);
    }

    #[test]
    fn a_damaged_file_is_kept_aside_and_bad_entries_are_skipped() {
        let dir = scratch("damaged");
        let path = dir.join("history.json");
        std::fs::write(&path, b"[{\"date\": \"truncated").unwrap();
        let Some(Loaded::History { entries, .. }) = load(&path) else {
            panic!("no history");
        };
        assert!(entries.is_empty());
        assert!(dir.join("history.json.bak").exists());

        let good = serde_json::to_value(entry(11, "home", "F", 398.0)).unwrap();
        let file = json!({
            "version": VERSION,
            "salt": to_hex(&[7u8; SALT_LEN]),
            "entries": [good, {"date": null}],
        });
        std::fs::write(&path, file.to_string()).unwrap();
        let Some(Loaded::History { salt, entries }) = load(&path) else {
            panic!("no history");
        };
        assert_eq!(salt, [7u8; SALT_LEN]);
        assert_eq!(entries, [entry(11, "home", "F", 398.0)]);
    }

    #[test]
    fn a_run_with_a_direction_left_ungraded_is_neither_compared_nor_kept() {
        let path = scratch("ungraded").join("history.json");
        let m = home_measurement();
        assert!(record_at(&path, &m, &analyze(&m)).is_none());
        // No upload probe finished: the upload has no grade, the download A+.
        let mut later = home_measurement();
        later.start_date = m.start_date + chrono::Duration::hours(1);
        later.phases[1].summary.window.foreign.clear();
        let d = analyze(&later);
        assert!(d.upload.is_none() && d.grade.is_some(), "{d:?}");
        assert!(record_at(&path, &later, &d).is_none());
        let Some(Loaded::History { entries, .. }) = load(&path) else {
            panic!("no history");
        };
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn a_file_from_a_newer_version_is_left_alone() {
        let path = scratch("newer").join("history.json");
        let newer = json!({ "version": VERSION + 1, "salt": "", "entries": [] }).to_string();
        std::fs::write(&path, &newer).unwrap();
        let m = home_measurement();
        assert!(record_at(&path, &m, &analyze(&m)).is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn a_local_test_server_is_not_recorded() {
        let mut m = home_measurement();
        m.peer = "192.168.1.10:4043".parse().unwrap();
        assert!(record(&m, &analyze(&m)).is_none());
    }

    #[test]
    fn the_json_leaves_out_the_networks_hash() {
        let c = compare(
            &[entry(11, "secret-hash", "F", 398.0)],
            &entry(13, "secret-hash", "A", 22.0),
        )
        .unwrap();
        let json = c.json().to_string();
        assert!(!json.contains("secret-hash"), "{json}");
        assert!(json.contains("\"verdict\":\"Fixed\""), "{json}");
    }
}
