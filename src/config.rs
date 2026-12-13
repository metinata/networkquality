//! The test configuration: which URLs to download from, upload to and probe.
//!
//! The format is the one of draft-ietf-ippm-responsiveness §8.1, served at
//! `https://<host>/.well-known/nq`:
//!
//! ```json
//! { "version": 1,
//!   "test_endpoint": "edge-1.example.net",
//!   "urls": { "small_download_url": "https://example.net/small",
//!             "large_download_url": "https://example.net/large",
//!             "upload_url": "https://example.net/slurp" } }
//! ```
//!
//! The rules of the draft are enforced here: `version` must be 1, the three
//! URLs must be on the same host, a mandatory key may not appear twice, and
//! unknown keys are ignored (Apple's legacy config adds `*_https_*` keys).

use std::path::{Path, PathBuf};

use http::Uri;
use serde::Deserialize;

use crate::error::{Error, Result, printable};

/// Characters of a configuration value quoted in a message: enough to
/// recognize it, short enough that a hostile server cannot flood the screen.
const QUOTE: usize = 100;

/// Apple's public configuration, the default (see the README for why).
pub const DEFAULT_CONFIG_URL: &str = "https://mensura.cdn-apple.com/.well-known/nq";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestConfig {
    pub small: Uri,
    pub large: Uri,
    pub upload: Uri,
    /// Host of the three URLs, without IPv6 brackets. Used for TLS SNI and
    /// the HTTP `:authority`.
    pub host: String,
    pub port: u16,
    /// Optional host or IP to connect to instead of `host` (§8.1): like an
    /// /etc/hosts entry, the URLs and SNI keep using `host`.
    pub test_endpoint: Option<String>,
}

impl TestConfig {
    /// The host whose addresses the test connects to.
    pub fn connect_host(&self) -> &str {
        self.test_endpoint.as_deref().unwrap_or(&self.host)
    }
}

#[derive(Deserialize)]
struct RawConfig {
    version: serde_json::Value,
    urls: RawUrls,
    #[serde(default)]
    test_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct RawUrls {
    small_download_url: String,
    large_download_url: String,
    upload_url: String,
}

/// Parses and validates a configuration document.
pub fn parse(json: &[u8]) -> Result<TestConfig> {
    // serde rejects a field that appears twice, which is exactly the rule
    // "mandatory keys appear exactly once"; unknown fields are ignored.
    let raw: RawConfig = serde_json::from_slice(json).map_err(|e| {
        Error::Config(format!(
            "The test configuration is not valid: {}.",
            printable(&e.to_string(), 2 * QUOTE)
        ))
    })?;

    if raw.version.as_u64() != Some(1) {
        return Err(Error::Config(format!(
            "The test configuration has version {}; only version 1 is supported.",
            printable(&raw.version.to_string(), 20)
        )));
    }

    let small = parse_url("small_download_url", &raw.urls.small_download_url)?;
    let large = parse_url("large_download_url", &raw.urls.large_download_url)?;
    let upload = parse_url("upload_url", &raw.urls.upload_url)?;

    let (host, port) = host_port(&large);
    for (name, uri) in [("small_download_url", &small), ("upload_url", &upload)] {
        let (h, p) = host_port(uri);
        if !h.eq_ignore_ascii_case(&host) || p != port {
            return Err(Error::Config(format!(
                "The test configuration is not valid: {name} is on {}:{p}, but \
                 large_download_url is on {}:{port}. All three URLs must use the same host.",
                printable(&h, QUOTE),
                printable(&host, QUOTE)
            )));
        }
    }

    let test_endpoint = match raw.test_endpoint.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(te) => Some(parse_endpoint(te)?),
    };

    Ok(TestConfig {
        small,
        large,
        upload,
        host,
        port,
        test_endpoint,
    })
}

fn parse_url(name: &str, value: &str) -> Result<Uri> {
    let quoted = printable(value, QUOTE);
    let uri: Uri = value.parse().map_err(|_| {
        Error::Config(format!(
            "The test configuration is not valid: {name} \"{quoted}\" is not a URL."
        ))
    })?;
    match uri.scheme_str() {
        Some("https") => {}
        Some(other) => {
            return Err(Error::Config(format!(
                "The test configuration is not valid: {name} uses \"{}\"; only https URLs are supported.",
                printable(other, 20)
            )));
        }
        None => {
            return Err(Error::Config(format!(
                "The test configuration is not valid: {name} \"{quoted}\" is not an absolute URL."
            )));
        }
    }
    if uri.host().is_none_or(str::is_empty) {
        return Err(Error::Config(format!(
            "The test configuration is not valid: {name} \"{quoted}\" has no host."
        )));
    }
    // `port_u16` is None both without a port and with one it cannot read
    // (`:99999`), which `host_port` would then take for 443.
    let authority = uri.authority().map_or("", |a| a.as_str());
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let after_host = host_and_port
        .rsplit_once(']')
        .map_or(host_and_port, |(_, rest)| rest);
    if after_host.contains(':') && uri.port_u16().is_none_or(|port| port == 0) {
        return Err(Error::Config(format!(
            "The test configuration is not valid: {name} \"{quoted}\" has no valid port."
        )));
    }
    Ok(uri)
}

