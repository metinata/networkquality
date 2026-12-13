//! `-c`: JSON output with the field names of Apple's networkQuality(8), so
//! scripts written for it keep working, plus a `networkquality` object with
//! the diagnosis and the advice.

use std::io;

use serde_json::ser::Formatter;
use serde_json::{Map, Value, json};

use crate::advice::Advice;
use crate::diag::Diagnosis;
use crate::history::Comparison;
use crate::measure::{Direction, Measurement, ProbeSet};

/// Latency arrays hold whole milliseconds, as Apple's do.
fn ms_array(values: impl Iterator<Item = f64>) -> Value {
    Value::Array(values.map(|v| json!(v.round() as u64)).collect())
}

fn round3(v: f64) -> Value {
    json!((v * 1000.0).round() / 1000.0)
}

fn insert_probes(map: &mut Map<String, Value>, infix: &str, probes: &ProbeSet) {
    map.insert(
        format!("lud_foreign_{infix}h2_req_resp"),
        ms_array(probes.foreign.iter().map(|f| f.http_ms)),
    );
    map.insert(
        format!("lud_foreign_{infix}tcp_handshake_443"),
        ms_array(probes.foreign.iter().map(|f| f.tcp_ms)),
    );
    map.insert(
        format!("lud_foreign_{infix}tls_handshake"),
        ms_array(probes.foreign.iter().map(|f| f.tls_ms)),
    );
    map.insert(
        format!("lud_self_{infix}h2_req_resp"),
        ms_array(probes.self_ms.iter().copied()),
    );
}

pub fn document(m: &Measurement, d: &Diagnosis, a: &Advice, history: Option<&Comparison>) -> Value {
    let mut map = Map::new();
    if let Some(idle) = m.idle_latency_ms() {
        map.insert("base_rtt".into(), round3(idle));
    }
    map.insert(
        "start_date".into(),
        json!(m.start_date.format("%Y-%m-%d %H:%M:%S%.3f").to_string()),
    );
    map.insert(
        "end_date".into(),
        json!(m.end_date.format("%Y-%m-%d %H:%M:%S%.3f").to_string()),
    );
    map.insert(
        "il_h2_req_resp".into(),
        ms_array(m.idle.foreign.iter().map(|f| f.http_ms)),
    );
    map.insert(
        "il_tcp_handshake_443".into(),
        ms_array(m.idle.foreign.iter().map(|f| f.tcp_ms)),
    );
    map.insert(
        "il_tls_handshake".into(),
        ms_array(m.idle.foreign.iter().map(|f| f.tls_ms)),
    );
    if let Some(i) = &m.interface {
        map.insert("interface_name".into(), json!(i.display_name));
    }
    map.insert("os_version".into(), json!(crate::sysinfo::os_version()));
    map.insert("test_endpoint".into(), json!(m.config.connect_host()));

    for (dir, prefix) in [(Direction::Download, "dl"), (Direction::Upload, "ul")] {
        if let Some(v) = m.direction(dir) {
            map.insert(
                format!("{prefix}_throughput"),
                json!(v.goodput_bps().round() as u64),
            );
            map.insert(format!("{prefix}_flows"), json!(v.flows()));
            map.insert(format!("{prefix}_bytes_transferred"), json!(v.bytes()));
        }
    }
    for phase in &m.phases {
        let rpm = phase
            .summary
            .rpm
            .map(|r| json!(crate::report::format::rpm(r.rpm)));
        if phase.directions.len() > 1 {
            insert_probes(&mut map, "", &phase.all_probes);
            if let Some(r) = rpm {
                map.insert("responsiveness".into(), r);
            }
        } else {
            let prefix = match phase.directions[0] {
                Direction::Download => "dl",
                Direction::Upload => "ul",
            };
            insert_probes(&mut map, &format!("{prefix}_"), &phase.all_probes);
            if let Some(r) = rpm {
                map.insert(format!("{prefix}_responsiveness"), r);
            }
        }
    }

    let confidence: Map<String, Value> = m
        .phases
        .iter()
        .flat_map(|p| {
            let rpm_key = if p.directions.len() > 1 {
                "responsiveness".to_string()
            } else {
                format!("{}_responsiveness", prefix(p.directions[0]))
            };
            let mut v: Vec<(String, Value)> =
                vec![(rpm_key, json!(p.summary.rpm_confidence.label()))];
            for (k, dir) in p.directions.iter().enumerate() {
                v.push((
                    format!("{}_throughput", prefix(*dir)),
                    json!(p.summary.goodput_confidence[k].label()),
                ));
            }
            v
        })
        .collect();

    map.insert(
        "networkquality".into(),
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "method": "draft-ietf-ippm-responsiveness-09",
            "mode": m.mode,
            "config_url": m.server.config_source,
            "server_address": m.peer.ip().to_string(),
            "server": crate::report::server_label(m),
            "tls_version": m.tls_version,
            "client_asn": m.server.client_asn,
            "client_asn_company": m.server.client_asn_company,
            "confidence": confidence,
            "rpm_breakdown": m.phases.iter().map(|p| json!({
                "directions": p.directions,
                "rpm": p.summary.rpm,
            })).collect::<Vec<_>>(),
            "interface": m.interface,
            "router": m.router,
            "gateway": m.gateway.as_ref().map(|g| json!({
                "address": crate::diag::iface::shareable_gateway(g.gateway).map(|a| a.to_string()),
                "method": g.method,
                "samples": g.samples.len(),
                "answered": g.samples.iter().filter(|s| s.rtt_ms.is_some()).count(),
            })),
            "diagnosis": d,
            "advice": a,
            "history": history.map(Comparison::json),
            "data_used_bytes": m.total_bytes(),
        }),
    );
    let mut doc = Value::Object(map);
    round_floats(&mut doc);
    doc
}

