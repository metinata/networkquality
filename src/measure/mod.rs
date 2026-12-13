//! Runs a whole test: configuration, idle latency, load phases, and the
//! local observations the diagnosis needs (gateway latency, interface).

pub mod controller;
pub mod phase;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use serde::Serialize;

pub use controller::{Confidence, ForeignSample, Params, ProbeSet, Rpm};
pub use phase::{IdleOutput, PhaseOutput, Unfinished};

use crate::config::{self, ConfigSource, TestConfig};
use crate::diag::gateway::{self, GatewayTrace, Pinger};
use crate::diag::iface::{self, InterfaceInfo};
use crate::diag::router::{self, RouterInfo};
use crate::error::{Error, Result};
use crate::net::{self, Binding, Connector, Purpose};
use crate::stats;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Direction {
    Download,
    Upload,
}

impl Direction {
    /// Apple's words: "Downlink" and "Uplink".
    pub fn link(self) -> &'static str {
        match self {
            Direction::Download => "Downlink",
            Direction::Upload => "Uplink",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Mode {
    /// Download, then upload: tells which direction suffers.
    Sequential,
    /// Both at once, like Apple's default.
    Parallel,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub config: ConfigSource,
    /// `-r`: connect to this host for the configuration request.
    pub config_host: Option<String>,
    pub insecure: bool,
    /// `-I`: interface name.
    pub interface: Option<String>,
    pub mode: Mode,
    pub download: bool,
    pub upload: bool,
    /// Longest run time of the load phases together.
    pub max_duration: Duration,
    pub params: Params,
    /// Ping the gateway and look for the router (local network only).
    pub local_checks: bool,
    /// Foreign probes of the idle measurement.
    pub idle_rounds: usize,
}

impl Options {
    pub fn new(config: ConfigSource) -> Options {
        Options {
            config,
            config_host: None,
            insecure: false,
            interface: None,
            mode: Mode::Sequential,
            download: true,
            upload: true,
            max_duration: Duration::from_secs(40),
            params: Params::default(),
            local_checks: true,
            idle_rounds: 10,
        }
    }
}

/// Live progress of a load phase, once per interval.
#[derive(Debug, Clone)]
pub struct LoadProgress {
    pub directions: Vec<Direction>,
    pub goodput_bps: Vec<f64>,
    pub bytes: Vec<u64>,
    pub flows: Vec<usize>,
    pub rpm: Option<f64>,
    pub elapsed: Duration,
}

#[derive(Debug, Clone)]
pub enum Progress {
    Config,
    Idle,
    Load(LoadProgress),
    /// The router is pinged on with the line idle again.
    Router,
}

/// What the test server told about us and itself.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ServerInfo {
    /// The configuration's location (URL or file).
    pub config_source: String,
    /// Apple's `Apple-Client-ASN` / `Apple-Client-ASN-Company` headers: the
    /// network (ISP) the test runs from.
    pub client_asn: Option<u32>,
    pub client_asn_company: Option<String>,
}

/// Everything a test observed; the input of the reports and the diagnosis.
#[derive(Debug, Clone)]
pub struct Measurement {
    pub config: TestConfig,
    pub server: ServerInfo,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub tls_version: &'static str,
    pub mode: Mode,
    pub params: Params,
    pub idle: IdleOutput,
    pub phases: Vec<PhaseOutput>,
    pub gateway: Option<GatewayTrace>,
    pub interface: Option<InterfaceInfo>,
    pub router: Option<RouterInfo>,
    pub start_date: DateTime<Local>,
    pub end_date: DateTime<Local>,
    pub duration: Duration,
}

/// A direction's results, from whichever phase measured it.
#[derive(Debug, Clone, Copy)]
pub struct DirectionView<'a> {
    pub direction: Direction,
    pub phase: &'a PhaseOutput,
    pub track: usize,
}

impl DirectionView<'_> {
    pub fn goodput_bps(&self) -> f64 {
        self.phase.summary.goodput_bps[self.track]
    }

    pub fn goodput_confidence(&self) -> Confidence {
        self.phase.summary.goodput_confidence[self.track]
    }

    pub fn flows(&self) -> usize {
        self.phase.flows[self.track]
    }

    pub fn bytes(&self) -> u64 {
        self.phase.bytes[self.track]
    }
}

impl Measurement {
    pub fn direction(&self, d: Direction) -> Option<DirectionView<'_>> {
        self.phases.iter().find_map(|phase| {
            phase.track(d).map(|track| DirectionView {
                direction: d,
                phase,
                track,
            })
        })
    }

    /// Idle latency as Apple reports it: the mean of the trimmed means of the
    /// TCP, TLS and HTTP times of the idle foreign probes.
    pub fn idle_latency_ms(&self) -> Option<f64> {
        let probes = ProbeSet {
            foreign: self.idle.foreign.clone(),
            self_ms: vec![],
        };
        let t = self.params.trim_percent;
        let tcp = stats::trimmed_mean(&probes.tcp_ms(), t)?;
        let tls = stats::trimmed_mean(&probes.tls_ms(), t)?;
        let http = stats::trimmed_mean(&probes.http_ms(), t)?;
        Some((tcp + tls + http) / 3.0)
    }

    /// Bytes moved by the load connections.
    pub fn total_bytes(&self) -> u64 {
        self.phases.iter().flat_map(|p| p.bytes.iter()).sum()
    }
}

