//! Human-readable output: Apple's SUMMARY and verbose layouts, the live
//! progress line, and the DIAGNOSIS section with the advice.

pub mod format;
pub mod json;

use std::fmt::Write as _;

use crate::advice::{Advice, rate_lines};
use crate::diag::iface::LinkKind;
use crate::diag::{Bloat, Diagnosis, Location};
use crate::measure::{Direction, LoadProgress, Measurement, Mode, PhaseOutput};
use format::{apple_rating, bytes, latency, rate, rpm, wrap};

const WIDTH: usize = 79;

/// The phase that measured responsiveness for one direction alone.
fn solo_phase(m: &Measurement, d: Direction) -> Option<&PhaseOutput> {
    m.phases.iter().find(|p| p.directions == [d])
}

/// The round trip that goes with an RPM as printed. Apple derives the one
/// number of a pair from the other after truncating it ("869.565
/// milliseconds | 69 RPM" is 60000 / 69), so the pair always agrees.
fn rpm_latency(rpm_value: f64) -> String {
    latency(60_000.0 / rpm(rpm_value).max(1) as f64)
}

/// "15.125 milliseconds | 4000 RPM": the RPM of the whole milliseconds, as
/// Apple prints it.
fn idle_pair(ms: f64) -> String {
    format!(
        "{} | {} RPM",
        latency(ms),
        rpm(60_000.0 / ms.trunc().max(1.0))
    )
}

fn responsiveness_text(phase: Option<&PhaseOutput>) -> String {
    match phase.and_then(|p| p.summary.rpm) {
        Some(r) => format!(
            "{} ({} | {} RPM)",
            apple_rating(r.rpm),
            rpm_latency(r.rpm),
            rpm(r.rpm)
        ),
        None => "not measured (too few probes finished under load)".to_string(),
    }
}

/// Apple's summary block (macOS 14+ layout).
pub fn summary(m: &Measurement) -> String {
    let mut s = String::from("==== SUMMARY ====\n");
    if let Some(up) = m.direction(Direction::Upload) {
        let _ = writeln!(s, "Uplink capacity: {}", rate(up.goodput_bps()));
    }
    if let Some(down) = m.direction(Direction::Download) {
        let _ = writeln!(s, "Downlink capacity: {}", rate(down.goodput_bps()));
    }
    let parallel = m.phases.iter().find(|p| p.directions.len() > 1);
    if let Some(p) = parallel {
        let _ = writeln!(s, "Responsiveness: {}", responsiveness_text(Some(p)));
    } else {
        for d in [Direction::Upload, Direction::Download] {
            if let Some(p) = solo_phase(m, d) {
                let _ = writeln!(
                    s,
                    "{} Responsiveness: {}",
                    d.link(),
                    responsiveness_text(Some(p))
                );
            }
        }
    }
    match m.idle_latency_ms() {
        Some(ms) => {
            let _ = writeln!(s, "Idle Latency: {}", idle_pair(ms));
        }
        None => s.push_str("Idle Latency: not measured\n"),
    }
    s
}

/// The live line during a load phase, as Apple shows it. With both
/// directions at once only the speeds and the RPM are shown, so the line
/// fits an 80-column terminal.
pub fn progress_line(p: &LoadProgress) -> String {
    if p.directions.len() == 1 {
        let rpm_text = p
            .rpm
            .map(|r| format!(", responsiveness {} RPM", rpm(r)))
            .unwrap_or_default();
        return format!(
            "{}: capacity {}{rpm_text} ({}, {} flows)",
            p.directions[0].link(),
            rate(p.goodput_bps[0]),
            bytes(p.bytes[0]),
            p.flows[0]
        );
    }
    let mut parts: Vec<String> = p
        .directions
        .iter()
        .enumerate()
        .map(|(k, d)| format!("{}: {}", d.link(), rate(p.goodput_bps[k])))
        .collect();
    if let Some(r) = p.rpm {
        parts.push(format!("Responsiveness {} RPM", rpm(r)));
    }
    parts.join(" - ")
}