/// Rounds every fractional number to 3 decimals: microsecond precision is
/// more than the measurement has, and long decimals only add noise.
fn round_floats(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64() {
                *v = round3(x);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(round_floats),
        Value::Object(map) => map.values_mut().for_each(round_floats),
        _ => {}
    }
}

fn prefix(d: Direction) -> &'static str {
    match d {
        Direction::Download => "dl",
        Direction::Upload => "ul",
    }
}

/// The JSON for a failed run: Apple's error fields plus the message.
pub fn error_document(message: &str) -> Value {
    json!({
        "error_code": 1,
        "error_domain": "networkquality",
        "error_message": message,
    })
}

/// Serializes like Apple's tool: sorted keys, two-space indent, `"key" : value`.
pub fn to_string(value: &Value) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, AppleFormatter::default());
    serde::Serialize::serialize(value, &mut ser).expect("a JSON value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

#[derive(Default)]
struct AppleFormatter {
    indent: usize,
    has_value: bool,
}

impl AppleFormatter {
    fn newline<W: ?Sized + io::Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.indent {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl Formatter for AppleFormatter {
    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(b"[")
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent -= 1;
        if self.has_value {
            self.newline(w)?;
        }
        w.write_all(b"]")
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.newline(w)
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.indent -= 1;
        if self.has_value {
            self.newline(w)?;
        }
        w.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        self.newline(w)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advice::advise;
    use crate::diag::analyze;
    use crate::diag::tests::measurement;

    #[test]
    fn formats_like_apple() {
        let v = json!({"b": [1, 2], "a": 1.5, "c": {}, "d": []});
        assert_eq!(
            to_string(&v),
            "{\n  \"a\" : 1.5,\n  \"b\" : [\n    1,\n    2\n  ],\n  \"c\" : {},\n  \"d\" : []\n}"
        );
    }

    #[test]
    fn has_apples_sequential_fields() {
        let m = measurement(94.0, 418.0);
        let d = analyze(&m);
        let a = advise(&m, &d);
        let v = document(&m, &d, &a, None);
        for key in [
            "base_rtt",
            "dl_throughput",
            "ul_throughput",
            "dl_flows",
            "ul_flows",
            "start_date",
            "end_date",
            "il_h2_req_resp",
            "il_tcp_handshake_443",
            "il_tls_handshake",
            "lud_foreign_dl_h2_req_resp",
            "lud_foreign_dl_tcp_handshake_443",
            "lud_foreign_dl_tls_handshake",
            "lud_self_dl_h2_req_resp",
            "lud_foreign_ul_h2_req_resp",
            "lud_self_ul_h2_req_resp",
            "os_version",
            "test_endpoint",
        ] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert!(v.get("responsiveness").is_none());
        assert_eq!(v["base_rtt"], json!(20.0));
        assert_eq!(v["dl_throughput"], json!(100_000_000u64));
        assert_eq!(v["networkquality"]["diagnosis"]["grade"], json!("D"));
        assert_eq!(
            v["networkquality"]["confidence"]["ul_throughput"],
            json!("High")
        );
        // The text output parses back.
        let back: Value = serde_json::from_str(&to_string(&v)).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn shared_results_do_not_identify_the_network() {
        // A router that answers with the name its owner gave it and no model,
        // behind a gateway with a public address.
        let mut m = measurement(30.0, 420.0);
        let mut i = crate::diag::tests::wifi_interface(-60, 5180);
        i.gateway = Some("198.51.100.1".parse().unwrap());
        i.gateway_mac = Some("f0:9f:c2:00:00:01".into());
        m.interface = Some(i);
        let mut g = crate::diag::tests::gateway(2.0, 2.0, 2.0);
        g.gateway = "198.51.100.1".parse().unwrap();
        m.gateway = Some(g);
        m.router = Some(crate::diag::router::RouterInfo {
            manufacturer: Some("TP-Link".into()),
            friendly_name: Some("Smith Family Router".into()),
            ..Default::default()
        });
        let d = analyze(&m);
        let a = advise(&m, &d);
        let json = to_string(&document(&m, &d, &a, None));
        let text = crate::report::diagnosis(&m, &d, &a, None) + &crate::report::verbose(&m, &d);
        for shared in [&json, &text] {
            for secret in ["Smith", "198.51.100.1", "f0:9f:c2"] {
                assert!(!shared.contains(secret), "{secret} in:\n{shared}");
            }
        }
        assert!(text.contains("TP-Link"), "{text}");
        assert!(text.contains("Router: address not shown"), "{text}");
        // An IPv6 gateway, which can carry the router's MAC address.
        let gw6: std::net::IpAddr = "fe80::f29f:c2ff:fe00:1".parse().unwrap();
        m.interface.as_mut().unwrap().gateway = Some(gw6);
        m.gateway.as_mut().unwrap().gateway = gw6;
        let json = to_string(&document(&m, &d, &a, None));
        assert!(!json.contains("f29f"), "{json}");
        // A private IPv4 address, as every home network uses, is shown.
        m.interface.as_mut().unwrap().gateway = Some("192.168.1.1".parse().unwrap());
        m.gateway.as_mut().unwrap().gateway = "192.168.1.1".parse().unwrap();
        let v = document(&m, &d, &a, None);
        assert_eq!(
            v["networkquality"]["gateway"]["address"],
            json!("192.168.1.1")
        );
        assert_eq!(
            v["networkquality"]["interface"]["gateway"],
            json!("192.168.1.1")
        );
    }

    #[test]
    fn errors_have_apples_fields() {
        let v = error_document("no network");
        assert_eq!(v["error_code"], json!(1));
        assert_eq!(v["error_domain"], json!("networkquality"));
    }
}
