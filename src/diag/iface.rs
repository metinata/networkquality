//! The network interface the test ran over: its type, its gateway, whether
//! it is a VPN, and Wi-Fi details where the system offers them.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use netdev::interface::types::InterfaceType;
use serde::Serialize;

use crate::error::{Error, Result};
use crate::net::Binding;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LinkKind {
    Wifi,
    Ethernet,
    Cellular,
    Tunnel,
    Other,
}

impl LinkKind {
    pub fn label(self) -> &'static str {
        match self {
            LinkKind::Wifi => "Wi-Fi",
            LinkKind::Ethernet => "Ethernet",
            LinkKind::Cellular => "Cellular",
            LinkKind::Tunnel => "Tunnel",
            LinkKind::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WifiInfo {
    /// Received signal strength, dBm.
    pub signal_dbm: Option<i32>,
    /// Signal quality as the system reports it, 0–100.
    pub quality_percent: Option<u32>,
    pub frequency_mhz: Option<u32>,
    /// For example "Wi-Fi 6 (802.11ax)".
    pub standard: Option<String>,
    pub rx_mbps: Option<u32>,
    pub tx_mbps: Option<u32>,
}

impl WifiInfo {
    pub fn band(&self) -> Option<&'static str> {
        band_of(self.frequency_mhz?)
    }

    /// Weak enough to cause trouble on its own.
    pub fn is_weak(&self) -> bool {
        match (self.signal_dbm, self.quality_percent) {
            (Some(dbm), _) => dbm < -70,
            (None, Some(q)) => q < 40,
            _ => false,
        }
    }
}

pub fn band_of(mhz: u32) -> Option<&'static str> {
    match mhz {
        2400..=2500 => Some("2.4 GHz"),
        4900..=5925 => Some("5 GHz"),
        5926..=7125 => Some("6 GHz"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InterfaceInfo {
    /// The system's name (a GUID on Windows).
    pub name: String,
    /// What people see, such as "Wi-Fi" or "wlan0".
    pub display_name: String,
    pub description: Option<String>,
    pub kind: LinkKind,
    /// The default gateway. The JSON has it only where
    /// [`shareable_gateway`] allows.
    #[serde(serialize_with = "serialize_gateway")]
    pub gateway: Option<IpAddr>,
    /// Identifies the network in the history, as a hash. Never printed: a
    /// router's MAC address is close to its Wi-Fi's, which location services
    /// map, so results that people share must not contain it.
    #[serde(skip)]
    pub gateway_mac: Option<String>,
    /// Why this looks like a VPN, if it does.
    pub vpn: Option<String>,
    pub wifi: Option<WifiInfo>,
    pub mtu: Option<u32>,
}

/// The gateway's address as results show it: only a private IPv4 address,
/// which says nothing about who the user is. A public one lies in the user's
/// own public network, and an IPv6 one carries the network's prefix, and
/// often the router's MAC address.
pub fn shareable_gateway(gateway: IpAddr) -> Option<IpAddr> {
    match gateway {
        IpAddr::V4(v4) if v4.is_private() => Some(gateway),
        _ => None,
    }
}

fn serialize_gateway<S: serde::Serializer>(
    gateway: &Option<IpAddr>,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    gateway.and_then(shareable_gateway).serialize(s)
}

/// Finds the interface that owns `local` (the source address of the test).
pub fn lookup(local: IpAddr) -> Option<InterfaceInfo> {
    let interfaces = netdev::get_interfaces();
    let iface = interfaces
        .into_iter()
        .find(|i| i.ip_addrs().contains(&local))?;
    Some(describe(&iface))
}

fn describe(i: &netdev::Interface) -> InterfaceInfo {
    let vpn = vpn_reason(i);
    let kind = if vpn.is_some() {
        LinkKind::Tunnel
    } else {
        kind_of(i)
    };
    let gateway = i.gateway.as_ref().and_then(|g| {
        g.ipv4.first().copied().map(IpAddr::V4).or_else(|| {
            g.ipv6
                .iter()
                .find(|a| !is_link_local(a))
                .copied()
                .map(IpAddr::V6)
        })
    });
    let gateway_mac = i
        .gateway
        .as_ref()
        .map(|g| g.mac_addr.to_string())
        .filter(|m| m != "00:00:00:00:00:00");
    let wifi = if kind == LinkKind::Wifi {
        wifi::info(i)
    } else {
        None
    };
    InterfaceInfo {
        name: i.name.clone(),
        display_name: i.friendly_name.clone().unwrap_or_else(|| i.name.clone()),
        description: i.description.clone(),
        kind,
        gateway,
        gateway_mac,
        vpn,
        wifi,
        // Windows reports 4294967295 for the loopback interface.
        mtu: i.mtu.filter(|m| (1..=65535).contains(m)),
    }
}

fn is_link_local(a: &Ipv6Addr) -> bool {
    (a.segments()[0] & 0xffc0) == 0xfe80
}

fn kind_of(i: &netdev::Interface) -> LinkKind {
    let name = i.name.to_ascii_lowercase();
    match i.if_type {
        InterfaceType::Wireless80211 => LinkKind::Wifi,
        InterfaceType::Wwanpp | InterfaceType::Wwanpp2 | InterfaceType::Wwan => LinkKind::Cellular,
        InterfaceType::Tunnel | InterfaceType::Ppp => LinkKind::Tunnel,
        _ if name.starts_with("wwan")
            || name.starts_with("pdp_ip")
            || name.starts_with("rmnet") =>
        {
            LinkKind::Cellular
        }
        InterfaceType::Ethernet
        | InterfaceType::GigabitEthernet
        | InterfaceType::FastEthernetT
        | InterfaceType::FastEthernetFx
        | InterfaceType::Ethernet3Megabit => LinkKind::Ethernet,
        _ => LinkKind::Other,
    }
}

/// Words in an adapter's name or description that mark a VPN.
const VPN_WORDS: &[&str] = &[
    "wireguard",
    "wintun",
    "openvpn",
    "tap-windows",
    "tap0901",
    "vpn",
    "tailscale",
    "zerotier",
    "nordlynx",
    "mullvad",
    "protonvpn",
    "expressvpn",
    "cloudflare warp",
    "cloudflarewarp",
    "anyconnect",
    "globalprotect",
    "pangp",
    "fortinet",
    "forticlient",
    "juniper",
    "pulse secure",
    "sonicwall",
    "zscaler",
    "netskope",
    "hamachi",
    "softether",
    "check point",
];

/// Name prefixes of tunnel interfaces on Linux and macOS.
const VPN_PREFIXES: &[&str] = &[
    "wg",
    "tun",
    "tap",
    "utun",
    "ipsec",
    "tailscale",
    "zt",
    "nordlynx",
    "proton",
];

fn vpn_reason(i: &netdev::Interface) -> Option<String> {
    let label = i
        .friendly_name
        .clone()
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| i.name.clone());
    let text = format!(
        "{} {} {}",
        i.name,
        i.friendly_name.as_deref().unwrap_or_default(),
        i.description.as_deref().unwrap_or_default()
    )
    .to_ascii_lowercase();
    if let Some(word) = VPN_WORDS.iter().find(|w| text.contains(*w)) {
        let shown = i
            .description
            .clone()
            .filter(|d| d.to_ascii_lowercase().contains(word));
        return Some(shown.unwrap_or(label));
    }
    let name = i.name.to_ascii_lowercase();
    let prefix = VPN_PREFIXES.iter().any(|p| {
        name.strip_prefix(p).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '_')
        })
    });
    if prefix || i.if_type == InterfaceType::Tunnel {
        return Some(label);
    }
    None
}

