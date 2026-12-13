//! What each router family offers against bufferbloat, and where.
//!
//! Sources are listed in docs/fix.md, which also has longer instructions.
//! Menu names change with firmware updates, so the tool prints a short path
//! and links to the guide, which can be corrected without a new release.

/// Whether a router family has real Smart Queue Management (an AQM with flow
/// queueing such as fq_codel or CAKE, plus a shaper).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sqm {
    Yes,
    /// Some models or firmware versions; or a shaper of unknown quality.
    Partial,
    /// Priorities only, or nothing.
    No,
}

/// What the owner enters in the router's SQM settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speeds {
    /// The speeds of the line, from this test.
    Enter,
    /// The router measures them itself: there is nothing to enter.
    Automatic,
    /// The speed of the line keeps changing (satellite), so fixed speeds do
    /// not work: only a shaper that follows the line, such as cake-autorate.
    Autorate,
}

#[derive(Debug)]
pub struct Vendor {
    pub name: &'static str,
    /// Words to find in the UPnP manufacturer, model or name, as whole words
    /// in any case: "asus" finds "ASUS RT-AX58U" but not "Pegasus".
    pub patterns: &'static [&'static str],
    pub sqm: Sqm,
    pub speeds: Speeds,
    /// Where to find it, or why it is missing.
    pub how: &'static str,
    /// Section of docs/fix.md.
    pub anchor: &'static str,
}

