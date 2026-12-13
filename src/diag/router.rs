//! Identifies the router through UPnP (SSDP discovery and the device
//! description), so the advice can name its menus. Everything stays on the
//! local network; nothing is changed on the router.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::{Instant, timeout};

const SSDP: &str = "239.255.255.250:1900";
const SEARCH_TIME: Duration = Duration::from_millis(1500);

/// What the router says it is. In the JSON, a value that reads like a web,
/// mail or IP address is left out, as it is never shown (see
/// [`RouterInfo::display`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RouterInfo {
    #[serde(serialize_with = "serialize_name")]
    pub manufacturer: Option<String>,
    #[serde(serialize_with = "serialize_name")]
    pub model_name: Option<String>,
    #[serde(serialize_with = "serialize_name")]
    pub model_number: Option<String>,
    /// The name the owner may have given the router, such as a family name.
    /// It only helps to recognize the make: it is never shown, and kept out
    /// of the JSON, as people share both.
    #[serde(skip_serializing)]
    pub friendly_name: Option<String>,
}

impl RouterInfo {
    /// "TP-Link Archer C6", avoiding repeated words. Made of the make and
    /// model only, never of the name the owner gave the router. A name that
    /// reads like a web or mail address is not shown: the advice must not
    /// send anyone to a site the router names.
    pub fn display(&self) -> Option<String> {
        let maker = self
            .manufacturer
            .as_deref()
            .map(short_maker)
            .filter(|m| !m.is_empty());
        let model = self.model_name.as_deref();
        let name = match (maker, model) {
            (Some(m), Some(model)) if model_names_maker(m, model) => model.to_string(),
            (Some(m), Some(model)) => format!("{m} {model}"),
            (Some(m), None) => m.to_string(),
            (None, Some(model)) => model.to_string(),
            (None, None) => return None,
        };
        (!names_a_site(&name)).then_some(name)
    }

    /// Lowercase text to match vendor names against.
    pub fn search_text(&self) -> String {
        [
            &self.manufacturer,
            &self.model_name,
            &self.model_number,
            &self.friendly_name,
        ]
        .iter()
        .filter_map(|s| s.as_deref())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
    }
}

/// "Huawei Technologies Co., Ltd." → "Huawei".
fn short_maker(m: &str) -> &str {
    if m.to_ascii_lowercase().starts_with("asustek") {
        return "ASUS";
    }
    let cut = [
        " Technologies",
        " Technology",
        " Co.",
        " Co,",
        " Corporation",
        " Inc",
        " GmbH",
        ",",
    ]
    .iter()
    .filter_map(|s| m.find(s))
    .min()
    .unwrap_or(m.len());
    m[..cut].trim()
}

/// True if the model name already contains the maker, as in "ASUS RT-AX58U",
/// or starts with a word the maker begins with, as in "FRITZ!Box 7590" from
/// "FRITZ!". That word needs three letters: "H 122-373" from Huawei does not
/// name its maker.
fn model_names_maker(maker: &str, model: &str) -> bool {
    let maker = maker.to_lowercase();
    let model = model.to_lowercase();
    let first = model.split_whitespace().next().unwrap_or_default();
    model.contains(&maker) || (first.chars().count() >= 3 && maker.starts_with(first))
}

/// Asks the local network for UPnP devices and returns the description of
/// the one at `gateway`. `None` if UPnP is off or nothing answers in time.
pub async fn discover(gateway: IpAddr, local: IpAddr) -> Option<RouterInfo> {
    let IpAddr::V4(gw) = gateway else {
        return None;
    };
    let bind = match local {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };
    let socket = UdpSocket::bind((bind, 0)).await.ok()?;
    for st in [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
        "upnp:rootdevice",
    ] {
        let msg = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: {SSDP}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n"
        );
        socket.send_to(msg.as_bytes(), SSDP).await.ok()?;
    }
    let deadline = Instant::now() + SEARCH_TIME;
    let mut locations: Vec<String> = Vec::new();
    let mut buf = [0u8; 2048];
    while let Ok(Ok((n, from))) = timeout(
        deadline.saturating_duration_since(Instant::now()),
        socket.recv_from(&mut buf),
    )
    .await
    {
        if from.ip() != IpAddr::V4(gw) {
            continue;
        }
        if let Some(location) = header_value(&String::from_utf8_lossy(&buf[..n]), "location")
            && !locations.contains(&location)
        {
            // Prefer the gateway device description over other services.
            if location.contains("IGD") || location.contains("igd") || location.contains("rootDesc")
            {
                locations.insert(0, location);
            } else {
                locations.push(location);
            }
        }
    }
    for location in locations {
        if let Some(xml) = fetch(&location, gw).await {
            let info = parse_description(&xml);
            if info.manufacturer.is_some() || info.model_name.is_some() {
                return Some(info);
            }
        }
    }
    None
}