/// Apple's edge sites are named like `defra1-edge-fx-012.aaplimg.com`:
/// country and city code first.
pub fn server_place(host: &str) -> Option<&'static str> {
    let code: String = host.chars().take_while(char::is_ascii_alphabetic).collect();
    let code = code.to_ascii_lowercase();
    let place = match code.get(..5)? {
        "frpar" => "Paris",
        "frmrs" => "Marseille",
        "defra" => "Frankfurt",
        "deber" => "Berlin",
        "deham" => "Hamburg",
        "demuc" => "Munich",
        "dedus" => "Düsseldorf",
        "nlams" => "Amsterdam",
        "gblon" => "London",
        "gbman" => "Manchester",
        "iedub" => "Dublin",
        "bebru" => "Brussels",
        "itmil" => "Milan",
        "itrom" => "Rome",
        "esmad" => "Madrid",
        "esbcn" => "Barcelona",
        "ptlis" => "Lisbon",
        "chzrh" => "Zurich",
        "atvie" => "Vienna",
        "czprg" => "Prague",
        "plwaw" => "Warsaw",
        "hubud" => "Budapest",
        "robuh" => "Bucharest",
        "bgsof" => "Sofia",
        "grath" => "Athens",
        "trist" => "Istanbul",
        "sesto" => "Stockholm",
        "dkcph" => "Copenhagen",
        "noosl" => "Oslo",
        "fihel" => "Helsinki",
        "aedxb" => "Dubai",
        "iltlv" => "Tel Aviv",
        "usnyc" => "New York",
        "usiad" => "Ashburn",
        "uschi" => "Chicago",
        "usdal" => "Dallas",
        "usmia" => "Miami",
        "usatl" => "Atlanta",
        "uslax" => "Los Angeles",
        "ussjc" => "San Jose",
        "ussea" => "Seattle",
        "usden" => "Denver",
        "cator" => "Toronto",
        "jptyo" => "Tokyo",
        "jposa" => "Osaka",
        "hkhkg" => "Hong Kong",
        "sgsin" => "Singapore",
        "ausyd" => "Sydney",
        "aumel" => "Melbourne",
        "inbom" => "Mumbai",
        "brsao" => "São Paulo",
        _ => return None,
    };
    Some(place)
}

fn is_apple(m: &Measurement) -> bool {
    let h = m.config.host.as_str();
    h.ends_with("cdn-apple.com") || h.ends_with("aaplimg.com") || h.ends_with(".apple.com")
}

/// "Apple (Frankfurt)", or the host name for other servers.
pub fn server_label(m: &Measurement) -> String {
    let endpoint = m.config.connect_host();
    if is_apple(m) {
        match server_place(endpoint) {
            Some(place) => format!("Apple ({place})"),
            None => "Apple".to_string(),
        }
    } else {
        endpoint.to_string()
    }
}

fn isp_label(m: &Measurement) -> Option<String> {
    let company = m.server.client_asn_company.as_deref()?;
    Some(match m.server.client_asn {
        Some(asn) => format!("{company} (AS{asn})"),
        None => company.to_string(),
    })
}

fn link_label(m: &Measurement) -> Option<String> {
    let i = m.interface.as_ref()?;
    if let Some(vpn) = &i.vpn {
        return Some(format!("VPN ({vpn})"));
    }
    if i.kind == LinkKind::Other {
        return None;
    }
    let mut s = i.kind.label().to_string();
    if let Some(w) = &i.wifi {
        if let Some(band) = w.band() {
            let _ = write!(s, " {band}");
        }
        if let Some(dbm) = w.signal_dbm {
            let _ = write!(s, ", {dbm} dBm");
        }
    }
    Some(s)
}

fn bloat_phrase(b: &Bloat) -> String {
    let what = match b.direction {
        Some(Direction::Download) => "while downloading",
        Some(Direction::Upload) => "while uploading",
        None => "under load",
    };
    let more = if b.at_least { " or more" } else { "" };
    format!("+{:.0} ms{more} {what}", b.added_ms)
}