/// The source addresses of interface `name` for `-I`. Matches the system
/// name, the friendly name ("Wi-Fi") or the description, ignoring case.
pub fn binding_for(name: &str) -> Result<Binding> {
    let interfaces = netdev::get_interfaces();
    let wanted = name.to_ascii_lowercase();
    let found = interfaces.iter().find(|i| {
        i.name.to_ascii_lowercase() == wanted
            || i.friendly_name
                .as_deref()
                .is_some_and(|f| f.to_ascii_lowercase() == wanted)
            || i.description
                .as_deref()
                .is_some_and(|d| d.to_ascii_lowercase() == wanted)
    });
    let Some(i) = found else {
        let names: Vec<String> = interfaces
            .iter()
            .filter(|i| i.is_up() && !i.is_loopback() && !i.ip_addrs().is_empty())
            .map(|i| i.friendly_name.clone().unwrap_or_else(|| i.name.clone()))
            .collect();
        return Err(Error::Interface(format!(
            "No interface named \"{name}\". Interfaces with an address: {}.",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        )));
    };
    let v4: Option<Ipv4Addr> = i.ipv4_addrs().into_iter().next();
    let v6: Option<Ipv6Addr> = i.ipv6_addrs().into_iter().find(|a| !is_link_local(a));
    if v4.is_none() && v6.is_none() {
        return Err(Error::Interface(format!(
            "Interface \"{name}\" has no usable IP address."
        )));
    }
    Ok(Binding {
        name: i.name.clone(),
        v4,
        v6,
    })
}

