//! Connections with timing: TCP handshake, TLS handshake and HTTP/2.
//!
//! Every connection the test makes goes through [`Connector::connect`], which
//! times the TCP and TLS handshakes separately (the "foreign probe" of the
//! draft needs both) and returns an HTTP/2 [`SendRequest`] that the load
//! generator and the self probes share.

pub mod body;
pub mod meter;
pub mod tls;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use http::{Request, Response, Uri, header};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::client::conn::http2::{self, SendRequest};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::ServerName;
use tokio::net::TcpSocket;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsConnector;

pub use body::ReqBody;

use crate::error::{Error, Result};

pub const USER_AGENT: &str = concat!(
    "networkquality/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/metinata/networkquality)"
);

/// Gives up on a TCP handshake after this long. Generous, because under
/// heavy bufferbloat a SYN can wait seconds in a queue, and that wait is
/// exactly what the test measures.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);
/// RFC 8305 "Connection Attempt Delay".
const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);
/// HTTP/2 receive windows. Small windows cap the throughput of a single
/// connection at window/RTT; these allow ~1.3 Gbit/s per connection at 50 ms.
const STREAM_WINDOW: u32 = 8 * 1024 * 1024;
const CONNECTION_WINDOW: u32 = 16 * 1024 * 1024;
/// TCP_NOTSENT_LOWAT for load connections: keeps the unsent part of the
/// socket buffer small so that a self probe is not stuck behind megabytes of
/// our own upload data (draft §4.1.1). macOS takes the option too, but its
/// sockets still hold much more (see docs/method.md).
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
const NOTSENT_LOWAT: libc::c_int = 16 * 1024;
/// What an upload connection may hold back before the socket: HTTP/2 data
/// per stream, and TLS records not yet written. A self probe on the
/// connection waits behind the TLS records, so both stay small; they still
/// carry several Gbit/s per connection.
const UPLOAD_SEND_BUFFER: usize = 64 * 1024;
const UPLOAD_TLS_BUFFER: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// A load-generating connection that downloads.
    Download,
    /// A load-generating connection that uploads.
    Upload,
    /// A probe or the idle connection.
    Probe,
}