/// Runs a test. `progress` is called as the test advances.
pub async fn run(opts: &Options, progress: &mut dyn FnMut(&Progress)) -> Result<Measurement> {
    if !opts.download && !opts.upload {
        return Err(Error::Usage(
            "Nothing to measure: both download (-d) and upload (-u) are off.".into(),
        ));
    }
    let start_date = Local::now();
    let t0 = Instant::now();
    let tls = net::tls::client_config(opts.insecure)?;
    let binding = match &opts.interface {
        Some(name) => Some(iface::binding_for(name)?),
        None => None,
    };

    progress(&Progress::Config);
    let (config, server) = load_config(opts, tls.clone(), binding.clone()).await?;

    let addrs = net::resolve(config.connect_host(), config.port).await?;
    let addrs = net::filter_for_binding(addrs, binding.as_ref());
    if addrs.is_empty() {
        return Err(Error::Interface(format!(
            "Interface {} cannot reach {}.",
            opts.interface.as_deref().unwrap_or("?"),
            config.connect_host()
        )));
    }
    let connector = Arc::new(Connector::new(&config.host, tls, binding)?);
    let warm = net::connect_first(connector.clone(), &addrs, Purpose::Probe).await?;
    let (local, peer, tls_version) = (warm.local, warm.peer, warm.tls_version);

    // Local observations run alongside the test.
    let interface = iface::lookup(local.ip());
    let gateway = interface.as_ref().and_then(|i| i.gateway);
    // The router checks need a router of the user's own: through a VPN, on a
    // mobile connection or straight on the provider's network, the gateway's
    // pings would cross the loaded line too.
    let skip_local = !opts.local_checks
        || local.ip().is_loopback()
        || interface
            .as_ref()
            .is_some_and(|i| i.vpn.is_some() || !crate::diag::gateway_is_home_router(i));
    let pinger = match (skip_local, gateway) {
        (false, Some(gw)) => Some(Pinger::start(gw, t0)),
        _ => None,
    };
    let router_task = match (skip_local, gateway) {
        (false, Some(gw)) => Some(tokio::spawn(router::discover(gw, local.ip()))),
        _ => None,
    };

    let shared = Arc::new(phase::Shared {
        connector,
        addr: peer,
        config: config.clone(),
        params: opts.params.clone(),
        upload_chunk: net::body::random_bytes(net::body::UPLOAD_CHUNK, seed()),
        t0,
    });

    progress(&Progress::Idle);
    let idle = phase::run_idle(&shared, warm.sender.clone(), opts.idle_rounds.max(1)).await?;
    drop(warm);

    let plan: Vec<Vec<Direction>> = match opts.mode {
        Mode::Parallel if opts.download && opts.upload => {
            vec![vec![Direction::Download, Direction::Upload]]
        }
        _ => {
            let mut v = Vec::new();
            if opts.download {
                v.push(vec![Direction::Download]);
            }
            if opts.upload {
                v.push(vec![Direction::Upload]);
            }
            v
        }
    };
    let per_phase = opts.max_duration / plan.len() as u32;
    let mut phases = Vec::with_capacity(plan.len());
    for (i, dirs) in plan.iter().enumerate() {
        if i > 0 {
            // Let the queues of the previous phase drain.
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let mut forward = |p: &LoadProgress| progress(&Progress::Load(p.clone()));
        phases.push(phase::run_phase(&shared, dirs, per_phase, &mut forward).await?);
    }

    let gateway = match pinger {
        Some(p) => {
            // A router that left pings unanswered is pinged on with the line
            // idle again: how many it leaves unanswered then tells a router
            // that limits its answers from a congested link.
            if p.has_lost_pings() {
                progress(&Progress::Router);
                tokio::time::sleep(gateway::AFTER_LOAD).await;
            }
            // Stopping waits for the pings in flight, up to 1.5 s: not on the
            // runtime's own threads.
            tokio::task::spawn_blocking(move || p.stop()).await.ok()
        }
        None => None,
    };
    let router = match router_task {
        Some(task) => tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten(),
        None => None,
    };

    Ok(Measurement {
        config,
        server,
        local,
        peer,
        tls_version,
        mode: opts.mode,
        params: opts.params.clone(),
        idle,
        phases,
        gateway,
        interface,
        router,
        start_date,
        end_date: Local::now(),
        duration: t0.elapsed(),
    })
}

async fn load_config(
    opts: &Options,
    tls: Arc<rustls::ClientConfig>,
    binding: Option<Binding>,
) -> Result<(TestConfig, ServerInfo)> {
    match &opts.config {
        ConfigSource::File(path) => {
            let bytes = std::fs::read(path).map_err(|e| {
                Error::Config(format!(
                    "Cannot read the configuration {}: {e}",
                    path.display()
                ))
            })?;
            let config = config::parse(&bytes)?;
            Ok((
                config,
                ServerInfo {
                    config_source: path.display().to_string(),
                    ..ServerInfo::default()
                },
            ))
        }
        ConfigSource::Url(uri) => {
            let (body, headers) =
                net::fetch_small(uri, opts.config_host.as_deref(), tls, binding).await?;
            let config = config::parse(&body).map_err(|e| match e {
                Error::Config(msg) => Error::Config(format!("{msg} (from {uri})")),
                other => other,
            })?;
            let header = |name: &str| {
                headers
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            };
            Ok((
                config,
                ServerInfo {
                    config_source: uri.to_string(),
                    client_asn: header("apple-client-asn").and_then(|v| v.parse().ok()),
                    // Shown in the report: a server must not flood it.
                    client_asn_company: header("apple-client-asn-company")
                        .map(|v| crate::error::printable(&v, 60)),
                },
            ))
        }
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(42)
}
