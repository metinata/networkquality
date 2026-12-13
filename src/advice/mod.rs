//! Turns a diagnosis into plain language and concrete steps.
//!
//! The rule for every sentence here: someone who has never heard the word
//! "bufferbloat" should understand what is wrong and know what to do next.

pub mod vendors;

use serde::Serialize;

use crate::diag::iface::LinkKind;
use crate::diag::{Bloat, Diagnosis, Grade, Location, Note};
use crate::measure::{Direction, Measurement, Mode};
use vendors::{Speeds, Sqm, Vendor};

pub const GUIDE_URL: &str = "https://github.com/metinata/networkquality/blob/main/docs/fix.md";

#[derive(Debug, Clone, Default, Serialize)]
pub struct Advice {
    /// One sentence: the verdict.
    pub headline: String,
    /// Paragraphs: what it means in daily life and where it comes from.
    pub explanation: Vec<String>,
    /// Numbered steps to fix it.
    pub steps: Vec<Step>,
    /// Things that may distort the result, or context for it.
    pub notes: Vec<String>,
    /// The last line, such as "run again to see the difference".
    pub closing: Option<String>,
    /// Sections of the guide that fit this result.
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Step {
    pub text: String,
    /// The speeds to enter, when the step sets up SQM.
    pub rates: Option<ShaperRates>,
    /// More text under the step, such as the router's menu path.
    pub detail: Vec<String>,
}

impl Step {
    fn new(text: impl Into<String>) -> Step {
        Step {
            text: text.into(),
            ..Step::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

impl Link {
    fn guide(label: &str, anchor: Option<&str>) -> Link {
        Link {
            label: label.to_string(),
            url: match anchor {
                Some(a) => format!("{GUIDE_URL}#{a}"),
                None => GUIDE_URL.to_string(),
            },
        }
    }
}

/// The speeds to enter in an SQM shaper, and what they come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct ShaperRates {
    pub upload_mbps: Option<f64>,
    pub download_mbps: Option<f64>,
    pub measured_upload_mbps: Option<f64>,
    pub measured_download_mbps: Option<f64>,
}

/// Shares of the measured capacity to shape to. The queue must form in the
/// router, so the shaper has to be a bit slower than the line: 90 % for
/// upload, 85 % for download (download shaping is less precise).
pub const UPLOAD_SHARE: f64 = 0.90;
pub const DOWNLOAD_SHARE: f64 = 0.85;

pub fn shaper_rates(m: &Measurement) -> ShaperRates {
    let mbps = |d| {
        m.direction(d)
            .map(|v| v.goodput_bps() / 1e6)
            .filter(|v| *v > 0.0)
    };
    let up = mbps(Direction::Upload);
    let down = mbps(Direction::Download);
    ShaperRates {
        upload_mbps: up.map(|v| v * UPLOAD_SHARE),
        download_mbps: down.map(|v| v * DOWNLOAD_SHARE),
        measured_upload_mbps: up,
        measured_download_mbps: down,
    }
}

/// The speeds as aligned lines:
/// `upload     17.2 Mbit/s   (90% of the measured 19.2)`.
pub fn rate_lines(r: &ShaperRates) -> Vec<String> {
    let line = |name: &str, rate: Option<f64>, measured: Option<f64>, share: f64| {
        let (rate, measured) = (rate?, measured?);
        Some(format!(
            "{name:<9}{:>6} Mbit/s   ({:.0}% of the measured {})",
            format_mbit(rate),
            share * 100.0,
            // Rounded down as the speed is, so that the two agree.
            format_mbit(measured)
        ))
    };
    [
        line(
            "upload",
            r.upload_mbps,
            r.measured_upload_mbps,
            UPLOAD_SHARE,
        ),
        line(
            "download",
            r.download_mbps,
            r.measured_download_mbps,
            DOWNLOAD_SHARE,
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// "806", "17.2", "0.45": rounded down, so the shaper stays below the line,
/// and precise to about 1 %, so it does not give away more than the share.
pub fn format_mbit(v: f64) -> String {
    if v >= 100.0 {
        format!("{}", v.floor() as u64)
    } else if v >= 1.0 {
        format!("{:.1}", (v * 10.0).floor() / 10.0)
    } else {
        format!("{:.2}", (v * 100.0).floor() / 100.0)
    }
}

/// "0.4 seconds", "74 milliseconds".
pub fn format_delay(ms: f64) -> String {
    if ms >= 100.0 {
        format!("{:.1} seconds", ms / 1000.0)
    } else {
        match ms.round().max(1.0) as u64 {
            1 => "1 millisecond".to_string(),
            n => format!("{n} milliseconds"),
        }
    }
}

/// "about 74 milliseconds", or "at least 2.5 seconds" when probes did not
/// finish and the real delay is longer.
fn delay_phrase(b: &Bloat) -> String {
    let qualifier = if b.at_least { "at least" } else { "about" };
    format!("{qualifier} {}", format_delay(b.added_ms))
}

/// Transfers that run as fast as the line allows, whatever its speed.
fn examples(direction: Option<Direction>) -> &'static str {
    match direction {
        Some(Direction::Upload) => "a photo backup, a cloud sync, sending a large file",
        Some(Direction::Download) => "a game update, a system update, a large download",
        None => "updates, backups, large downloads",
    }
}

fn verb(direction: Option<Direction>) -> &'static str {
    match direction {
        Some(Direction::Upload) => "uploads",
        Some(Direction::Download) => "downloads",
        None => "uses the connection heavily",
    }
}

/// Turkish providers, by the name of the network the server saw.
fn is_turkish_isp(company: &str) -> bool {
    [
        "turknet",
        "ttnet",
        "turk telekom",
        "türk telekom",
        "turktelekom",
        "turk telekomunikasyon",
        "türk telekomünikasyon",
        "superonline",
        "turkcell",
        "tellcom",
        "vodafone net",
        "vodafonenet",
        "vodafone tr",
        "vodafoneturkey",
        "turksat",
        "türksat",
        "kablonet",
        "millenicom",
        "d smart",
        "dsmart",
    ]
    .iter()
    .any(|w| vendors::has_words(company, w))
}

pub fn advise(m: &Measurement, d: &Diagnosis) -> Advice {
    let mut a = Advice::default();
    let (Some(grade), Some(worst)) = (d.grade, d.worst()) else {
        a.headline = "The test could not measure the delay under load, so there is no \
                      bufferbloat grade."
            .into();
        a.notes = d.notes.iter().filter_map(|n| note_text(n, d)).collect();
        return a;
    };
    let wifi = d.link == Some(LinkKind::Wifi);
    let vpn = m.interface.as_ref().and_then(|i| i.vpn.as_deref());
    let fast = m
        .direction(Direction::Download)
        .is_some_and(|v| v.goodput_bps() >= 25e6);
    let subject = if d.local_server {
        "Your local network"
    } else {
        "Your connection"
    };
    // With one direction ungraded, the grade speaks for the other only.
    let busy = match d.notes.iter().find_map(|n| match n {
        Note::Ungraded { direction } => Some(*direction),
        _ => None,
    }) {
        Some(Direction::Upload) => "when downloads keep it busy",
        Some(Direction::Download) => "when uploads keep it busy",
        None => "when it is busy",
    };

    a.headline = match grade {
        Grade::APlus | Grade::A => format!("{subject} stays responsive {busy}."),
        Grade::B => format!("{subject} gets a little laggy {busy}."),
        Grade::C if fast => format!("{subject} is fast, but it gets laggy {busy}."),
        Grade::C => format!("{subject} gets laggy {busy}."),
        _ if fast => format!("{subject} is fast, but it gets very laggy {busy}."),
        _ => format!("{subject} gets very laggy {busy}."),
    };

    // What it means.
    if grade.needs_attention() {
        let mut text = format!(
            "While something {} ({}), everything else waits {} longer",
            verb(worst.direction),
            examples(worst.direction),
            delay_phrase(worst)
        );
        text.push_str(if grade == Grade::B {
            ". Most people will not notice, but games and video calls can stutter."
        } else {
            ": video calls freeze, games lag and pages load slowly."
        });
        let other = d.bloats().find(|b| {
            b.direction.is_some() && b.direction != worst.direction && b.grade.needs_attention()
        });
        if let Some(other) = other {
            let what = match other.direction {
                Some(Direction::Upload) => "Uploads",
                _ => "Downloads",
            };
            text.push_str(&format!(" {what} add {}.", delay_phrase(other)));
        }
        a.explanation.push(text);
        let place = if d.local_server {
            Some(
                "The delay builds up on the way to the test server: in the Wi-Fi, a cable, \
                 a switch, or the server itself."
                    .to_string(),
            )
        } else if vpn.is_some() {
            None
        } else {
            location_sentence(d.location, d.link, grade == Grade::B)
        };
        a.explanation.extend(place);
    } else {
        a.explanation.push(format!(
            "Even with the line full, everything else waits only {} longer. Video calls \
             and games will not lag because of other traffic.",
            delay_phrase(worst)
        ));
    }

    // What to do.
    if grade.needs_attention() {
        if let Some(name) = vpn {
            // Its numbers describe the VPN, not the line: no settings from them.
            a.steps.push(Step::new(format!(
                "Turn off the VPN ({name}) and run networkquality again. With the VPN on, \
                 the test measured the way through it, so it cannot tell what to change \
                 in your own network."
            )));
            a.notes = d.notes.iter().filter_map(|n| note_text(n, d)).collect();
            return a;
        }
        if d.local_server {
            a.steps.extend(local_steps(wifi, true));
            if wifi {
                a.links.push(Link::guide("More help", Some("wifi")));
            }
        } else if d.link == Some(LinkKind::Cellular) {
            // No router of the user's own: the queue is in the mobile network.
            a.steps.push(Step::new(
                "Pause or limit large transfers while lag matters: on a mobile connection \
                 the delay builds up mostly in the mobile network, which no setting of \
                 yours reaches.",
            ));
        } else {
            // Speeds measured with both directions loaded at once, or while
            // the link stalled, are lower than the line's: no settings then.
            let stalled = d.notes.contains(&Note::Stalled);
            let rates = (m.mode == Mode::Sequential && !stalled).then(|| shaper_rates(m));
            let no_rates = if stalled {
                SPEEDS_AFTER_A_STALL
            } else {
                SPEEDS_FROM_SEQUENTIAL
            };
            let vendor = m
                .router
                .as_ref()
                .and_then(|r| vendors::find(&r.search_text()));
            let router_name = m.router.as_ref().and_then(|r| r.display());
            let own_router = !d.notes.contains(&Note::DirectToProvider);
            let sqm = || {
                sqm_steps(&SqmContext {
                    rates,
                    no_rates,
                    vendor,
                    router_name: router_name.as_deref(),
                    worst,
                    grade,
                    own_router,
                })
            };
            let mut wifi_link = false;
            match d.location {
                Location::Local => {
                    a.steps.extend(local_steps(wifi, false));
                    wifi_link = true;
                }
                // The Wi-Fi first: the speeds came through it, and a slow
                // Wi-Fi link would make them too low.
                Location::Both if wifi => {
                    a.steps.extend(local_steps(wifi, false));
                    a.steps.extend(sqm());
                    wifi_link = true;
                }
                Location::Both => {
                    a.steps.extend(sqm());
                    a.steps.extend(local_steps(wifi, false));
                }
                Location::Unknown if wifi => {
                    a.steps.push(Step::new(
                        "First find out whether the Wi-Fi is the cause: run networkquality \
                         again over an Ethernet cable, or right next to the router. If the \
                         delay is much smaller there, improve the Wi-Fi (see the guide) \
                         instead of the steps below.",
                    ));
                    a.steps.extend(sqm());
                    wifi_link = true;
                }
                Location::Upstream | Location::Unknown => a.steps.extend(sqm()),
            }
            // A local queue needs no SQM, so no link to its section: the Wi-Fi
            // section below covers cables and mesh links too.
            if d.location != Location::Local {
                let anchor = vendor.map(|v| v.anchor).unwrap_or("sqm");
                a.links.push(Link::guide("More help", Some(anchor)));
            }
            if wifi_link {
                let label = if d.location == Location::Local {
                    "More help"
                } else {
                    "Wi-Fi"
                };
                a.links.push(Link::guide(label, Some("wifi")));
            }
            let turkish = m
                .server
                .client_asn_company
                .as_deref()
                .is_some_and(is_turkish_isp);
            if turkish && d.location != Location::Local {
                a.links
                    .push(Link::guide("Turkish providers", Some("turkey")));
            }
        }
        a.closing = Some("After a change, run networkquality again to see the difference.".into());
    }

    a.notes = d.notes.iter().filter_map(|n| note_text(n, d)).collect();
    a
}

/// Where the delay builds up, said less firmly at grade B, where the
/// router's own pings are as noisy as the difference.
fn location_sentence(location: Location, link: Option<LinkKind>, mild: bool) -> Option<String> {
    let local_name = if link == Some(LinkKind::Wifi) {
        "your Wi-Fi"
    } else {
        "your home network"
    };
    let sentence = match location {
        Location::Upstream => format!(
            "the delay builds up in your modem or router (or at your internet provider), \
             not in {local_name}."
        ),
        Location::Local if link == Some(LinkKind::Wifi) => {
            "the delay builds up in your Wi-Fi, between this computer and the router. \
             Router settings for the internet line cannot fix this."
                .into()
        }
        Location::Local => "the delay builds up between this computer and the router, not \
                            at your internet provider."
            .into(),
        Location::Both => {
            format!(
                "the delay builds up in two places: in {local_name} and in your modem or router."
            )
        }
        Location::Unknown => return None,
    };
    Some(if mild {
        format!("Most likely, {sentence}")
    } else {
        let mut s = sentence;
        s[..1].make_ascii_uppercase();
        s
    })
}

/// Steps for a delay between this computer and the router (or, with
/// `to_server`, a test server on the local network).
fn local_steps(wifi: bool, to_server: bool) -> Vec<Step> {
    if wifi {
        let check = if to_server {
            "Use an Ethernet cable where lag matters (game console, work computer)."
        } else {
            "Use an Ethernet cable where lag matters (game console, work computer). Then \
             run networkquality over the cable to check your line on its own."
        };
        vec![
            Step::new(
                "Improve the Wi-Fi link: move closer to the router, or connect to its 5 GHz \
                 or 6 GHz network.",
            ),
            Step::new(check),
        ]
    } else if to_server {
        vec![Step::new(
            "Something between this computer and the test server is too slow for the \
             load: a switch, a powerline adapter, a mesh link, or one of the two computers.",
        )]
    } else {
        vec![Step::new(
            "Restart your router. If the delay stays, something between this computer and \
             the router is too slow for your line: the router itself, a switch, a powerline \
             adapter or a mesh link.",
        )]
    }
}

struct SqmContext<'a> {
    /// The speeds to enter; `None` when the test cannot provide them.
    rates: Option<ShaperRates>,
    /// What to say instead of the speeds.
    no_rates: &'static str,
    vendor: Option<&'static Vendor>,
    router_name: Option<&'a str>,
    worst: &'a Bloat,
    grade: Grade,
    /// False when this computer connects straight to the provider.
    own_router: bool,
}

/// Said instead of the speeds when the test cannot give them.
const SPEEDS_FROM_SEQUENTIAL: &str = "To see the speeds to enter, run networkquality again \
                                      without --parallel: it then measures each direction \
                                      on its own.";
const SPEEDS_AFTER_A_STALL: &str = "The speed dropped during this test, so run \
                                    networkquality again to see the speeds to enter.";

/// "On the new router, turn on SQM and set these speeds:" and the speeds.
fn new_router_step(who: &str, c: &SqmContext) -> Step {
    match c.rates {
        Some(r) => Step {
            text: format!("On {who}, turn on SQM and set these speeds:"),
            rates: Some(r),
            detail: Vec::new(),
        },
        None => Step::new(format!("On {who}, turn on SQM. {}", c.no_rates)),
    }
}

fn sqm_steps(c: &SqmContext) -> Vec<Step> {
    let mut steps = Vec::new();
    let mild = c.grade == Grade::B;
    let speeds = c.vendor.map_or(Speeds::Enter, |v| v.speeds);
    match c.vendor {
        _ if !c.own_router => {
            steps.push(Step::new(
                "Put a router that has Smart Queue Management (SQM) between the modem and \
                 your devices, so that all traffic passes through it.",
            ));
            steps.push(new_router_step("that router", c));
        }
        Some(v) if speeds == Speeds::Autorate => {
            let name = c.router_name.unwrap_or(v.name);
            if mild {
                // As good as such a line gets with the equipment it came with.
                steps.push(Step::new(format!(
                    "Your router ({name}) already keeps its queue short and has no \
                     settings for it, so there is nothing to change at grade B."
                )));
                return steps;
            }
            steps.push(Step::new(format!(
                "Your router ({name}) has no settings that fix this. {} Fixed SQM speeds \
                 do not work well on {}, because its speed keeps changing; cake-autorate \
                 follows it.",
                v.how, v.name
            )));
        }
        Some(v) if v.sqm == Sqm::No => {
            let name = c.router_name.unwrap_or(v.name);
            let lead = if mild {
                format!(
                    "Your router ({name}) has no setting that fixes this. A B is mild; if \
                     games or calls matter to you, put"
                )
            } else {
                format!("Your router ({name}) cannot fix this. {} Put", v.how)
            };
            steps.push(Step::new(format!(
                "{lead} a router that has Smart Queue Management (SQM) between the modem \
                 and your devices, so that all traffic passes through it."
            )));
            steps.push(new_router_step("the new router", c));
        }
        _ => {
            let on = match c.router_name {
                Some(name) => format!("on your router ({name})"),
                None => "on your router".to_string(),
            };
            let also_called = "It may be called SQM, Smart Queue, QoS with fq_codel or CAKE, \
                               or Anti-Bufferbloat.";
            let mut step = match (speeds, c.rates) {
                (Speeds::Automatic, _) => Step::new(format!(
                    "Turn on Smart Queue Management (SQM) {on}. It measures the speeds \
                     itself, so there is nothing to enter."
                )),
                (_, Some(r)) => Step {
                    text: format!(
                        "Turn on Smart Queue Management (SQM) {on} and set the speeds \
                         below. {also_called}"
                    ),
                    rates: Some(r),
                    detail: if mild {
                        vec![
                            "If SQM is already on, keep your current speeds; lower them by \
                             about 10% only if you see a C or worse."
                                .into(),
                        ]
                    } else {
                        Vec::new()
                    },
                },
                (_, None) => Step::new(format!(
                    "Turn on Smart Queue Management (SQM) {on}. {also_called} {}",
                    c.no_rates
                )),
            };
            step.detail.extend(c.vendor.map(|v| v.how.to_string()));
            steps.push(step);
            if c.vendor.is_none_or(|v| v.sqm != Sqm::Yes) {
                steps.push(Step::new(
                    "If your router has no such setting (most modems from internet providers \
                     do not), put a router that has one between the modem and your devices. \
                     OpenWrt-based routers (such as GL.iNet), eero, UniFi and MikroTik have it.",
                ));
            }
        }
    }
    steps.push(Step::new(match c.worst.direction {
        Some(Direction::Upload) => {
            "Until then, limit uploads where they start: cap the upload speed of OneDrive, \
             Google Drive, iCloud or Dropbox, and schedule backups for the night."
        }
        Some(Direction::Download) => {
            "Until then, limit big downloads where they start: Steam and other game \
             launchers can cap their speed, and so can Windows Update (Settings > Windows \
             Update > Advanced options > Delivery Optimization)."
        }
        None => {
            "Until then, limit heavy transfers where they start: backup and sync apps, game \
             launchers and system updates can cap their speed."
        }
    }));
    steps
}

fn note_text(note: &Note, d: &Diagnosis) -> Option<String> {
    let needs_attention = d.grade.is_some_and(Grade::needs_attention);
    let local_name = if d.link == Some(LinkKind::Wifi) {
        "your Wi-Fi"
    } else {
        "your home network"
    };
    Some(match note {
        // With a delay, the first step already says this.
        Note::Vpn { .. } if needs_attention => return None,
        Note::Vpn { name } => format!(
            "A VPN is on ({name}). The test measured the path through the VPN. Turn it off \
             and run networkquality again to test your own connection."
        ),
        Note::WeakWifi {
            signal_dbm,
            quality_percent,
        } => {
            let level = match (signal_dbm, quality_percent) {
                (Some(dbm), _) => format!(" ({dbm} dBm)"),
                (None, Some(q)) => format!(" ({q}%)"),
                _ => String::new(),
            };
            format!(
                "Your Wi-Fi signal is weak{level}. A weak signal causes lag on its own: move \
                 closer to the router or use Ethernet."
            )
        }
        Note::Band24 => "You are on 2.4 GHz Wi-Fi, which is slower and more crowded. Use the \
                         router's 5 GHz network if it has one."
            .into(),
        Note::BusyAtStart { spread_ms } => format!(
            "The connection was not idle when the test started (latency varied by {:.0} ms). \
             Another device or app may have been using it, so the results may be off. Run \
             the test again when the network is quiet.",
            spread_ms
        ),
        Note::DistantServer { idle_ms } => format!(
            "The test server is far away ({:.0} ms round trip). That keeps the RPM numbers \
             low, but it is distance, not something you can fix.",
            idle_ms
        ),
        Note::Unsettled => "Some results did not settle before the time limit. Run the test \
                            again, or give it more time with -M 60."
            .into(),
        Note::Cellular => "You are on a mobile connection. Its delay under load depends \
                           mostly on the mobile network, not on your settings."
            .into(),
        Note::FewSamples { samples: 1 } => {
            "Only 1 measurement completed under load, so the grade is a rough estimate.".into()
        }
        Note::FewSamples { samples } => format!(
            "Only {samples} measurements completed under load, so the grade is a rough estimate."
        ),
        Note::GatewaySilent if d.location == Location::Unknown => format!(
            "Your router did not answer pings, so the tool could not tell whether the delay \
             builds up in {local_name} or beyond your router."
        ),
        Note::GatewaySilent => return None,
        Note::UploadFromBody => format!(
            "Your system does not report how much of the upload reached the server, so the \
             upload speed may read high, and the upload speed for SQM with it. If another \
             speed test shows a lower upload speed, set SQM to {:.0}% of that instead.",
            UPLOAD_SHARE * 100.0
        ),
        Note::Unfinished { probes } => format!(
            "Some measurements under load ({probes}) took so long that they never finished. \
             They count with the least time they can have taken, so the real delay is even \
             longer than shown."
        ),
        Note::LocalServer => "The test server is on your local network, so this tested your \
                              home network, not your internet line. To test the line, run \
                              networkquality without -C."
            .into(),
        Note::DirectToProvider if needs_attention => "This computer connects straight to \
            your provider's network, with no router of your own in between, so the tool \
            could not check where the delay builds up."
            .into(),
        Note::DirectToProvider => return None,
        Note::Stalled => "The connection slowed down sharply near the end of the test (a \
                          Wi-Fi drop or a modem resync can do this), so its speed may read \
                          low. Run the test again."
            .into(),
        Note::Ungraded { direction } => {
            let (this, other) = match direction {
                Direction::Download => ("download", "upload"),
                Direction::Upload => ("upload", "download"),
            };
            format!(
                "The {this} got no grade: no latency measurement finished while it was \
                 loaded. The grade is for the {other} alone. Run the test again."
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::iface::InterfaceInfo;
    use crate::diag::router::RouterInfo;
    use crate::diag::tests::{gateway, measurement, wifi_interface};
    use crate::diag::{Location, analyze};
    use crate::measure::{ServerInfo, Unfinished};
    use std::time::Duration;

    fn all_text(a: &Advice) -> String {
        let mut s = a.headline.clone();
        for e in &a.explanation {
            s.push('\n');
            s.push_str(e);
        }
        for step in &a.steps {
            s.push('\n');
            s.push_str(&step.text);
            if let Some(r) = &step.rates {
                for line in rate_lines(r) {
                    s.push('\n');
                    s.push_str(&line);
                }
            }
            for d in &step.detail {
                s.push('\n');
                s.push_str(d);
            }
        }
        for n in &a.notes {
            s.push('\n');
            s.push_str(n);
        }
        s
    }

    fn urls(a: &Advice) -> Vec<&str> {
        a.links.iter().map(|l| l.url.as_str()).collect()
    }

    fn advice_for(m: &Measurement) -> (Advice, String) {
        let a = advise(m, &analyze(m));
        let text = all_text(&a);
        (a, text)
    }

    fn router(manufacturer: &str, model: &str) -> Option<RouterInfo> {
        Some(RouterInfo {
            manufacturer: Some(manufacturer.into()),
            model_name: Some(model.into()),
            ..RouterInfo::default()
        })
    }

    fn wired(gateway: &str) -> InterfaceInfo {
        let mut i = wifi_interface(-50, 5180);
        i.kind = LinkKind::Ethernet;
        i.wifi = None;
        i.gateway = Some(gateway.parse().unwrap());
        i
    }

    #[test]
    fn rounds_rates_down_and_formats_delays() {
        assert_eq!(format_mbit(806.4), "806");
        assert_eq!(format_mbit(82.64), "82.6");
        assert_eq!(format_mbit(10.96), "10.9");
        assert_eq!(format_mbit(8.66), "8.6");
        assert_eq!(format_mbit(0.459), "0.45");
        assert_eq!(format_delay(398.0), "0.4 seconds");
        assert_eq!(format_delay(1234.0), "1.2 seconds");
        assert_eq!(format_delay(74.4), "74 milliseconds");
        assert_eq!(format_delay(0.2), "1 millisecond");
    }

    #[test]
    fn rate_lines_align() {
        let r = ShaperRates {
            upload_mbps: Some(17.29),
            download_mbps: Some(806.4),
            measured_upload_mbps: Some(19.21),
            measured_download_mbps: Some(948.7),
        };
        assert_eq!(
            rate_lines(&r),
            [
                "upload     17.2 Mbit/s   (90% of the measured 19.2)",
                "download    806 Mbit/s   (85% of the measured 948)",
            ]
        );
        assert!(rate_lines(&ShaperRates::default()).is_empty());
    }

    #[test]
    fn upstream_bloat_gets_sqm_with_numbers() {
        let mut m = measurement(94.0, 418.0);
        m.gateway = Some(gateway(2.0, 3.0, 3.0));
        // 100 Mbit/s down and 20 Mbit/s up.
        m.phases[0].summary.goodput_bps = vec![94.87e6];
        m.phases[1].summary.goodput_bps = vec![19.214e6];
        let d = analyze(&m);
        assert_eq!(d.location, Location::Upstream);
        let a = advise(&m, &d);
        let text = all_text(&a);
        assert!(
            a.headline.contains("fast, but it gets very laggy"),
            "{}",
            a.headline
        );
        assert!(text.contains("While something uploads"), "{text}");
        assert!(text.contains("about 0.4 seconds longer"), "{text}");
        assert!(
            text.contains("Downloads add about 74 milliseconds"),
            "{text}"
        );
        assert!(text.contains("modem or router"), "{text}");
        assert!(
            text.contains("upload     17.2 Mbit/s   (90% of the measured 19.2)"),
            "{text}"
        );
        assert!(
            text.contains("download   80.6 Mbit/s   (85% of the measured 94.8)"),
            "{text}"
        );
        assert!(text.contains("limit uploads"), "{text}");
        assert!(a.closing.is_some());
        assert_eq!(urls(&a), [format!("{GUIDE_URL}#sqm")]);
    }

    #[test]
    fn local_wifi_bloat_does_not_recommend_sqm() {
        let mut m = measurement(220.0, 30.0);
        m.gateway = Some(gateway(3.0, 180.0, 5.0));
        m.interface = Some(wifi_interface(-60, 5180));
        m.server.client_asn_company = Some("TTNET".into());
        let (a, text) = advice_for(&m);
        assert!(text.contains("The delay builds up in your Wi-Fi"), "{text}");
        assert!(text.contains("5 GHz or 6 GHz"), "{text}");
        assert!(!text.contains("SQM"), "{text}");
        // Provider details do not matter for a Wi-Fi problem.
        assert_eq!(urls(&a), [format!("{GUIDE_URL}#wifi")]);
    }

    #[test]
    fn a_mild_verdict_on_the_location_is_worded_less_firmly() {
        let mut m = measurement(70.0, 30.0);
        m.gateway = Some(gateway(3.0, 50.0, 5.0));
        m.interface = Some(wifi_interface(-60, 5180));
        let d = analyze(&m);
        assert_eq!((d.grade, d.location), (Some(Grade::B), Location::Local));
        let text = all_text(&advise(&m, &d));
        assert!(
            text.contains("Most likely, the delay builds up in your Wi-Fi"),
            "{text}"
        );
    }

    #[test]
    fn isp_modem_without_sqm_gets_a_second_router() {
        let mut m = measurement(30.0, 420.0);
        m.gateway = Some(gateway(2.0, 2.0, 3.0));
        m.router = router("ZTE Corporation", "ZXHN H3600");
        m.server = ServerInfo {
            client_asn_company: Some("TTNET".into()),
            ..ServerInfo::default()
        };
        let (a, text) = advice_for(&m);
        assert!(
            text.contains("Your router (ZTE ZXHN H3600) cannot fix this."),
            "{text}"
        );
        assert!(
            text.contains("On the new router, turn on SQM and set these speeds:"),
            "{text}"
        );
        assert_eq!(
            urls(&a),
            [
                format!("{GUIDE_URL}#isp-modem"),
                format!("{GUIDE_URL}#turkey")
            ]
        );
    }

    #[test]
    fn known_sqm_router_gets_its_menu_path() {
        let mut m = measurement(30.0, 420.0);
        m.router = router("GL Technologies (Hong Kong) Limited", "GL-MT6000");
        let (a, text) = advice_for(&m);
        assert!(text.contains("FLOW CONTROL > SQM"), "{text}");
        assert!(
            !text.contains("If your router has no such setting"),
            "{text}"
        );
        assert_eq!(urls(&a), [format!("{GUIDE_URL}#glinet")]);
    }

    #[test]
    fn eero_needs_no_speeds() {
        let mut m = measurement(30.0, 420.0);
        m.router = router("eero inc.", "eero Pro 6E");
        let (a, text) = advice_for(&m);
        assert!(text.contains("there is nothing to enter"), "{text}");
        assert!(a.steps.iter().all(|s| s.rates.is_none()), "{text}");
        assert!(!text.contains("set the speeds"), "{text}");
    }

    #[test]
    fn starlink_gets_autorate_and_nothing_to_do_at_b() {
        let mut m = measurement(30.0, 420.0);
        m.router = router("SpaceX", "Starlink Router Gen 3");
        let (a, text) = advice_for(&m);
        assert!(text.contains("Bypass Mode"), "{text}");
        assert!(text.contains("cake-autorate"), "{text}");
        assert!(text.contains("Fixed SQM speeds do not work well"), "{text}");
        assert!(a.steps.iter().all(|s| s.rates.is_none()), "{text}");
        // At B: nothing to change, and nothing to limit "until then".
        let mut m = measurement(30.0, 70.0);
        m.router = router("SpaceX", "Starlink Router Gen 3");
        let (a, text) = advice_for(&m);
        assert_eq!(a.steps.len(), 1, "{text}");
        assert!(text.contains("nothing to change at grade B"), "{text}");
    }

    #[test]
    fn a_b_does_not_lower_speeds_that_are_already_set() {
        let mut m = measurement(30.0, 70.0);
        m.router = router("Ubiquiti Inc.", "UDM-Pro");
        let (_, text) = advice_for(&m);
        assert!(text.contains("keep your current speeds"), "{text}");
        let mut m = measurement(30.0, 300.0);
        m.router = router("Ubiquiti Inc.", "UDM-Pro");
        let (_, text) = advice_for(&m);
        assert!(!text.contains("keep your current speeds"), "{text}");
    }

    #[test]
    fn a_vpn_gets_one_step_and_no_speeds() {
        let mut m = measurement(30.0, 420.0);
        let mut i = wifi_interface(-50, 5180);
        i.vpn = Some("WireGuard Tunnel".into());
        m.interface = Some(i);
        let (a, text) = advice_for(&m);
        assert_eq!(a.steps.len(), 1, "{text}");
        assert!(
            a.steps[0]
                .text
                .starts_with("Turn off the VPN (WireGuard Tunnel)"),
            "{text}"
        );
        assert!(a.steps[0].rates.is_none());
        assert!(a.links.is_empty());
        // The step already says it; the note does not repeat it.
        assert!(!text.contains("A VPN is on"), "{text}");
    }

    #[test]
    fn parallel_runs_do_not_give_speeds() {
        let mut m = measurement(30.0, 420.0);
        m.mode = Mode::Parallel;
        let (a, text) = advice_for(&m);
        assert!(a.steps.iter().all(|s| s.rates.is_none()), "{text}");
        assert!(
            text.contains("run networkquality again without --parallel"),
            "{text}"
        );
    }

    #[test]
    fn a_stalled_run_gives_no_speeds() {
        let mut m = measurement(30.0, 420.0);
        m.phases[1].summary.stalled = true;
        let (a, text) = advice_for(&m);
        assert!(a.steps.iter().all(|s| s.rates.is_none()), "{text}");
        assert!(
            text.contains("The speed dropped during this test"),
            "{text}"
        );
        assert!(text.contains("slowed down sharply"), "{text}");
    }

    #[test]
    fn wifi_without_a_location_checks_the_cable_first() {
        let mut m = measurement(30.0, 420.0);
        m.interface = Some(wifi_interface(-50, 5180));
        let (a, text) = advice_for(&m);
        assert!(
            a.steps[0]
                .text
                .starts_with("First find out whether the Wi-Fi is the cause"),
            "{text}"
        );
        assert!(urls(&a).contains(&format!("{GUIDE_URL}#wifi").as_str()));
    }

    #[test]
    fn both_on_wifi_puts_the_wifi_first() {
        let mut m = measurement(30.0, 420.0);
        m.interface = Some(wifi_interface(-50, 5180));
        m.gateway = Some(gateway(3.0, 3.0, 103.0));
        let d = analyze(&m);
        assert_eq!(d.location, Location::Both);
        let a = advise(&m, &d);
        assert!(a.steps[0].text.starts_with("Improve the Wi-Fi link"));
        assert!(a.steps.iter().any(|s| s.rates.is_some()));
    }

    #[test]
    fn a_local_test_server_gets_local_advice() {
        let mut m = measurement(30.0, 420.0);
        m.peer = "192.168.1.10:4043".parse().unwrap();
        m.server.client_asn_company = Some("TTNET".into());
        let (a, text) = advice_for(&m);
        assert!(a.headline.starts_with("Your local network"), "{text}");
        assert!(text.contains("on the way to the test server"), "{text}");
        assert!(!text.contains("SQM"), "{text}");
        assert!(text.contains("not your internet line"), "{text}");
        assert!(a.links.is_empty(), "{:?}", a.links);
    }

    #[test]
    fn a_computer_on_the_providers_network_is_told_to_add_a_router() {
        let mut m = measurement(30.0, 420.0);
        m.interface = Some(wired("100.64.1.1"));
        let (a, text) = advice_for(&m);
        assert!(
            a.steps[0]
                .text
                .starts_with("Put a router that has Smart Queue Management"),
            "{text}"
        );
        assert!(a.steps[1].rates.is_some());
        assert!(text.contains("no router of your own in between"), "{text}");
    }

    #[test]
    fn mobile_connections_get_no_router_steps() {
        let mut m = measurement(30.0, 420.0);
        let mut i = wired("192.168.8.1");
        i.kind = LinkKind::Cellular;
        m.interface = Some(i);
        let (a, text) = advice_for(&m);
        assert_eq!(a.steps.len(), 1, "{text}");
        assert!(!text.contains("SQM"), "{text}");
        assert!(text.contains("mobile network"), "{text}");
    }

    #[test]
    fn unfinished_probes_are_read_as_a_minimum() {
        let mut m = measurement(30.0, 30.0);
        m.phases[1].summary.window.foreign.clear();
        m.phases[1].unfinished = vec![Unfinished {
            started: Duration::from_secs(14),
            ended: Duration::from_secs(23),
        }];
        let (a, text) = advice_for(&m);
        assert!(a.headline.contains("very laggy"), "{text}");
        assert!(
            text.contains("everything else waits at least 2.2 seconds longer"),
            "{text}"
        );
        assert!(text.contains("never finished"), "{text}");
    }

    #[test]
    fn no_grade_says_why() {
        let mut m = measurement(30.0, 30.0);
        m.idle.foreign.clear();
        let (a, _) = advice_for(&m);
        assert!(
            a.headline
                .contains("could not measure the delay under load")
        );
        assert!(a.steps.is_empty());
    }

    #[test]
    fn good_results_have_no_steps() {
        let m = measurement(24.0, 28.0);
        let (a, text) = advice_for(&m);
        assert!(a.headline.contains("stays responsive"));
        assert!(a.steps.is_empty());
        assert!(a.links.is_empty());
        assert!(a.closing.is_none());
        assert!(text.contains("only about 8 milliseconds"), "{text}");
    }

    #[test]
    fn notes_explain_distortions() {
        let mut m = measurement(24.0, 28.0);
        let mut i = wifi_interface(-78, 5180);
        i.vpn = Some("WireGuard Tunnel".into());
        m.interface = Some(i);
        let (a, _) = advice_for(&m);
        assert!(
            a.notes
                .iter()
                .any(|n| n.contains("A VPN is on (WireGuard Tunnel)"))
        );
        assert!(a.notes.iter().any(|n| n.contains("-78 dBm")));
    }

    #[test]
    fn the_silent_router_note_names_the_right_network() {
        let mut m = measurement(30.0, 420.0);
        m.interface = Some(wired("192.168.1.1"));
        let mut g = gateway(2.0, 2.0, 2.0);
        g.method = None;
        g.samples.clear();
        m.gateway = Some(g);
        let (_, text) = advice_for(&m);
        assert!(
            text.contains("in your home network or beyond your router"),
            "{text}"
        );
    }

    #[test]
    fn an_upload_that_may_read_high_says_what_to_do() {
        let mut m = measurement(30.0, 300.0);
        m.phases[1].upload_from_body = true;
        let (a, _) = advice_for(&m);
        assert!(
            a.notes
                .iter()
                .any(|n| n.contains("may read high") && n.contains("set SQM to 90% of that")),
            "{:?}",
            a.notes
        );
    }

    #[test]
    fn a_direction_without_a_grade_is_named() {
        let mut m = measurement(24.0, 20.0);
        m.phases[1].summary.window.foreign.clear();
        let (a, _) = advice_for(&m);
        // The headline speaks for the download alone.
        assert_eq!(
            a.headline,
            "Your connection stays responsive when downloads keep it busy."
        );
        assert!(
            a.notes
                .iter()
                .any(|n| n.contains("The upload got no grade")
                    && n.contains("for the download alone")),
            "{:?}",
            a.notes
        );
    }

    #[test]
    fn turkish_providers_are_recognized() {
        for name in [
            "TURKNET",
            "TTNET",
            "TÜRK TELEKOM",
            "Turk Telekomunikasyon Anonim Sirketi",
            "Turkcell Superonline",
            "TELLCOM-AS",
            "Vodafone Net Iletisim Hizmetleri",
            "TURKSAT-AS",
            "D-Smart",
        ] {
            assert!(is_turkish_isp(name), "{name}");
        }
        for name in ["COMCAST-7922", "CTTNET", "CLOUDSMART-NET", "Vodafone GmbH"] {
            assert!(!is_turkish_isp(name), "{name}");
        }
    }

    #[test]
    fn every_link_has_a_guide_section() {
        let guide = include_str!("../../docs/fix.md");
        for anchor in ["sqm", "wifi", "turkey", "isp-modem"] {
            assert!(
                guide.contains(&format!("<a id=\"{anchor}\"></a>")),
                "{anchor}"
            );
        }
    }
}