/// Source addresses for `-I <interface>`.
#[derive(Debug, Clone)]
pub struct Binding {
    pub name: String,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

impl Binding {
    fn source_for(&self, addr: &SocketAddr) -> Option<IpAddr> {
        match addr {
            SocketAddr::V4(_) => self.v4.map(IpAddr::V4),
            SocketAddr::V6(_) => self.v6.map(IpAddr::V6),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timings {
    pub tcp: Duration,
    pub tls: Duration,
    /// Round trips of the TLS handshake: 1 for TLS 1.3, 2 for TLS 1.2.
    pub tls_rtts: u32,
}

impl Timings {
    /// TLS handshake time per round trip, the `tls_f` of the draft.
    pub fn tls_per_rtt(&self) -> Duration {
        self.tls / self.tls_rtts.max(1)
    }
}

/// An established HTTP/2 connection. Dropping it closes the connection.
pub struct Conn {
    pub sender: SendRequest<ReqBody>,
    pub timings: Timings,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub tls_version: &'static str,
    /// Bytes the server has acknowledged, for an upload connection where the
    /// system reports them.
    pub meter: Option<meter::AckMeter>,
    driver: JoinHandle<()>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

pub struct Connector {
    tls: TlsConnector,
    server_name: ServerName<'static>,
    binding: Option<Binding>,
}

impl Connector {
    /// `host` is the name for TLS SNI and certificate checks; the address to
    /// connect to is given per call.
    pub fn new(
        host: &str,
        tls: Arc<rustls::ClientConfig>,
        binding: Option<Binding>,
    ) -> Result<Connector> {
        let server_name = ServerName::try_from(host.to_string()).map_err(|_| Error::Tls {
            host: host.to_string(),
            detail: "not a valid host name".into(),
        })?;
        Ok(Connector {
            tls: TlsConnector::from(tls),
            server_name,
            binding,
        })
    }

    pub fn host(&self) -> String {
        match &self.server_name {
            ServerName::DnsName(n) => n.as_ref().to_string(),
            ServerName::IpAddress(ip) => IpAddr::from(*ip).to_string(),
            _ => String::new(),
        }
    }

    /// Opens a new TCP + TLS + HTTP/2 connection to `addr` and times the
    /// TCP and TLS handshakes.
    pub async fn connect(&self, addr: SocketAddr, purpose: Purpose) -> Result<Conn> {
        let host = self.host();
        let socket = match addr {
            SocketAddr::V4(_) => TcpSocket::new_v4(),
            SocketAddr::V6(_) => TcpSocket::new_v6(),
        }?;
        socket.set_nodelay(true)?;
        if let Some(binding) = &self.binding {
            let source = binding.source_for(&addr).ok_or_else(|| {
                Error::Interface(format!(
                    "Interface {} has no {} address to reach {addr}.",
                    binding.name,
                    if addr.is_ipv4() { "IPv4" } else { "IPv6" }
                ))
            })?;
            socket.bind(SocketAddr::new(source, 0))?;
            // Linux routes by destination, whatever the source address: without
            // this, the test could run over another interface and be reported
            // as this one.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            socket2::SockRef::from(&socket)
                .bind_device(Some(binding.name.as_bytes()))
                .map_err(|e| {
                    Error::Interface(format!(
                        "Cannot tie the test to interface {}: {e}. Before Linux 5.7, -I \
                         needs root or the CAP_NET_RAW capability.",
                        binding.name
                    ))
                })?;
        }
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        if purpose != Purpose::Probe {
            set_notsent_lowat(&socket, NOTSENT_LOWAT);
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
        let _ = purpose;

        let started = Instant::now();
        let tcp = match tokio::time::timeout(CONNECT_TIMEOUT, socket.connect(addr)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => {
                return Err(Error::Connect {
                    target: format!("{host} ({addr})"),
                    detail: e.to_string(),
                });
            }
            Err(_) => {
                return Err(Error::Timeout {
                    target: format!("{host} ({addr})"),
                    step: "connect",
                    limit: CONNECT_TIMEOUT,
                });
            }
        };
        let tcp_time = started.elapsed();
        let local = tcp.local_addr()?;
        let meter = match purpose {
            Purpose::Upload => meter::AckMeter::new(&tcp),
            _ => None,
        };

        let started = Instant::now();
        let mut tls = match tokio::time::timeout(
            TLS_TIMEOUT,
            self.tls.connect(self.server_name.clone(), tcp),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => {
                return Err(Error::Tls {
                    host,
                    detail: e.to_string(),
                });
            }
            Err(_) => {
                return Err(Error::Timeout {
                    target: format!("{host} ({addr})"),
                    step: "complete the TLS handshake",
                    limit: TLS_TIMEOUT,
                });
            }
        };
        let tls_time = started.elapsed();
        if purpose == Purpose::Upload {
            tls.get_mut().1.set_buffer_limit(Some(UPLOAD_TLS_BUFFER));
        }
        let (_, session) = tls.get_ref();
        if session.alpn_protocol() != Some(b"h2") {
            return Err(Error::NoHttp2 { host });
        }
        let (tls_version, tls_rtts) = match session.protocol_version() {
            Some(rustls::ProtocolVersion::TLSv1_3) => ("TLS 1.3", 1),
            Some(rustls::ProtocolVersion::TLSv1_2) => ("TLS 1.2", 2),
            _ => ("TLS", 1),
        };
        // A server that wants a key share for another group answers with a
        // HelloRetryRequest, which costs one more round trip.
        let tls_rtts = match session.handshake_kind() {
            Some(rustls::HandshakeKind::FullWithHelloRetryRequest) => tls_rtts + 1,
            _ => tls_rtts,
        };

        let mut h2 = http2::Builder::new(TokioExecutor::new());
        h2.initial_stream_window_size(STREAM_WINDOW)
            .initial_connection_window_size(CONNECTION_WINDOW);
        if purpose == Purpose::Upload {
            h2.max_send_buf_size(UPLOAD_SEND_BUFFER);
        }
        let (sender, connection) = h2.handshake::<_, ReqBody>(TokioIo::new(tls)).await?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });

        Ok(Conn {
            sender,
            timings: Timings {
                tcp: tcp_time,
                tls: tls_time,
                tls_rtts,
            },
            local,
            peer: addr,
            tls_version,
            meter,
            driver,
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
const TCP_NOTSENT_LOWAT: libc::c_int = libc::TCP_NOTSENT_LOWAT;
/// Darwin's value, from `<netinet/tcp.h>`: libc defines the option only for
/// Linux.
#[cfg(target_vendor = "apple")]
const TCP_NOTSENT_LOWAT: libc::c_int = 0x201;

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn set_notsent_lowat(socket: &TcpSocket, bytes: libc::c_int) {
    use std::os::fd::AsRawFd;
    let fd = socket.as_raw_fd();
    // SAFETY: `fd` is an open socket owned by `socket` for the duration of
    // the call, and the option value is a properly sized and aligned c_int.
    let _ = unsafe {
        libc::setsockopt(
            fd,
            libc::IPPROTO_TCP,
            TCP_NOTSENT_LOWAT,
            (&bytes as *const libc::c_int).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
}

/// Looks up `host` (a name or an IP literal) and returns its addresses,
/// IPv6 and IPv4 interleaved with IPv6 first (RFC 8305 §4).
pub async fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let found = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Error::Resolve {
            host: host.to_string(),
            detail: e.to_string(),
        })?;
    let mut v6 = Vec::new();
    let mut v4 = Vec::new();
    for addr in found {
        let list = if addr.is_ipv6() { &mut v6 } else { &mut v4 };
        if !list.contains(&addr) {
            list.push(addr);
        }
    }
    let addrs = interleave(v6, v4);
    if addrs.is_empty() {
        return Err(Error::Resolve {
            host: host.to_string(),
            detail: "no addresses found".into(),
        });
    }
    Ok(addrs)
}

fn interleave(first: Vec<SocketAddr>, second: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut out = Vec::with_capacity(first.len() + second.len());
    let mut a = first.into_iter();
    let mut b = second.into_iter();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

/// Keeps only addresses the `-I` interface can reach.
pub fn filter_for_binding(addrs: Vec<SocketAddr>, binding: Option<&Binding>) -> Vec<SocketAddr> {
    match binding {
        None => addrs,
        Some(b) => addrs
            .into_iter()
            .filter(|a| b.source_for(a).is_some())
            .collect(),
    }
}

/// Connects to the first address that answers, starting a new attempt every
/// 250 ms or as soon as one fails (Happy Eyeballs, RFC 8305). A broken IPv6
/// path therefore costs at most 250 ms instead of failing the test.
pub async fn connect_first(
    connector: Arc<Connector>,
    addrs: &[SocketAddr],
    purpose: Purpose,
) -> Result<Conn> {
    let mut pending = addrs.iter().copied();
    let mut attempts: JoinSet<Result<Conn>> = JoinSet::new();
    let mut last_error = None;
    let mut start_next = true;
    loop {
        if start_next {
            if let Some(addr) = pending.next() {
                let connector = connector.clone();
                attempts.spawn(async move { connector.connect(addr, purpose).await });
            }
            start_next = false;
        }
        if attempts.is_empty() {
            return Err(last_error.unwrap_or_else(|| Error::Connect {
                target: connector.host(),
                detail: "no addresses to try".into(),
            }));
        }
        let more = pending.len() > 0;
        tokio::select! {
            done = attempts.join_next() => match done {
                Some(Ok(Ok(conn))) => {
                    attempts.abort_all();
                    return Ok(conn);
                }
                Some(Ok(Err(e))) => {
                    last_error = Some(e);
                    start_next = true;
                }
                Some(Err(e)) => {
                    last_error = Some(Error::Connect { target: connector.host(), detail: e.to_string() });
                    start_next = true;
                }
                None => {}
            },
            _ = tokio::time::sleep(HAPPY_EYEBALLS_DELAY), if more => start_next = true,
        }
    }
}

pub fn get(uri: &Uri) -> Request<ReqBody> {
    Request::get(uri.clone())
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT_ENCODING, "identity")
        .body(body::empty())
        .expect("a GET with a valid URI and static headers is valid")
}

pub fn post(uri: &Uri, body: ReqBody) -> Request<ReqBody> {
    Request::post(uri.clone())
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .expect("a POST with a valid URI and static headers is valid")
}

/// Turns a non-2xx response into an error naming the URL.
pub fn check_status(resp: &Response<Incoming>, uri: &Uri) -> Result<()> {
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let retry_after = resp
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    Err(Error::Status {
        url: uri.to_string(),
        status: status.as_u16(),
        retry_after,
    })
}

/// Reads a whole response body, failing if it exceeds `limit` bytes.
pub async fn read_body(mut body: Incoming, limit: usize) -> Result<Bytes> {
    let mut out = BytesMut::new();
    while let Some(frame) = body.frame().await {
        if let Some(data) = frame?.data_ref() {
            if out.len() + data.len() > limit {
                return Err(Error::Http(format!("response larger than {limit} bytes")));
            }
            out.extend_from_slice(data);
        }
    }
    Ok(out.freeze())
}

/// Fetches a small resource (the test configuration) over a fresh
/// connection. `connect_to` overrides the host whose addresses are used
/// (`-r`). Returns the body and the response headers.
pub async fn fetch_small(
    uri: &Uri,
    connect_to: Option<&str>,
    tls: Arc<rustls::ClientConfig>,
    binding: Option<Binding>,
) -> Result<(Bytes, http::HeaderMap)> {
    let (host, port) = crate::config::host_port(uri);
    let target = connect_to.unwrap_or(&host);
    let addrs = filter_for_binding(resolve(target, port).await?, binding.as_ref());
    if let (true, Some(b)) = (addrs.is_empty(), &binding) {
        return Err(Error::Interface(format!(
            "Interface {} cannot reach {target}: it has no address of the same IP version.",
            b.name
        )));
    }
    let connector = Arc::new(Connector::new(&host, tls, binding)?);
    let conn = connect_first(connector, &addrs, Purpose::Probe).await?;
    let mut sender = conn.sender.clone();
    // One limit for the answer and its body: a server that sends the headers
    // and then stalls must not hang the test.
    let fetch = async {
        let resp = sender.send_request(get(uri)).await?;
        if resp.status().is_redirection() {
            let to = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("?");
            return Err(Error::Config(format!(
                "{uri} redirects to {}. Give the final URL to -C.",
                crate::error::printable(to, 200)
            )));
        }
        check_status(&resp, uri)?;
        let headers = resp.headers().clone();
        let body = read_body(resp.into_body(), 64 * 1024).await?;
        Ok((body, headers))
    };
    tokio::time::timeout(Duration::from_secs(15), fetch)
        .await
        .map_err(|_| Error::Http(format!("no complete answer from {uri} within 15 seconds")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn interleaves_ipv6_first() {
        let v6 = vec![a("[::1]:443"), a("[::2]:443"), a("[::3]:443")];
        let v4 = vec![a("1.1.1.1:443")];
        assert_eq!(
            interleave(v6, v4),
            vec![
                a("[::1]:443"),
                a("1.1.1.1:443"),
                a("[::2]:443"),
                a("[::3]:443")
            ]
        );
        assert_eq!(
            interleave(vec![], vec![a("1.1.1.1:1")]),
            vec![a("1.1.1.1:1")]
        );
    }

    #[test]
    fn binding_filters_address_families() {
        let b = Binding {
            name: "eth0".into(),
            v4: Some(Ipv4Addr::new(192, 168, 1, 5)),
            v6: None,
        };
        let addrs = vec![a("[::1]:443"), a("1.1.1.1:443")];
        assert_eq!(
            filter_for_binding(addrs.clone(), Some(&b)),
            vec![a("1.1.1.1:443")]
        );
        assert_eq!(filter_for_binding(addrs.clone(), None), addrs);
    }

    #[test]
    fn tls_time_is_normalized_per_round_trip() {
        let t = Timings {
            tcp: Duration::from_millis(10),
            tls: Duration::from_millis(40),
            tls_rtts: 2,
        };
        assert_eq!(t.tls_per_rtt(), Duration::from_millis(20));
    }

    /// A TLS server on 127.0.0.1 with only these key exchange groups, which
    /// completes one handshake and holds the connection until it closes.
    async fn tls_server(
        kx_groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    ) -> SocketAddr {
        let key = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let private = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()),
        );
        let mut provider = (*tls::provider()).clone();
        provider.kx_groups = kx_groups;
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![key.cert.der().clone()], private)
            .unwrap();
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            let mut sink = [0u8; 1024];
            while let Ok(1..) = tokio::io::AsyncReadExt::read(&mut tls, &mut sink).await {}
        });
        addr
    }

    #[tokio::test]
    #[allow(deprecated)]
    async fn a_hello_retry_request_counts_as_a_round_trip() {
        use rustls::crypto::ring::kx_group::{SECP384R1, X25519};
        let connector =
            Connector::new("localhost", tls::client_config(true).unwrap(), None).unwrap();

        // The server takes the client's X25519 share.
        let conn = connector
            .connect(tls_server(vec![X25519]).await, Purpose::Probe)
            .await
            .unwrap();
        assert_eq!(conn.timings.tls_rtts, 1);

        // This server knows only P-384, so it asks for a share of that.
        let conn = connector
            .connect(tls_server(vec![SECP384R1]).await, Purpose::Probe)
            .await
            .unwrap();
        assert_eq!(conn.timings.tls_rtts, 2);
    }

    /// A server that takes the connection but never answers the handshake:
    /// a timeout, reported as such, without the advice for certificate errors.
    #[tokio::test(start_paused = true)]
    async fn a_silent_server_is_a_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (_held, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let connector =
            Connector::new("localhost", tls::client_config(true).unwrap(), None).unwrap();
        let err = connector.connect(addr, Purpose::Probe).await.err().unwrap();
        assert!(err.is_timeout(), "{err}");
        let text = err.to_string();
        assert!(text.contains("took more than 10 seconds"), "{text}");
        assert!(!text.contains("-k") && !text.contains("proxy"), "{text}");
        assert!(!Error::Http("x".into()).is_timeout());
    }

    #[tokio::test]
    async fn an_interface_without_the_servers_ip_version_is_named() {
        let b = Binding {
            name: "tun0".into(),
            v4: None,
            v6: Some(Ipv6Addr::LOCALHOST),
        };
        let uri: Uri = "https://127.0.0.1:1/.well-known/nq".parse().unwrap();
        let err = fetch_small(&uri, None, tls::client_config(true).unwrap(), Some(b))
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&err, Error::Interface(m) if m.contains("tun0")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn resolves_ip_literals_without_dns() {
        let addrs = resolve("127.0.0.1", 4043).await.unwrap();
        assert_eq!(addrs, vec![a("127.0.0.1:4043")]);
    }

    #[test]
    fn requests_carry_the_headers_the_draft_asks_for() {
        let uri: Uri = "https://x.test/small".parse().unwrap();
        let req = get(&uri);
        assert_eq!(req.headers()[header::ACCEPT_ENCODING], "identity");
        assert!(
            req.headers()[header::USER_AGENT]
                .to_str()
                .unwrap()
                .starts_with("networkquality/")
        );
        let req = post(&uri, body::empty());
        assert_eq!(
            req.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
    }
}