/// Host (without IPv6 brackets) and port (443 by default) of an https URI.
pub fn host_port(uri: &Uri) -> (String, u16) {
    let host = uri.host().unwrap_or_default();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    (host.to_ascii_lowercase(), uri.port_u16().unwrap_or(443))
}

fn parse_endpoint(value: &str) -> Result<String> {
    let v = value
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(value);
    let looks_valid = !v.is_empty()
        && (v.parse::<std::net::IpAddr>().is_ok()
            || v.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_'));
    if !looks_valid {
        return Err(Error::Config(format!(
            "The test configuration is not valid: test_endpoint \"{}\" is not a host name or IP address.",
            printable(value, QUOTE)
        )));
    }
    Ok(v.to_ascii_lowercase())
}

/// Where the configuration comes from, as given to `-C`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    Url(Uri),
    File(PathBuf),
}

impl ConfigSource {
    /// Accepts an https URL, a `file://` URL, or (as a convenience Apple's
    /// tool does not offer) a plain path to an existing file, or a host name.
    ///
    /// A value with a path separator, or ending in `.json`, is a file: if it
    /// does not exist, that is an error, so that a mistyped file name never
    /// becomes the name of a server on the internet.
    pub fn parse(value: &str) -> Result<ConfigSource> {
        if let Some(rest) = strip_scheme(value, "file://") {
            return Ok(ConfigSource::File(file_url_path(rest)));
        }
        if strip_scheme(value, "https://").is_some() {
            return match parse_url("the -C URL", value) {
                Ok(uri) => Ok(ConfigSource::Url(uri)),
                Err(_) => Err(Error::Usage(format!(
                    "-C {value}: this is not a valid URL."
                ))),
            };
        }
        if strip_scheme(value, "http://").is_some() {
            return Err(Error::Usage(format!(
                "-C {value}: only https URLs are supported."
            )));
        }
        let path = Path::new(value);
        if path.is_file() {
            return Ok(ConfigSource::File(path.to_path_buf()));
        }
        if value.contains(['/', '\\']) || value.to_ascii_lowercase().ends_with(".json") {
            return Err(Error::Usage(format!(
                "-C {value}: file not found. For a test server, give its https URL or host name."
            )));
        }
        // A bare host name: use its well-known location, like the draft says.
        match parse_url("the -C host", &format!("https://{value}/.well-known/nq")) {
            Ok(uri) if !value.is_empty() => Ok(ConfigSource::Url(uri)),
            _ => Err(Error::Usage(format!(
                "-C {value}: expected an https URL, a file:// URL or a host name."
            ))),
        }
    }
}

/// `value` without `prefix`, which is compared ignoring case, as URL schemes are.
fn strip_scheme<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))
        .map(|_| &value[prefix.len()..])
}

/// The path of a `file://` URL, given what follows `file://`:
/// `file:///C:/x.json` is `C:/x.json`, `file:///etc/x.json` is `/etc/x.json`,
/// and `file://server/share/x.json` is the network path
/// `\\server\share\x.json`. Escapes such as `%20` are decoded.
fn file_url_path(rest: &str) -> PathBuf {
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = percent_decode(path);
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        let unc = format!("//{host}{path}");
        return if cfg!(windows) {
            unc.replace('/', "\\").into()
        } else {
            unc.into()
        };
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b':' && bytes[1].is_ascii_alphabetic() {
        path[1..].into()
    } else {
        path.into()
    }
}