/// Wi-Fi signal, band and rate from the operating system.
mod wifi {
    use super::WifiInfo;

    #[cfg(windows)]
    pub fn info(i: &netdev::Interface) -> Option<WifiInfo> {
        windows::info(&i.name)
    }

    #[cfg(target_os = "linux")]
    pub fn info(i: &netdev::Interface) -> Option<WifiInfo> {
        linux::info(&i.name)
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn info(_: &netdev::Interface) -> Option<WifiInfo> {
        None
    }

    /// "802.11ax" and friends from the PHY type.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn standard_name(code: &str) -> String {
        let generation = match code {
            "be" => Some("Wi-Fi 7"),
            "ax" => Some("Wi-Fi 6"),
            "ac" => Some("Wi-Fi 5"),
            "n" => Some("Wi-Fi 4"),
            _ => None,
        };
        match generation {
            Some(g) => format!("{g} (802.11{code})"),
            None => format!("802.11{code}"),
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::{WifiInfo, standard_name};
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::NetworkManagement::WiFi::*;
        use windows_sys::core::GUID;

        struct Client(HANDLE);

        impl Drop for Client {
            fn drop(&mut self) {
                // SAFETY: the handle came from WlanOpenHandle.
                unsafe { WlanCloseHandle(self.0, std::ptr::null()) };
            }
        }

        fn guid_string(g: &GUID) -> String {
            format!(
                "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
                g.data1,
                g.data2,
                g.data3,
                g.data4[0],
                g.data4[1],
                g.data4[2],
                g.data4[3],
                g.data4[4],
                g.data4[5],
                g.data4[6],
                g.data4[7]
            )
        }

        fn phy_name(phy: DOT11_PHY_TYPE) -> Option<String> {
            let code = match phy {
                x if x == dot11_phy_type_eht => "be",
                x if x == dot11_phy_type_he => "ax",
                x if x == dot11_phy_type_vht => "ac",
                x if x == dot11_phy_type_ht => "n",
                x if x == dot11_phy_type_erp => "g",
                x if x == dot11_phy_type_ofdm => "a",
                x if x == dot11_phy_type_hrdsss => "b",
                _ => return None,
            };
            Some(standard_name(code))
        }

        pub fn info(adapter: &str) -> Option<WifiInfo> {
            let mut version = 0u32;
            let mut handle: HANDLE = std::ptr::null_mut();
            // SAFETY: out-pointers are valid; version 2 is the Vista+ API.
            if unsafe { WlanOpenHandle(2, std::ptr::null(), &mut version, &mut handle) } != 0 {
                return None;
            }
            let client = Client(handle);
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            // SAFETY: valid handle and out-pointer; freed with WlanFreeMemory.
            if unsafe { WlanEnumInterfaces(client.0, std::ptr::null(), &mut list) } != 0
                || list.is_null()
            {
                return None;
            }
            // SAFETY: WlanEnumInterfaces returned a valid list with
            // dwNumberOfItems entries in its trailing array.
            let guids: Vec<GUID> = unsafe {
                let count = (*list).dwNumberOfItems as usize;
                let first = std::ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
                let guids = (0..count).map(|k| (*first.add(k)).InterfaceGuid).collect();
                WlanFreeMemory(list.cast());
                guids
            };
            let guid = guids
                .into_iter()
                .find(|g| guid_string(g).eq_ignore_ascii_case(adapter.trim()))?;

            let mut size = 0u32;
            let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: valid handle, GUID and out-pointers.
            let status = unsafe {
                WlanQueryInterface(
                    client.0,
                    &guid,
                    wlan_intf_opcode_current_connection,
                    std::ptr::null(),
                    &mut size,
                    &mut data,
                    std::ptr::null_mut(),
                )
            };
            if status != 0 || data.is_null() {
                return None;
            }
            if (size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                // SAFETY: allocated by the successful WlanQueryInterface.
                unsafe { WlanFreeMemory(data) };
                return None;
            }
            // SAFETY: the query succeeded and returned a buffer at least as
            // large as WLAN_CONNECTION_ATTRIBUTES.
            let attrs: WLAN_CONNECTION_ATTRIBUTES =
                unsafe { std::ptr::read_unaligned(data.cast()) };
            // SAFETY: allocated by WlanQueryInterface.
            unsafe { WlanFreeMemory(data) };
            if attrs.isState != wlan_interface_state_connected {
                return None;
            }
            let assoc = attrs.wlanAssociationAttributes;
            let mut info = WifiInfo {
                signal_dbm: None,
                quality_percent: Some(assoc.wlanSignalQuality),
                frequency_mhz: None,
                standard: phy_name(assoc.dot11PhyType),
                rx_mbps: Some(assoc.ulRxRate / 1000).filter(|r| *r > 0),
                tx_mbps: Some(assoc.ulTxRate / 1000).filter(|r| *r > 0),
            };

            // The connected access point's entry has the RSSI and frequency.
            let mut bss: *mut WLAN_BSS_LIST = std::ptr::null_mut();
            // SAFETY: valid handle, GUID, SSID and out-pointer.
            let status = unsafe {
                WlanGetNetworkBssList(
                    client.0,
                    &guid,
                    &assoc.dot11Ssid,
                    assoc.dot11BssType,
                    attrs.wlanSecurityAttributes.bSecurityEnabled,
                    std::ptr::null(),
                    &mut bss,
                )
            };
            if status == 0 && !bss.is_null() {
                // SAFETY: the list holds dwNumberOfItems entries.
                unsafe {
                    let count = (*bss).dwNumberOfItems as usize;
                    let first = std::ptr::addr_of!((*bss).wlanBssEntries).cast::<WLAN_BSS_ENTRY>();
                    for k in 0..count {
                        let entry = &*first.add(k);
                        if entry.dot11Bssid == assoc.dot11Bssid {
                            info.signal_dbm = Some(entry.lRssi).filter(|r| *r < 0);
                            info.frequency_mhz =
                                Some(entry.ulChCenterFrequency / 1000).filter(|f| *f > 0);
                        }
                    }
                    WlanFreeMemory(bss.cast());
                }
            }
            if info.signal_dbm.is_none() {
                // Windows maps -100..-50 dBm linearly onto 0..100 quality.
                info.signal_dbm = info.quality_percent.map(|q| (q.min(100) as i32) / 2 - 100);
            }
            Some(info)
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::WifiInfo;

        pub fn info(name: &str) -> Option<WifiInfo> {
            let mut info = WifiInfo::default();
            if let Ok(text) = std::fs::read_to_string("/proc/net/wireless")
                && let Some((quality, dbm)) = parse_proc_wireless(&text, name)
            {
                info.quality_percent = Some(quality);
                info.signal_dbm = dbm;
            }
            if let Ok(out) = std::process::Command::new("iw")
                .args(["dev", name, "link"])
                .output()
                && out.status.success()
            {
                parse_iw_link(&String::from_utf8_lossy(&out.stdout), &mut info);
            }
            (info != WifiInfo::default()).then_some(info)
        }

        /// `wlan0: 0000   54.  -56.  -256  ...` → quality 54/70 as percent,
        /// level in dBm.
        pub fn parse_proc_wireless(text: &str, name: &str) -> Option<(u32, Option<i32>)> {
            let line = text
                .lines()
                .find(|l| l.trim_start().starts_with(&format!("{name}:")))?;
            let mut fields = line.split_once(':')?.1.split_whitespace();
            let _status = fields.next()?;
            let quality: f64 = fields.next()?.trim_end_matches('.').parse().ok()?;
            let level: Option<f64> = fields
                .next()
                .and_then(|l| l.trim_end_matches('.').parse().ok());
            let percent = ((quality / 70.0) * 100.0).round().clamp(0.0, 100.0) as u32;
            let dbm = level.filter(|l| *l < 0.0).map(|l| l as i32);
            Some((percent, dbm))
        }

        /// Reads `freq:`, `signal:`, `rx bitrate:` and `tx bitrate:` lines.
        pub fn parse_iw_link(text: &str, info: &mut WifiInfo) {
            for line in text.lines().map(str::trim) {
                let number = |s: &str| {
                    s.split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<f64>().ok())
                };
                if let Some(v) = line.strip_prefix("freq:") {
                    info.frequency_mhz = number(v).map(|f| f as u32);
                } else if let Some(v) = line.strip_prefix("signal:") {
                    info.signal_dbm = number(v).map(|s| s as i32);
                } else if let Some(v) = line.strip_prefix("rx bitrate:") {
                    info.rx_mbps = number(v).map(|r| r as u32);
                    if info.standard.is_none() {
                        info.standard = standard_from_bitrate(v);
                    }
                } else if let Some(v) = line.strip_prefix("tx bitrate:") {
                    info.tx_mbps = number(v).map(|r| r as u32);
                    if info.standard.is_none() {
                        info.standard = standard_from_bitrate(v);
                    }
                }
            }
        }

        fn standard_from_bitrate(v: &str) -> Option<String> {
            let code = if v.contains("EHT-") {
                "be"
            } else if v.contains("HE-") {
                "ax"
            } else if v.contains("VHT-") {
                "ac"
            } else if v.contains("MCS") {
                "n"
            } else {
                return None;
            };
            Some(super::standard_name(code))
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn parses_proc_net_wireless() {
                let text = "Inter-| sta-|   Quality        |   Discarded packets\n \
                            face | tus | link level noise |  nwid  crypt\n \
                            wlan0: 0000   54.  -56.  -256        0      0\n";
                assert_eq!(parse_proc_wireless(text, "wlan0"), Some((77, Some(-56))));
                assert_eq!(parse_proc_wireless(text, "wlan1"), None);
            }

            #[test]
            fn parses_iw_link() {
                let text = "Connected to aa:bb:cc:dd:ee:ff (on wlan0)\n\
                    \tSSID: home\n\tfreq: 5180\n\tsignal: -61 dBm\n\
                    \trx bitrate: 866.7 MBit/s VHT-MCS 9 80MHz short GI VHT-NSS 2\n\
                    \ttx bitrate: 650.0 MBit/s VHT-MCS 7 80MHz VHT-NSS 2\n";
                let mut info = WifiInfo::default();
                parse_iw_link(text, &mut info);
                assert_eq!(info.frequency_mhz, Some(5180));
                assert_eq!(info.signal_dbm, Some(-61));
                assert_eq!(info.rx_mbps, Some(866));
                assert_eq!(info.tx_mbps, Some(650));
                assert_eq!(info.standard.as_deref(), Some("Wi-Fi 5 (802.11ac)"));
                assert_eq!(info.band(), Some("5 GHz"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(
        name: &str,
        friendly: Option<&str>,
        description: Option<&str>,
        t: InterfaceType,
    ) -> netdev::Interface {
        let mut i = netdev::Interface::dummy();
        i.name = name.to_string();
        i.friendly_name = friendly.map(str::to_string);
        i.description = description.map(str::to_string);
        i.if_type = t;
        i
    }

    #[test]
    fn recognizes_vpn_adapters() {
        let wg = iface(
            "{GUID}",
            Some("Home VPN"),
            Some("WireGuard Tunnel"),
            InterfaceType::ProprietaryVirtual,
        );
        assert_eq!(vpn_reason(&wg).as_deref(), Some("WireGuard Tunnel"));
        let tap = iface(
            "{GUID}",
            Some("Ethernet 3"),
            Some("TAP-Windows Adapter V9"),
            InterfaceType::Ethernet,
        );
        assert!(vpn_reason(&tap).is_some());
        assert!(vpn_reason(&iface("wg0", None, None, InterfaceType::Unknown)).is_some());
        assert!(vpn_reason(&iface("utun3", None, None, InterfaceType::Unknown)).is_some());
        assert!(vpn_reason(&iface("tailscale0", None, None, InterfaceType::Unknown)).is_some());
        assert!(vpn_reason(&iface("tun0", None, None, InterfaceType::Unknown)).is_some());
    }

    #[test]
    fn ordinary_adapters_are_not_vpns() {
        let wifi = iface(
            "{GUID}",
            Some("Wi-Fi"),
            Some("Intel(R) Wi-Fi 6E AX211 160MHz"),
            InterfaceType::Wireless80211,
        );
        assert_eq!(vpn_reason(&wifi), None);
        assert_eq!(kind_of(&wifi), LinkKind::Wifi);
        let eth = iface("enp3s0", None, None, InterfaceType::Ethernet);
        assert_eq!(vpn_reason(&eth), None);
        assert_eq!(kind_of(&eth), LinkKind::Ethernet);
        // "tap" and "wg" only count as a whole prefix, not inside a word.
        assert_eq!(
            vpn_reason(&iface("wgamer", None, None, InterfaceType::Ethernet)),
            None
        );
        assert_eq!(
            kind_of(&iface("wwan0", None, None, InterfaceType::Unknown)),
            LinkKind::Cellular
        );
    }

    #[test]
    fn bands_and_weak_signals() {
        assert_eq!(band_of(2437), Some("2.4 GHz"));
        assert_eq!(band_of(5180), Some("5 GHz"));
        assert_eq!(band_of(5955), Some("6 GHz"));
        assert_eq!(band_of(60_000), None);
        let weak = WifiInfo {
            signal_dbm: Some(-75),
            ..WifiInfo::default()
        };
        assert!(weak.is_weak());
        let ok = WifiInfo {
            signal_dbm: Some(-55),
            quality_percent: Some(10),
            ..WifiInfo::default()
        };
        assert!(!ok.is_weak());
        let by_quality = WifiInfo {
            quality_percent: Some(30),
            ..WifiInfo::default()
        };
        assert!(by_quality.is_weak());
    }

    #[test]
    fn the_router_mac_stays_out_of_the_results() {
        let mut info = crate::diag::tests::wifi_interface(-50, 5180);
        info.gateway_mac = Some("02:00:5e:10:00:01".into());
        let json = serde_json::to_string(&info).unwrap();
        assert!(!json.contains("02:00:5e"), "{json}");
        assert!(!json.contains("gateway_mac"), "{json}");
    }
}