pub const VENDORS: &[Vendor] = &[
    Vendor {
        name: "eero",
        patterns: &["eero"],
        sqm: Sqm::Yes,
        speeds: Speeds::Automatic,
        how: "eero app > Settings > Advanced networking > Network services > SQM.",
        anchor: "eero",
    },
    Vendor {
        name: "GL.iNet",
        patterns: &["gl.inet", "glinet", "gl technologies"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Admin panel > FLOW CONTROL > SQM: choose cake and enter the speeds below.",
        anchor: "glinet",
    },
    Vendor {
        name: "OpenWrt",
        patterns: &["openwrt", "lede"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Install luci-app-sqm, then Network > SQM QoS: pick the WAN interface, \
              cake with piece_of_cake.qos, and enter the speeds below in kbit/s.",
        anchor: "openwrt",
    },
    // Before UniFi: EdgeRouters are Ubiquiti's too, with their own menus.
    Vendor {
        name: "EdgeRouter",
        patterns: &["edgerouter", "edgeos", "edgemax"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "EdgeOS web interface > QoS > Smart Queue: add a policy for the WAN \
              interface with the speeds below.",
        anchor: "unifi",
    },
    Vendor {
        name: "UniFi",
        patterns: &["ubiquiti", "unifi"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "UniFi Network > Settings > Internet > your WAN > Advanced: Manual > \
              Smart Queues (Ubiquiti advises it below 300 Mbit/s).",
        anchor: "unifi",
    },
    Vendor {
        name: "MikroTik",
        patterns: &["mikrotik", "routeros"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Add a queue type of kind cake, then a simple queue for your LAN with \
              max-limit=upload/download using it (FastTrack bypasses simple queues).",
        anchor: "mikrotik",
    },
    Vendor {
        name: "pfSense",
        patterns: &["pfsense", "netgate"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Firewall > Traffic Shaper > Limiters with the FQ_CODEL scheduler, \
              as in Netgate's \"CoDel limiters\" recipe.",
        anchor: "pfsense",
    },
    Vendor {
        name: "OPNsense",
        patterns: &["opnsense"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Firewall > Shaper > Pipes with the FlowQueue-CoDel scheduler, one per direction.",
        anchor: "opnsense",
    },
    Vendor {
        name: "Firewalla",
        patterns: &["firewalla"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Firewalla app > Smart Queue (fq_codel or CAKE), with your speeds.",
        anchor: "firewalla",
    },
    Vendor {
        name: "Starlink",
        patterns: &["starlink", "spacex"],
        sqm: Sqm::No,
        speeds: Speeds::Autorate,
        how: "Turn on Bypass Mode (Starlink app > Settings) and put a router of your \
              own behind it that runs CAKE with cake-autorate, such as an OpenWrt or \
              GL.iNet router.",
        anchor: "starlink",
    },
    Vendor {
        name: "Asuswrt-Merlin",
        patterns: &["merlin", "asuswrt merlin"],
        sqm: Sqm::Yes,
        speeds: Speeds::Enter,
        how: "Adaptive QoS > QoS > Enable QoS, QoS type: Cake, and enter the speeds below.",
        anchor: "asus",
    },
    Vendor {
        name: "ASUS",
        patterns: &["asus", "asustek", "asuswrt"],
        sqm: Sqm::Partial,
        speeds: Speeds::Enter,
        how: "Adaptive QoS > QoS > Enable QoS, type Traditional QoS, and enter the speeds \
              below. Newer \"Adaptive QoE\" firmware only sets priorities; \
              Asuswrt-Merlin adds Cake.",
        anchor: "asus",
    },
    Vendor {
        name: "Netgear",
        patterns: &["netgear", "nighthawk", "orbi"],
        sqm: Sqm::Partial,
        speeds: Speeds::Enter,
        how: "routerlogin.net > BASIC > Home > Dynamic QoS (enter your speeds); older \
              models: ADVANCED > Setup > QoS Setup > Upstream QoS. Netgear says it helps \
              up to about 250 Mbit/s.",
        anchor: "netgear",
    },
    Vendor {
        name: "FRITZ!Box",
        patterns: &["fritz", "fritz!box", "avm"],
        sqm: Sqm::No,
        speeds: Speeds::Enter,
        how: "FRITZ!Box offers prioritization (Internet > Filters > Prioritization), \
              not SQM. Behind another modem, enter your speeds under Internet > \
              Account Information.",
        anchor: "fritzbox",
    },
    Vendor {
        name: "TP-Link",
        patterns: &["tp-link", "tplink", "deco", "archer"],
        sqm: Sqm::No,
        speeds: Speeds::Enter,
        how: "TP-Link's QoS only sets priorities, which does not fix bufferbloat (and \
              some firmware made it worse).",
        anchor: "tp-link",
    },
    Vendor {
        name: "Google Nest Wifi",
        patterns: &["google", "nest wifi"],
        sqm: Sqm::No,
        speeds: Speeds::Enter,
        how: "Google Home's \"Preferred activities\" only sets priorities; there is no SQM.",
        anchor: "google",
    },
    Vendor {
        name: "an internet provider's modem",
        patterns: &[
            "zte",
            "zxhn",
            "econet",
            "huawei",
            "sagemcom",
            "zyxel",
            "technicolor",
            "sercomm",
            "arcadyan",
            "askey",
            "nokia",
            "alcatel",
            "airties",
            "arris",
            "hitron",
            "compal",
            "vodafone",
            "superonline",
            "turknet",
            "ttnet",
            "türk telekom",
            "turk telekom",
        ],
        sqm: Sqm::No,
        speeds: Speeds::Enter,
        how: "Modems from internet providers almost never offer SQM.",
        anchor: "isp-modem",
    },
];

/// The guide for a router, from the words in its UPnP description.
pub fn find(search_text: &str) -> Option<&'static Vendor> {
    VENDORS
        .iter()
        .find(|v| v.patterns.iter().any(|p| has_words(search_text, p)))
}

/// The words of `text` in lower case, one space apart, with punctuation as a
/// space: "GL.iNet GL-MT6000" becomes "gl inet gl mt6000".
fn words(text: &str) -> String {
    text.to_lowercase()
        // The dot that lowering a Turkish "İ" adds is part of the letter.
        .replace('\u{307}', "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// True if the words of `pattern` appear in `text` as whole words, in any
/// case: "ttnet" is in "TTNET" and "TTNET-AS", but not in "CTTNET".
pub fn has_words(text: &str, pattern: &str) -> bool {
    format!(" {} ", words(text)).contains(&format!(" {} ", words(pattern)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_vendors_by_their_words() {
        assert_eq!(find("TP-Link Archer C6").unwrap().anchor, "tp-link");
        assert_eq!(
            find("zte corporation zxhn h3600").unwrap().anchor,
            "isp-modem"
        );
        assert_eq!(
            find("asustek computer inc. rt-ax58u").unwrap().anchor,
            "asus"
        );
        assert_eq!(find("asuswrt-merlin rt-ax86u").unwrap().sqm, Sqm::Yes);
        assert_eq!(find("NETGEAR, Inc. RAX50").unwrap().sqm, Sqm::Partial);
        assert_eq!(find("Ubiquiti Inc. UDM-Pro").unwrap().name, "UniFi");
        assert_eq!(
            find("Ubiquiti Inc. EdgeRouter X").unwrap().name,
            "EdgeRouter"
        );
        assert_eq!(find("GL.iNet GL-MT6000").unwrap().anchor, "glinet");
        assert_eq!(find("AVM FRITZ!Box 7590").unwrap().anchor, "fritzbox");
        assert_eq!(find("TÜRK TELEKOM HGW").unwrap().anchor, "isp-modem");
        assert_eq!(
            find("Econet Wireless Access Point").unwrap().anchor,
            "isp-modem"
        );
        assert!(find("acme widget").is_none());
    }

    #[test]
    fn words_must_match_whole() {
        // Each of these once matched a router family by a part of a word.
        for name in [
            "Pegasus",
            "Orbic Speed",
            "Aztech DSL",
            "Bluedeco",
            "college",
        ] {
            assert!(find(name).is_none(), "{name}");
        }
        assert!(has_words("TTNET-AS", "ttnet"));
        assert!(!has_words("CTTNET", "ttnet"));
        assert!(has_words("TÜRK TELEKOMÜNİKASYON", "türk"));
        assert!(has_words("Vodafone Net İletişim", "vodafone net"));
    }

    #[test]
    fn speeds_follow_what_the_router_can_do() {
        assert_eq!(find("eero Pro 6E").unwrap().speeds, Speeds::Automatic);
        assert_eq!(find("SpaceX Starlink").unwrap().speeds, Speeds::Autorate);
        assert_eq!(find("TP-Link Archer C6").unwrap().speeds, Speeds::Enter);
    }

    #[test]
    fn every_vendor_has_a_guide_section() {
        let guide = include_str!("../../docs/fix.md");
        for v in VENDORS {
            assert!(
                guide.contains(&format!("<a id=\"{}\"></a>", v.anchor)),
                "docs/fix.md lacks the anchor {}",
                v.anchor
            );
        }
        assert!(guide.contains("<a id=\"turkey\"></a>"));
    }
}