/// Decodes the `%XX` escapes of a URL, as in `My%20Docs`.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = text
            .get(i + 1..i + 3)
            .filter(|hex| bytes[i] == b'%' && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLE: &str = r#"{ "version": 1,
      "test_endpoint": "defra1-edge-fx-012.aaplimg.com",
      "urls": {
          "small_download_url": "https://mensura.cdn-apple.com/api/v1/gm/small",
          "large_download_url": "https://mensura.cdn-apple.com/api/v1/gm/large",
          "upload_url": "https://mensura.cdn-apple.com/api/v1/gm/slurp"
       }
    }"#;

    fn err(json: &str) -> String {
        parse(json.as_bytes()).unwrap_err().to_string()
    }

    #[test]
    fn parses_apples_current_config() {
        let c = parse(APPLE.as_bytes()).unwrap();
        assert_eq!(c.host, "mensura.cdn-apple.com");
        assert_eq!(c.port, 443);
        assert_eq!(c.small.path(), "/api/v1/gm/small");
        assert_eq!(
            c.test_endpoint.as_deref(),
            Some("defra1-edge-fx-012.aaplimg.com")
        );
        assert_eq!(c.connect_host(), "defra1-edge-fx-012.aaplimg.com");
    }

    #[test]
    fn ignores_unknown_keys_like_apples_legacy_ones() {
        let json = r#"{"version":1,"extra":{"a":1},"urls":{
            "small_https_download_url":"https://x.test/small",
            "small_download_url":"https://x.test/small",
            "large_download_url":"https://x.test/large",
            "upload_url":"https://x.test/slurp",
            "unknown":"y"}}"#;
        let c = parse(json.as_bytes()).unwrap();
        assert_eq!(c.host, "x.test");
        assert_eq!(c.test_endpoint, None);
        assert_eq!(c.connect_host(), "x.test");
    }

    #[test]
    fn rejects_other_versions() {
        let json = APPLE.replace("\"version\": 1", "\"version\": 2");
        assert!(err(&json).contains("only version 1"));
        let json = APPLE.replace("\"version\": 1", "\"version\": \"1\"");
        assert!(err(&json).contains("only version 1"));
    }

    #[test]
    fn rejects_duplicate_mandatory_keys() {
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://x.test/small",
            "small_download_url":"https://evil.test/small",
            "large_download_url":"https://x.test/large",
            "upload_url":"https://x.test/slurp"}}"#;
        assert!(err(json).contains("duplicate field"));
        let json = r#"{"version":1,"version":1,"urls":{
            "small_download_url":"https://x.test/small",
            "large_download_url":"https://x.test/large",
            "upload_url":"https://x.test/slurp"}}"#;
        assert!(err(json).contains("duplicate field"));
    }

    #[test]
    fn rejects_missing_keys() {
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://x.test/small",
            "upload_url":"https://x.test/slurp"}}"#;
        assert!(err(json).contains("large_download_url"));
    }

    #[test]
    fn requires_the_same_host_and_port() {
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://a.test/small",
            "large_download_url":"https://b.test/large",
            "upload_url":"https://b.test/slurp"}}"#;
        assert!(err(json).contains("same host"));
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://b.test:8443/small",
            "large_download_url":"https://b.test/large",
            "upload_url":"https://b.test/slurp"}}"#;
        assert!(err(json).contains("same host"));
        // Host names compare case-insensitively.
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://B.test/small",
            "large_download_url":"https://b.TEST/large",
            "upload_url":"https://b.test:443/slurp"}}"#;
        assert!(parse(json.as_bytes()).is_ok());
    }

    #[test]
    fn requires_https() {
        let json = r#"{"version":1,"urls":{
            "small_download_url":"http://x.test/small",
            "large_download_url":"http://x.test/large",
            "upload_url":"http://x.test/slurp"}}"#;
        assert!(err(json).contains("only https"));
        let json = r#"{"version":1,"urls":{
            "small_download_url":"/small",
            "large_download_url":"https://x.test/large",
            "upload_url":"https://x.test/slurp"}}"#;
        assert!(err(json).contains("not an absolute URL"));
    }

    #[test]
    fn handles_ipv6_literals_and_ports() {
        let json = r#"{"version":1,"test_endpoint":"[::1]","urls":{
            "small_download_url":"https://[::1]:4043/small",
            "large_download_url":"https://[::1]:4043/large",
            "upload_url":"https://[::1]:4043/slurp"}}"#;
        let c = parse(json.as_bytes()).unwrap();
        assert_eq!(c.host, "::1");
        assert_eq!(c.port, 4043);
        assert_eq!(c.test_endpoint.as_deref(), Some("::1"));
    }

    #[test]
    fn rejects_a_malformed_test_endpoint() {
        let json = APPLE.replace("defra1-edge-fx-012.aaplimg.com", "https://x/y");
        assert!(err(&json).contains("test_endpoint"));
        // An empty test_endpoint means "none".
        let json = APPLE.replace("defra1-edge-fx-012.aaplimg.com", "");
        assert_eq!(parse(json.as_bytes()).unwrap().test_endpoint, None);
    }

    #[test]
    fn rejects_non_json() {
        assert!(err("<html>").contains("not valid"));
        assert!(err("").contains("not valid"));
    }

    #[test]
    fn config_sources() {
        assert!(matches!(
            ConfigSource::parse("https://example.net/.well-known/nq").unwrap(),
            ConfigSource::Url(_)
        ));
        match ConfigSource::parse("example.net").unwrap() {
            ConfigSource::Url(u) => assert_eq!(u.to_string(), "https://example.net/.well-known/nq"),
            other => panic!("{other:?}"),
        }
        match ConfigSource::parse("file:///C:/nq/config.json").unwrap() {
            ConfigSource::File(p) => assert_eq!(p.to_str().unwrap(), "C:/nq/config.json"),
            other => panic!("{other:?}"),
        }
        match ConfigSource::parse("file:///etc/nq.json").unwrap() {
            ConfigSource::File(p) => assert_eq!(p.to_str().unwrap(), "/etc/nq.json"),
            other => panic!("{other:?}"),
        }
        assert!(ConfigSource::parse("http://example.net/config").is_err());
        assert!(ConfigSource::parse("HTTP://example.net/config").is_err());
        assert!(ConfigSource::parse("not/a/file/or/url").is_err());
    }

    #[test]
    fn config_urls_in_any_case_and_file_urls_with_escapes() {
        let url = |value: &str| match ConfigSource::parse(value) {
            Ok(ConfigSource::Url(u)) => host_port(&u),
            other => panic!("{value}: {other:?}"),
        };
        assert_eq!(url("HTTPS://Example.NET/nq"), ("example.net".into(), 443));
        assert_eq!(
            url("Https://example.net:8443/nq"),
            ("example.net".into(), 8443)
        );
        assert_eq!(url("https://[::1]:4043/nq"), ("::1".into(), 4043));
        assert_eq!(url("example.net:4043"), ("example.net".into(), 4043));

        let file = |value: &str| match ConfigSource::parse(value) {
            Ok(ConfigSource::File(p)) => p.to_str().unwrap().to_string(),
            other => panic!("{value}: {other:?}"),
        };
        assert_eq!(file("file:///C:/My%20Docs/nq.json"), "C:/My Docs/nq.json");
        assert_eq!(file("FILE:///etc/nq.json"), "/etc/nq.json");
        assert_eq!(file("file://localhost/etc/nq.json"), "/etc/nq.json");
        assert_eq!(file("file:///tmp/100%25.json"), "/tmp/100%.json");
        assert_eq!(file("file:///tmp/a%zz.json"), "/tmp/a%zz.json");
        let unc = file("file://server/share/x.json");
        if cfg!(windows) {
            assert_eq!(unc, r"\\server\share\x.json");
        } else {
            assert_eq!(unc, "//server/share/x.json");
        }
    }

    #[test]
    fn ports_out_of_range_are_rejected() {
        for port in ["99999", "0", ""] {
            let json = APPLE.replace(
                "https://mensura.cdn-apple.com/api/v1/gm/large",
                &format!("https://mensura.cdn-apple.com:{port}/api/v1/gm/large"),
            );
            assert!(
                err(&json).contains("no valid port"),
                "{port}: {}",
                err(&json)
            );
        }
    }

    #[test]
    fn config_source_mistakes_are_usage_errors() {
        let usage = |value: &str| match ConfigSource::parse(value) {
            Err(Error::Usage(msg)) => msg,
            other => panic!("{value}: {other:?}"),
        };
        // A missing file is not taken for a host name.
        assert!(usage("missing.json").contains("file not found"));
        assert!(usage("MISSING.JSON").contains("file not found"));
        assert!(usage("configs/nq.json").contains("file not found"));
        assert!(usage(r"C:\nq\config").contains("file not found"));
        assert!(usage("https://exa mple/x").contains("not a valid URL"));
        assert!(usage("https://").contains("not a valid URL"));
        // A port that does not fit in 16 bits is not taken for 443.
        assert!(usage("https://x.test:99999/nq").contains("not a valid URL"));
        assert!(usage("https://x.test:0/nq").contains("not a valid URL"));
        assert!(usage("x.test:99999").contains("expected an https URL"));
        assert!(usage("").contains("expected an https URL"));
        // A file that exists is read.
        let file = std::env::temp_dir().join(format!("nq-config-{}.json", std::process::id()));
        std::fs::write(&file, APPLE).unwrap();
        let source = ConfigSource::parse(file.to_str().unwrap());
        let _ = std::fs::remove_file(&file);
        assert!(matches!(source, Ok(ConfigSource::File(_))), "{source:?}");
    }

    #[test]
    fn hostile_values_are_quoted_safely() {
        let json = APPLE.replace(
            "defra1-edge-fx-012.aaplimg.com",
            &format!("evil\\u001b[2J\\nFix: {}", "x".repeat(500)),
        );
        let e = err(&json);
        assert!(!e.chars().any(char::is_control), "{e:?}");
        assert!(e.len() < 300, "{} characters", e.len());
        let json = r#"{"version":1,"urls":{
            "small_download_url":"https://x.test/small",
            "large_download_url":"https://x.test/large\u0007",
            "upload_url":"https://x.test/slurp"}}"#;
        let e = err(json);
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }
}