fn header_value(response: &str, name: &str) -> Option<String> {
    response.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case(name)
            .then(|| v.trim().to_string())
    })
}

/// GETs a description over plain HTTP from the gateway only.
async fn fetch(location: &str, gateway: Ipv4Addr) -> Option<String> {
    let rest = location.strip_prefix("http://")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let addr: SocketAddr = match hostport.parse() {
        Ok(a) => a,
        Err(_) => SocketAddr::new(IpAddr::V4(hostport.parse().ok()?), 80),
    };
    if addr.ip() != IpAddr::V4(gateway) {
        return None;
    }
    let mut stream = timeout(Duration::from_millis(1500), TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    let request = format!(
        "GET {path} HTTP/1.0\r\nHost: {hostport}\r\nUser-Agent: {}\r\nConnection: close\r\n\r\n",
        crate::net::USER_AGENT
    );
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let read = timeout(
            deadline.saturating_duration_since(Instant::now()),
            stream.read(&mut chunk),
        )
        .await;
        match read {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
            Ok(Ok(n)) => {
                body.extend_from_slice(&chunk[..n]);
                if body.len() > 256 * 1024 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    let start = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(0);
    Some(text[start..].to_string())
}

/// Reads the first (root device's) fields of a UPnP device description.
pub fn parse_description(xml: &str) -> RouterInfo {
    RouterInfo {
        manufacturer: tag(xml, "manufacturer"),
        model_name: tag(xml, "modelName"),
        model_number: tag(xml, "modelNumber"),
        friendly_name: tag(xml, "friendlyName"),
    }
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    clean_name(&unescape(&xml[start..end]))
}

/// The value, if it reads like the name of a device. Any device on the
/// network can answer, and the name is printed in the advice, so values with
/// control characters (which could rewrite the terminal), markup, links
/// (`https://` has a colon) or more than 64 characters are dropped rather
/// than shown.
fn clean_name(raw: &str) -> Option<String> {
    let value = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let allowed = |c: char| c.is_alphanumeric() || c == ' ' || "@&,.()/!-+_#'".contains(c);
    (!value.is_empty() && value.chars().count() <= 64 && value.chars().all(allowed))
        .then_some(value)
}

/// True if `value` holds what looks like a web, mail or IP address: a dot
/// between a letter or digit and two letters, as in "example.com",
/// "example.com-now" or "help@example.org", or four numbers joined by dots,
/// as in "203.0.113.7". Model names have versions ("v2.0") but neither. The
/// company ending "Co.Ltd" is no address.
fn names_a_site(value: &str) -> bool {
    value
        .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '-'))
        .filter(|word| !word.eq_ignore_ascii_case("co.ltd"))
        .any(|word| {
            let chars: Vec<char> = word.chars().collect();
            let domain = chars.windows(4).any(|w| {
                w[0].is_alphanumeric()
                    && w[1] == '.'
                    && w[2].is_alphabetic()
                    && w[3].is_alphabetic()
            });
            let numbers: Vec<&str> = word.split('.').collect();
            let ip = numbers.windows(4).any(|w| {
                w.iter()
                    .all(|n| (1..=3).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()))
            });
            domain || ip
        })
}