/// The DIAGNOSIS section.
pub fn diagnosis(m: &Measurement, d: &Diagnosis, a: &Advice, history: Option<&str>) -> String {
    let mut s = String::from("==== DIAGNOSIS ====\n");
    if let Some(grade) = d.grade {
        let mut bloats: Vec<&Bloat> = d.bloats().collect();
        bloats.sort_by(|x, y| y.added_ms.total_cmp(&x.added_ms));
        let detail: Vec<String> = bloats.iter().map(|b| bloat_phrase(b)).collect();
        let _ = writeln!(s, "Bufferbloat: {}  ({})", grade.label(), detail.join(", "));
    }
    if let Some(h) = history {
        let _ = writeln!(s, "{}", wrap(h, WIDTH, "", ""));
    }
    s.push('\n');
    let _ = writeln!(s, "{}", wrap(&a.headline, WIDTH, "", ""));
    for (k, e) in a.explanation.iter().enumerate() {
        if k > 0 {
            s.push('\n');
        }
        let _ = writeln!(s, "{}", wrap(e, WIDTH, "", ""));
    }
    if !a.steps.is_empty() {
        s.push_str("\nHow to fix it:\n");
        for (k, step) in a.steps.iter().enumerate() {
            let first = format!("  {}. ", k + 1);
            let rest = " ".repeat(first.len());
            let _ = writeln!(s, "{}", wrap(&step.text, WIDTH, &first, &rest));
            if let Some(rates) = &step.rates {
                for line in rate_lines(rates) {
                    let _ = writeln!(s, "{rest}  {line}");
                }
            }
            for line in &step.detail {
                let _ = writeln!(s, "{}", wrap(line, WIDTH, &rest, &rest));
            }
        }
    }
    if a.closing.is_some() || !a.links.is_empty() {
        s.push('\n');
    }
    if let Some(c) = &a.closing {
        let _ = writeln!(s, "{}", wrap(c, WIDTH, "", ""));
    }
    // A link on a line of its own, so a terminal never breaks it.
    for link in &a.links {
        let _ = writeln!(s, "{}:\n  {}", link.label, link.url);
    }
    for note in &a.notes {
        s.push('\n');
        let _ = writeln!(s, "{}", wrap(note, WIDTH, "Note: ", "      "));
    }
    s.push('\n');
    let mut footer = Vec::new();
    if let Some(isp) = isp_label(m) {
        footer.push(format!("ISP: {isp}"));
    }
    footer.push(format!("Server: {}", server_label(m)));
    if let Some(link) = link_label(m) {
        footer.push(link);
    }
    footer.push(format!(
        "Data used: {}",
        format::bytes_short(m.total_bytes())
    ));
    let _ = writeln!(s, "{}", join_lines(&footer, " | ", WIDTH));
    s
}

/// Joins `parts` with `sep`, starting a new line instead of going past
/// `width`.
fn join_lines(parts: &[String], sep: &str, width: usize) -> String {
    let mut out = String::new();
    let mut line_len = 0;
    for part in parts {
        let len = part.chars().count();
        if line_len > 0 && line_len + sep.len() + len > width {
            out.push('\n');
            line_len = 0;
        } else if line_len > 0 {
            out.push_str(sep);
            line_len += sep.len();
        }
        out.push_str(part);
        line_len += len;
    }
    out
}

fn ms(v: f64) -> String {
    format!("{v:.3} ms")
}

/// The verbose block (-v), printed before the summary.
pub fn verbose(m: &Measurement, d: &Diagnosis) -> String {
    let mut s = String::from("==== VERBOSE RESULTS ====\nCapacity:\n");
    for dir in [Direction::Download, Direction::Upload] {
        if let Some(v) = m.direction(dir) {
            let _ = writeln!(
                s,
                "    {}: {} (accuracy {}), {} transferred, {} flows",
                dir.link(),
                rate(v.goodput_bps()),
                v.goodput_confidence().label(),
                bytes(v.bytes()),
                v.flows()
            );
        }
    }
    s.push_str("Latency:\n");
    if let Some(idle) = m.idle_latency_ms() {
        let tcp: Vec<f64> = m.idle.foreign.iter().map(|f| f.tcp_ms).collect();
        let tls: Vec<f64> = m.idle.foreign.iter().map(|f| f.tls_ms).collect();
        let http: Vec<f64> = m.idle.foreign.iter().map(|f| f.http_ms).collect();
        let t = m.params.trim_percent;
        let tm = |v: &[f64]| crate::stats::trimmed_mean(v, t).unwrap_or(0.0);
        let _ = writeln!(s, "    Idle: {}", idle_pair(idle));
        let _ = writeln!(
            s,
            "        Transport: {} | Security: {} | HTTP: {} | {} probes",
            ms(tm(&tcp)),
            ms(tm(&tls)),
            ms(tm(&http)),
            m.idle.foreign.len()
        );
    }
    for phase in &m.phases {
        let label = if phase.directions.len() > 1 {
            "Responsiveness".to_string()
        } else {
            format!("{} Responsiveness", phase.directions[0].link())
        };
        match phase.summary.rpm {
            Some(r) => {
                let _ = writeln!(
                    s,
                    "    {label}: {}, {} RPM ({}), accuracy {}",
                    apple_rating(r.rpm),
                    rpm(r.rpm),
                    rpm_latency(r.rpm),
                    phase.summary.rpm_confidence.label()
                );
                let _ = writeln!(
                    s,
                    "        Transport: {} | Security: {} | HTTP: {} | HTTP loaded: {}",
                    ms(r.tcp_ms),
                    ms(r.tls_ms),
                    ms(r.http_ms),
                    ms(r.http_loaded_ms)
                );
                let _ = writeln!(
                    s,
                    "        {} foreign and {} self probes in the last {:.0} s; draft category: {}",
                    phase.summary.window.foreign.len(),
                    phase.summary.window.self_ms.len(),
                    phase
                        .ended
                        .saturating_sub(phase.window_started)
                        .as_secs_f64(),
                    format::draft_category(r.rpm)
                );
            }
            None => {
                let _ = writeln!(
                    s,
                    "    {label}: not measured (too few probes finished under load)"
                );
            }
        }
    }
    s.push_str("Bufferbloat:\n");
    for b in d.bloats() {
        let name = b
            .direction
            .map(Direction::link)
            .unwrap_or("Both directions");
        let router = b
            .gateway_added_ms
            .map(|g| format!(", router +{g:.1} ms"))
            .unwrap_or_default();
        let unfinished = match b.unfinished {
            0 => String::new(),
            n => format!(" and {n} unfinished"),
        };
        let _ = writeln!(
            s,
            "    {name}: {} (+{:.1} ms{}: median {:.1} -> {:.1} ms, p90 {:.1} -> {:.1} ms, \
             {} probes{unfinished}{router}), queue: {}",
            b.grade.label(),
            b.added_ms,
            if b.at_least { " or more" } else { "" },
            b.idle_ms,
            b.loaded_median_ms,
            b.idle_p90_ms,
            b.loaded_ms,
            b.samples,
            location_label(b.location)
        );
    }
    s.push_str("Local network:\n");
    if let Some(i) = &m.interface {
        let mut line = format!("    Interface: {} ({})", i.display_name, i.kind.label());
        if let Some(desc) = &i.description {
            let _ = write!(line, ", {desc}");
        }
        let _ = writeln!(s, "{line}");
        if let Some(w) = &i.wifi {
            let mut parts = Vec::new();
            if let Some(std) = &w.standard {
                parts.push(std.clone());
            }
            if let Some(b) = w.band() {
                parts.push(b.to_string());
            }
            if let Some(dbm) = w.signal_dbm {
                parts.push(format!("{dbm} dBm"));
            }
            if let Some(q) = w.quality_percent {
                parts.push(format!("quality {q}%"));
            }
            if let Some(r) = w.rx_mbps {
                parts.push(format!("link {r} Mbit/s"));
            }
            let _ = writeln!(s, "    Wi-Fi: {}", parts.join(", "));
        }
        if let Some(vpn) = &i.vpn {
            let _ = writeln!(s, "    VPN: {vpn}");
        }
    }
    match &m.gateway {
        Some(g) => {
            let method = match g.method {
                Some(crate::diag::gateway::PingMethod::Icmp) => "ping".to_string(),
                Some(crate::diag::gateway::PingMethod::Tcp(p)) => format!("TCP port {p}"),
                None => "no answer".to_string(),
            };
            let answered = g.samples.iter().filter(|x| x.rtt_ms.is_some()).count();
            let address = crate::diag::iface::shareable_gateway(g.gateway)
                .map_or_else(|| "address not shown".to_string(), |a| a.to_string());
            let _ = writeln!(
                s,
                "    Router: {address} ({method}, {answered} of {} answered)",
                g.samples.len()
            );
        }
        None => s.push_str("    Router: not measured\n"),
    }
    if let Some(r) = m.router.as_ref().and_then(|r| r.display()) {
        let _ = writeln!(s, "    Router model (UPnP): {r}");
    }
    s.push_str("Other info:\n");
    let host = m.config.connect_host();
    let label = server_label(m);
    let address = m.peer.ip().to_string();
    let mut extra: Vec<&str> = Vec::new();
    if label != host {
        extra.push(&label);
    }
    if address != host {
        extra.push(&address);
    }
    if extra.is_empty() {
        let _ = writeln!(s, "    Server: {host}");
    } else {
        let _ = writeln!(s, "    Server: {host} ({})", extra.join(", "));
    }
    let _ = writeln!(s, "    Configuration: {}", m.server.config_source);
    let _ = writeln!(
        s,
        "    Protocol: HTTP/2, {}, {}",
        m.tls_version,
        if m.peer.is_ipv6() { "IPv6" } else { "IPv4" }
    );
    if let Some(isp) = isp_label(m) {
        let _ = writeln!(s, "    ISP (from the server): {isp}");
    }
    let _ = writeln!(s, "    Start: {}", m.start_date.format("%Y-%m-%d %H:%M:%S"));
    let _ = writeln!(s, "    End: {}", m.end_date.format("%Y-%m-%d %H:%M:%S"));
    let phases: Vec<String> = m
        .phases
        .iter()
        .map(|p| {
            let name = if p.directions.len() > 1 {
                "load".to_string()
            } else {
                p.directions[0].link().to_lowercase()
            };
            format!("{name} {:.1} s", p.duration().as_secs_f64())
        })
        .collect();
    let _ = writeln!(
        s,
        "    Duration: {:.1} s ({})",
        m.duration.as_secs_f64(),
        phases.join(", ")
    );
    let _ = writeln!(
        s,
        "    Mode: {}",
        match m.mode {
            Mode::Sequential => "sequential (download, then upload)",
            Mode::Parallel => "parallel (download and upload together)",
        }
    );
    let _ = writeln!(
        s,
        "    Method: draft-ietf-ippm-responsiveness-09, interval {} s, networkquality {}",
        m.params.interval.as_secs_f64(),
        env!("CARGO_PKG_VERSION")
    );
    s
}