fn serialize_name<S: serde::Serializer>(value: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    value.as_deref().filter(|v| !names_a_site(v)).serialize(s)
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIUPNPD: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major><minor>0</minor></specVersion>
<device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
<friendlyName>Archer C6</friendlyName><manufacturer>TP-Link</manufacturer>
<manufacturerURL>http://www.tp-link.com</manufacturerURL>
<modelDescription>AC1200 Wireless MU-MIMO Gigabit Router</modelDescription>
<modelName>Archer C6</modelName><modelNumber>2.0</modelNumber>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
<friendlyName>WANDevice</friendlyName><manufacturer>MiniUPnP</manufacturer><modelName>WAN Device</modelName>
</device></deviceList></device></root>"#;

    #[test]
    fn reads_the_root_device() {
        let info = parse_description(MINIUPNPD);
        assert_eq!(info.manufacturer.as_deref(), Some("TP-Link"));
        assert_eq!(info.model_name.as_deref(), Some("Archer C6"));
        assert_eq!(info.model_number.as_deref(), Some("2.0"));
        assert_eq!(info.display().as_deref(), Some("TP-Link Archer C6"));
    }

    #[test]
    fn display_names() {
        let zte = RouterInfo {
            manufacturer: Some("ZTE Corporation".into()),
            model_name: Some("ZXHN H3600".into()),
            ..RouterInfo::default()
        };
        assert_eq!(zte.display().as_deref(), Some("ZTE ZXHN H3600"));
        let huawei = RouterInfo {
            manufacturer: Some("Huawei Technologies Co., Ltd.".into()),
            model_name: Some("HG8245Q2".into()),
            ..RouterInfo::default()
        };
        assert_eq!(huawei.display().as_deref(), Some("Huawei HG8245Q2"));
        let asus = RouterInfo {
            manufacturer: Some("ASUSTeK Computer Inc.".into()),
            model_name: Some("ASUS RT-AX58U".into()),
            ..RouterInfo::default()
        };
        assert_eq!(asus.display().as_deref(), Some("ASUS RT-AX58U"));
        assert_eq!(RouterInfo::default().display(), None);
        // A one-letter model word does not stand for the maker.
        let short = RouterInfo {
            manufacturer: Some("Huawei Technologies Co., Ltd.".into()),
            model_name: Some("H 122-373".into()),
            ..RouterInfo::default()
        };
        assert_eq!(short.display().as_deref(), Some("Huawei H 122-373"));
        let nameless = RouterInfo {
            manufacturer: Some(", Inc.".into()),
            ..RouterInfo::default()
        };
        assert_eq!(nameless.display(), None);
    }

    #[test]
    fn names_that_read_like_web_addresses_are_not_shown() {
        let named = |maker: &str, model: &str| {
            RouterInfo {
                manufacturer: Some(maker.into()),
                model_name: Some(model.into()),
                ..RouterInfo::default()
            }
            .display()
        };
        assert_eq!(named("TP-Link", "Call support at example.com/fix"), None);
        assert_eq!(named("TP-Link", "Visit www.example.net."), None);
        assert_eq!(named("help@example.org", "X1"), None);
        // Whatever follows the address.
        for model in [
            "Reset at example.com-now",
            "example.com,now",
            "example.com!now",
            "example.com#fix",
            "example.com&login",
            "example.com(login)",
            "example.com'",
            "example.com_",
            "example.xn--p1ai",
            "Go to 203.0.113.7/fix",
        ] {
            assert_eq!(named("TP-Link", model), None, "{model}");
        }
        // The JSON leaves such values out too, and keeps the others.
        let info = RouterInfo {
            manufacturer: Some("TP-Link".into()),
            model_name: Some("Archer example.com-now".into()),
            model_number: Some("2.0".into()),
            ..RouterInfo::default()
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(!json.contains("example"), "{json}");
        assert!(json.contains("TP-Link") && json.contains("2.0"), "{json}");
        // Versions and company names are no addresses.
        assert_eq!(
            named("TP-Link", "Archer C6 v2.0").as_deref(),
            Some("TP-Link Archer C6 v2.0")
        );
        assert_eq!(
            named("Shenzhen Tenda Technology Co.Ltd", "AC10").as_deref(),
            Some("Shenzhen Tenda AC10")
        );
        assert_eq!(
            named("U.S. Robotics", "USR5463").as_deref(),
            Some("U.S. Robotics USR5463")
        );
        assert_eq!(
            named("Technicolor", "TG789vac v2 1.0.3").as_deref(),
            Some("Technicolor TG789vac v2 1.0.3")
        );
        // The make is still recognized from such a name.
        let tenda = RouterInfo {
            manufacturer: Some("Shenzhen Tenda Technology Co.Ltd".into()),
            ..RouterInfo::default()
        };
        assert!(tenda.search_text().contains("tenda technology co.ltd"));
    }

    #[test]
    fn names_that_could_mislead_are_dropped() {
        let xml = |v: &str| format!("<modelName>{v}</modelName>");
        let model = |v: &str| parse_description(&xml(v)).model_name;
        assert_eq!(
            model("  FRITZ!Box\n 7590 ").as_deref(),
            Some("FRITZ!Box 7590")
        );
        assert_eq!(
            model("Türk Telekom (HGW-1)").as_deref(),
            Some("Türk Telekom (HGW-1)")
        );
        assert_eq!(model("\u{1b}[2JRouter"), None);
        assert_eq!(model("Call support: example.com"), None);
        assert_eq!(model("&lt;b&gt;bold&lt;/b&gt;"), None);
        assert_eq!(model("Router\u{202e}"), None);
        assert_eq!(model(&"x".repeat(65)), None);
        assert_eq!(model(&"x".repeat(64)).map(|m| m.len()), Some(64));
    }

    #[test]
    fn the_owners_name_for_the_router_stays_out_of_the_json() {
        let info = RouterInfo {
            manufacturer: Some("TP-Link".into()),
            friendly_name: Some("Family Router".into()),
            ..RouterInfo::default()
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(!json.contains("Family"), "{json}");
        assert!(json.contains("TP-Link"), "{json}");
    }

    #[test]
    fn unescapes_and_finds_headers() {
        let info = parse_description("<manufacturer>AT&amp;T</manufacturer>");
        assert_eq!(info.manufacturer.as_deref(), Some("AT&T"));
        let resp = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nLocation: http://192.168.1.1:1900/igd.xml\r\n\r\n";
        assert_eq!(
            header_value(resp, "location").as_deref(),
            Some("http://192.168.1.1:1900/igd.xml")
        );
    }
}