fn location_label(l: Location) -> &'static str {
    match l {
        Location::Upstream => "modem or provider",
        Location::Local => "local (Wi-Fi or home network)",
        Location::Both => "both local and upstream",
        Location::Unknown => "not located",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advice::advise;
    use crate::diag::analyze;
    use crate::diag::tests::{gateway, measurement, wifi_interface};
    use crate::history::{Comparison, Entry, Verdict};
    use crate::measure::{Rpm, ServerInfo};
    use chrono::TimeZone;

    fn sample() -> Measurement {
        let mut m = measurement(94.0, 418.0);
        m.gateway = Some(gateway(2.0, 3.0, 3.0));
        m.interface = Some(wifi_interface(-56, 5180));
        m.server = ServerInfo {
            config_source: "https://mensura.cdn-apple.com/.well-known/nq".into(),
            client_asn: Some(64500),
            client_asn_company: Some("EXAMPLE-NET".into()),
        };
        m.config.host = "mensura.cdn-apple.com".into();
        m.config.test_endpoint = Some("defra1-edge-fx-012.aaplimg.com".into());
        m.phases[0].summary.goodput_bps = vec![94_870_000.0];
        m.phases[1].summary.goodput_bps = vec![19_214_000.0];
        m.phases[0].bytes = vec![120_000_000];
        m.phases[1].bytes = vec![30_000_000];
        m.phases[0].summary.rpm = Some(Rpm {
            rpm: 680.9,
            foreign_rpm: 700.0,
            loaded_rpm: 661.8,
            tcp_ms: 80.0,
            tls_ms: 85.0,
            http_ms: 92.0,
            http_loaded_ms: 90.0,
        });
        m.phases[1].summary.rpm = Some(Rpm {
            rpm: 145.5,
            foreign_rpm: 150.0,
            loaded_rpm: 141.0,
            tcp_ms: 400.0,
            tls_ms: 410.0,
            http_ms: 390.0,
            http_loaded_ms: 425.0,
        });
        m
    }

    #[test]
    fn summary_matches_apples_sequential_layout() {
        let m = sample();
        insta::assert_snapshot!(summary(&m), @r"
        ==== SUMMARY ====
        Uplink capacity: 19.214 Mbps
        Downlink capacity: 94.870 Mbps
        Uplink Responsiveness: Low (413.793 milliseconds | 145 RPM)
        Downlink Responsiveness: Medium (88.235 milliseconds | 680 RPM)
        Idle Latency: 20.000 milliseconds | 3000 RPM
        ");
    }

    #[test]
    fn number_pairs_agree_as_apple_prints_them() {
        // Apple's own output: "869.565 milliseconds | 69 RPM" and
        // "15.125 milliseconds | 4000 RPM".
        assert_eq!(rpm_latency(69.4), "869.565 milliseconds");
        assert_eq!(idle_pair(15.125), "15.125 milliseconds | 4000 RPM");
        assert_eq!(idle_pair(0.4), "0.400 milliseconds | 60000 RPM");
    }

    #[test]
    fn diagnosis_section_reads_well() {
        let m = sample();
        let d = analyze(&m);
        let a = advise(&m, &d);
        insta::assert_snapshot!(diagnosis(&m, &d, &a, None));
    }

    /// What the program prints: the summary, a blank line, the diagnosis.
    fn printed(m: &Measurement, history: Option<&str>) -> String {
        let d = analyze(m);
        let a = advise(m, &d);
        format!("{}\n{}", summary(m), diagnosis(m, &d, &a, history))
    }

    /// The sample line after Smart Queue Management at the suggested speeds,
    /// with the comparison to the sample run before it.
    fn sample_after_sqm() -> String {
        let mut m = measurement(29.0, 42.0);
        m.gateway = Some(gateway(2.0, 2.4, 2.6));
        m.interface = Some(wifi_interface(-56, 5180));
        m.server = sample().server;
        m.config.host = "mensura.cdn-apple.com".into();
        m.config.test_endpoint = Some("defra1-edge-fx-012.aaplimg.com".into());
        m.phases[0].summary.goodput_bps = vec![79_412_000.0];
        m.phases[1].summary.goodput_bps = vec![16_908_000.0];
        m.phases[0].bytes = vec![101_000_000];
        m.phases[1].bytes = vec![21_000_000];
        m.phases[0].summary.rpm = Some(Rpm {
            rpm: 1980.6,
            foreign_rpm: 2000.0,
            loaded_rpm: 1961.0,
            tcp_ms: 29.0,
            tls_ms: 30.0,
            http_ms: 31.0,
            http_loaded_ms: 30.5,
        });
        m.phases[1].summary.rpm = Some(Rpm {
            rpm: 1412.4,
            foreign_rpm: 1430.0,
            loaded_rpm: 1395.0,
            tcp_ms: 41.0,
            tls_ms: 42.0,
            http_ms: 43.0,
            http_loaded_ms: 43.5,
        });
        let d = analyze(&m);
        let added = d.bloats().map(|b| b.added_ms).fold(0.0, f64::max);
        let comparison = Comparison {
            previous: Entry {
                date: chrono::Local
                    .with_ymd_and_hms(2026, 12, 11, 21, 4, 0)
                    .unwrap(),
                network: "hash".into(),
                grade: "D".into(),
                added_ms: 398.0,
                at_least: false,
                download_mbps: Some(94.9),
                upload_mbps: Some(19.2),
            },
            verdict: Verdict::Fixed,
            now_at_least: false,
        };
        let history = comparison.text(d.grade.expect("graded"), added);
        printed(&m, Some(&history))
    }

    #[test]
    fn the_readme_shows_what_the_program_prints() {
        let readme = include_str!("../../README.md");
        let demo = include_str!("../../docs/assets/demo.svg");
        let before = printed(&sample(), None);
        let after = sample_after_sqm();
        for run in [&before, &after] {
            assert!(
                readme.contains(run.as_str()),
                "update the example in README.md to:\n{run}"
            );
        }
        // The demo shows both runs in full, one line of output per <text>
        // element.
        for line in before.lines().chain(after.lines()) {
            if line.is_empty() {
                continue;
            }
            let line = line
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            assert!(
                demo.contains(&format!(">{line}</text>")),
                "update docs/assets/demo.svg: it lacks {line:?}"
            );
        }
    }

    #[test]
    fn progress_lines() {
        let p = LoadProgress {
            directions: vec![Direction::Download],
            goodput_bps: vec![248_590_000.0],
            bytes: vec![46_497_000],
            flows: vec![2],
            rpm: Some(1215.7),
            elapsed: std::time::Duration::from_secs(3),
        };
        assert_eq!(
            progress_line(&p),
            "Downlink: capacity 248.590 Mbps, responsiveness 1215 RPM (46.497 MB, 2 flows)"
        );
        let p = LoadProgress {
            directions: vec![Direction::Download, Direction::Upload],
            goodput_bps: vec![248_590_000.0, 20_000_000.0],
            bytes: vec![46_497_000, 4_000_000],
            flows: vec![2, 2],
            rpm: Some(500.0),
            elapsed: std::time::Duration::from_secs(3),
        };
        assert_eq!(
            progress_line(&p),
            "Downlink: 248.590 Mbps - Uplink: 20.000 Mbps - Responsiveness 500 RPM"
        );
    }

    #[test]
    fn long_footers_wrap_between_parts() {
        let parts: Vec<String> = ["aaaa", "bbbb", "cccc"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(join_lines(&parts, " | ", 11), "aaaa | bbbb\ncccc");
        assert_eq!(join_lines(&parts, " | ", 80), "aaaa | bbbb | cccc");
        assert_eq!(join_lines(&parts[..1], " | ", 2), "aaaa");
    }

    #[test]
    fn apple_edge_sites_have_places() {
        assert_eq!(
            server_place("defra1-edge-fx-012.aaplimg.com"),
            Some("Frankfurt")
        );
        assert_eq!(
            server_place("deham2-edge-bx-012.aaplimg.com"),
            Some("Hamburg")
        );
        assert_eq!(server_place("example.net"), None);
        assert_eq!(server_place("ab"), None);
        assert_eq!(server_label(&sample()), "Apple (Frankfurt)");
    }

    #[test]
    fn verbose_mentions_every_part() {
        let m = sample();
        let d = analyze(&m);
        let v = verbose(&m, &d);
        for needle in [
            "Downlink: 94.870 Mbps (accuracy High)",
            "Uplink Responsiveness: Low, 145 RPM",
            "HTTP loaded: 425.000 ms",
            "Uplink: D (+398.0 ms: median 20.0 -> 418.0 ms, p90 20.0 -> 418.0 ms, 40 probes",
            "in the last 4 s",
            "queue: modem or provider",
            "Interface: Wi-Fi (Wi-Fi)",
            "5 GHz, -56 dBm",
            "Router: 192.168.1.1 (ping, 240 of 240 answered)",
            "ISP (from the server): EXAMPLE-NET (AS64500)",
            "Protocol: HTTP/2, TLS 1.3, IPv4",
        ] {
            assert!(v.contains(needle), "missing {needle:?} in\n{v}");
        }
    }
}
