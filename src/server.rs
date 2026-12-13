//! `-S <port>`: a responsiveness test server, compatible with Apple's
//! networkQuality client (`networkQuality -k -C https://host:port/.well-known/nq`).
//!
//! It is also the server the tests run against. It serves:
//! - `/.well-known/nq` (and `/config`): the configuration, pointing at itself
//! - `/small`: 1 byte
//! - `/large`: 8 GiB of incompressible data
//! - `/slurp`: accepts an upload of any size
//!
//! The certificate is generated at start and self-signed, so clients need -k.
//! It names only localhost: the computer's other addresses would tell
//! anyone who connects about its networks (and, for some IPv6 addresses, its
//! MAC address), and with -k no client checks them anyway.

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode, header};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::server::conn::http2;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use crate::error::{Error, Result};
use crate::net::body::random_bytes;

/// Size of `/large`, as the draft asks (at least 8 GB).
pub const LARGE_SIZE: u64 = 8 * 1024 * 1024 * 1024;
const CHUNK: usize = 256 * 1024;
/// Connections served at once. A client opens a few dozen at most (up to 16
/// load connections per direction, and probes); further connections wait
/// until one closes.
const MAX_CONNECTIONS: usize = 512;
/// Time a client has for the TLS handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// An idle connection is pinged this often, and closed if the client does
/// not answer within as long: it finds clients that went away silently.
const KEEP_ALIVE: Duration = Duration::from_secs(20);
/// Pause after a failed accept, such as when the process is out of file
/// descriptors: accept would fail again at once until a connection closes.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

type ResBody = BoxBody<Bytes, Infallible>;

pub struct Server {
    pub addrs: Vec<SocketAddr>,
    pub certificate: CertificateDer<'static>,
    tasks: Vec<JoinHandle<()>>,
}

impl Server {
    /// The configuration URL for a client on this machine.
    pub fn local_config_url(&self) -> String {
        let port = self.addrs.first().map(|a| a.port()).unwrap_or(0);
        format!("https://127.0.0.1:{port}/.well-known/nq")
    }

    pub fn port(&self) -> u16 {
        self.addrs.first().map(|a| a.port()).unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// Starts serving on `port` (0 picks a free one) on all IPv4 addresses and,
/// where available, all IPv6 addresses. `loopback_only` binds 127.0.0.1.
pub async fn start(port: u16, loopback_only: bool) -> Result<Server> {
    start_with(port, loopback_only, HANDSHAKE_TIMEOUT).await
}

/// [`start`], with the time a client has for the TLS handshake.
async fn start_with(port: u16, loopback_only: bool, handshake: Duration) -> Result<Server> {
    let names = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    let key = rcgen::generate_simple_self_signed(names)
        .map_err(|e| Error::Unsupported(format!("Cannot create a certificate: {e}")))?;
    let certificate = key.cert.der().clone();
    let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()));

    let mut config =
        rustls::ServerConfig::builder_with_provider(crate::net::tls::server_provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Unsupported(e.to_string()))?
            .with_no_client_auth()
            .with_single_cert(vec![certificate.clone()], private)
            .map_err(|e| Error::Unsupported(format!("Cannot use the certificate: {e}")))?;
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let large_chunk = random_bytes(CHUNK, 0x5eed);

    let binds: Vec<SocketAddr> = if loopback_only {
        vec![SocketAddr::from(([127, 0, 0, 1], port))]
    } else {
        vec![
            SocketAddr::from(([0, 0, 0, 0], port)),
            SocketAddr::from(([0u16; 8], port)),
        ]
    };
    let mut addrs = Vec::new();
    let mut tasks = Vec::new();
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    for (k, bind) in binds.into_iter().enumerate() {
        // The IPv6 listener uses the port the IPv4 one got.
        let bind = if k > 0 && port == 0 {
            SocketAddr::new(
                bind.ip(),
                addrs.first().map(|a: &SocketAddr| a.port()).unwrap_or(0),
            )
        } else {
            bind
        };
        let listener = match listener(bind) {
            Ok(l) => l,
            Err(e) if k > 0 => {
                let _ = e; // No IPv6 here: serve IPv4 only.
                continue;
            }
            Err(e) => {
                return Err(Error::Unsupported(format!("Cannot listen on {bind}: {e}")));
            }
        };
        addrs.push(listener.local_addr()?);
        let acceptor = acceptor.clone();
        let chunk = large_chunk.clone();
        tasks.push(tokio::spawn(accept_loop(
            listener,
            acceptor,
            chunk,
            slots.clone(),
            handshake,
        )));
    }
    Ok(Server {
        addrs,
        certificate,
        tasks,
    })
}

fn listener(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(addr),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.set_reuse_address(!cfg!(windows))?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
}

async fn accept_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    chunk: Bytes,
    slots: Arc<Semaphore>,
    handshake: Duration,
) {
    loop {
        // A free slot first: while all are taken, new connections wait in
        // the system's queue instead of costing memory here.
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let tcp = match listener.accept().await {
            Ok((tcp, _)) => tcp,
            Err(_) => {
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            }
        };
        let _ = tcp.set_nodelay(true);
        let acceptor = acceptor.clone();
        let chunk = chunk.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let Ok(Ok(tls)) = tokio::time::timeout(handshake, acceptor.accept(tcp)).await else {
                return;
            };
            let service = service_fn(move |req| handle(req, chunk.clone()));
            let _ = http2::Builder::new(TokioExecutor::new())
                .timer(TokioTimer::new())
                .keep_alive_interval(KEEP_ALIVE)
                .keep_alive_timeout(KEEP_ALIVE)
                .initial_stream_window_size(8 * 1024 * 1024)
                .initial_connection_window_size(16 * 1024 * 1024)
                .max_concurrent_streams(1000)
                .serve_connection(TokioIo::new(tls), service)
                .await;
        });
    }
}

fn full(body: impl Into<Bytes>) -> ResBody {
    Full::new(body.into()).boxed()
}

async fn handle(
    req: Request<Incoming>,
    chunk: Bytes,
) -> std::result::Result<Response<ResBody>, Infallible> {
    let path = req.uri().path().to_string();
    let response = match (req.method(), path.as_str()) {
        (&Method::GET, "/.well-known/nq" | "/config") => {
            let authority = req
                .uri()
                .authority()
                .map(|a| a.to_string())
                .or_else(|| {
                    req.headers()
                        .get(header::HOST)
                        .and_then(|h| h.to_str().ok())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "localhost".to_string());
            let base = format!("https://{authority}");
            let config = serde_json::json!({
                "version": 1,
                "urls": {
                    "small_download_url": format!("{base}/small"),
                    "large_download_url": format!("{base}/large"),
                    "upload_url": format!("{base}/slurp"),
                    "small_https_download_url": format!("{base}/small"),
                    "large_https_download_url": format!("{base}/large"),
                    "https_upload_url": format!("{base}/slurp"),
                }
            });
            Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CACHE_CONTROL, "no-store")
                .body(full(config.to_string()))
        }
        (&Method::GET, "/small") => Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CACHE_CONTROL, "no-store")
            .body(full(&b"x"[..])),
        (&Method::GET, "/large") => Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, LARGE_SIZE)
            .header(header::CACHE_CONTROL, "no-store")
            .body(
                LargeBody {
                    remaining: LARGE_SIZE,
                    chunk,
                }
                .boxed(),
            ),
        (&Method::POST, "/slurp") => {
            let started = Instant::now();
            let mut body = req.into_body();
            let mut total: u64 = 0;
            while let Some(frame) = body.frame().await {
                match frame {
                    Ok(f) => {
                        if let Some(d) = f.data_ref() {
                            total += d.len() as u64;
                        }
                    }
                    Err(_) => break,
                }
            }
            let ms = started.elapsed().as_millis().max(1) as u64;
            let summary = serde_json::json!({
                "DurationMs": ms,
                "Bytes": total,
                "BPS": total * 8 * 1000 / ms,
            });
            Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .body(full(summary.to_string()))
        }
        _ => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(full(&b"not found\n"[..])),
    };
    Ok(response.unwrap_or_else(|_| Response::new(full(&b""[..]))))
}

/// `/large`: the same incompressible chunk repeated up to `remaining` bytes.
struct LargeBody {
    remaining: u64,
    chunk: Bytes,
}

impl Body for LargeBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Bytes>, Infallible>>> {
        if self.remaining == 0 {
            return Poll::Ready(None);
        }
        let n = (self.chunk.len() as u64).min(self.remaining) as usize;
        self.remaining -= n as u64;
        Poll::Ready(Some(Ok(Frame::data(self.chunk.slice(..n)))))
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

/// Addresses other machines can use to reach this server, the most likely
/// one first.
pub fn reachable_addresses() -> Vec<IpAddr> {
    let interfaces = netdev::get_interfaces()
        .into_iter()
        .filter(|i| i.is_up() && !i.is_loopback())
        .map(|i| (i.default, i.ipv4_addrs()));
    order_addresses(interfaces)
}

/// The addresses of the interface with the default route come first: other
/// devices on the network reach that one. Virtual switches (WSL, Hyper-V,
/// Docker) follow in numeric order. Link-local addresses (169.254.x.x) are
/// left out: they mean that the interface got no address.
fn order_addresses(interfaces: impl Iterator<Item = (bool, Vec<Ipv4Addr>)>) -> Vec<IpAddr> {
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for (default, ips) in interfaces {
        let usable = ips
            .into_iter()
            .filter(|ip| !ip.is_link_local() && !ip.is_unspecified());
        if default {
            first.extend(usable);
        } else {
            rest.extend(usable);
        }
    }
    rest.sort();
    let mut out: Vec<IpAddr> = Vec::new();
    for ip in first.into_iter().chain(rest).map(IpAddr::V4) {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn large_body_ends_after_its_size() {
        let mut body = LargeBody {
            remaining: 10,
            chunk: Bytes::from_static(b"0123456"),
        };
        let a = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let b = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!((a.len(), b.len()), (7, 3));
        assert!(body.frame().await.is_none());
    }

    #[test]
    fn the_default_route_address_comes_first() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let interfaces = vec![
            (false, vec![ip("172.17.0.1")]),
            (false, vec![ip("169.254.10.20")]),
            (true, vec![ip("192.168.1.20")]),
            (false, vec![ip("10.0.0.5"), ip("192.168.1.20")]),
        ];
        let got: Vec<String> = order_addresses(interfaces.into_iter())
            .iter()
            .map(IpAddr::to_string)
            .collect();
        assert_eq!(got, ["192.168.1.20", "10.0.0.5", "172.17.0.1"]);
    }

    #[tokio::test]
    async fn the_certificate_names_only_this_computer() {
        let server = start(0, true).await.unwrap();
        let der = server.certificate.as_ref();
        let has = |ip: &[u8]| der.windows(ip.len()).any(|w| w == ip);
        // 127.0.0.1 as a subjectAltName IP address; no address of any
        // interface beyond the loopback ones.
        assert!(has(&[127, 0, 0, 1]));
        for iface in netdev::get_interfaces() {
            for addr in iface.ipv4_addrs() {
                if !addr.is_loopback() {
                    assert!(!has(&addr.octets()), "{addr} is in the certificate");
                }
            }
            for addr in iface.ipv6_addrs() {
                if !addr.is_loopback() {
                    assert!(!has(&addr.octets()), "{addr} is in the certificate");
                }
            }
        }
    }

    /// TLS 1.3 in one round trip: the server takes the client's X25519 key
    /// share instead of asking for another group.
    #[tokio::test]
    async fn a_handshake_takes_one_round_trip() {
        use crate::net::{Connector, Purpose, tls};
        let server = start(0, true).await.unwrap();
        let connector =
            Connector::new("localhost", tls::client_config(true).unwrap(), None).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], server.port()));
        let conn = connector.connect(addr, Purpose::Probe).await.unwrap();
        assert_eq!(conn.tls_version, "TLS 1.3");
        assert_eq!(conn.timings.tls_rtts, 1);
    }

    /// Connections that never start the TLS handshake are closed after the
    /// handshake timeout instead of being held forever.
    #[tokio::test]
    async fn silent_connections_are_closed() {
        use tokio::io::AsyncReadExt;
        let server = start_with(0, true, Duration::from_millis(200))
            .await
            .unwrap();
        let mut silent = tokio::net::TcpStream::connect(("127.0.0.1", server.port()))
            .await
            .unwrap();
        let mut buf = [0u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(10), silent.read(&mut buf)).await;
        assert!(
            matches!(read, Ok(Ok(0)) | Ok(Err(_))),
            "the server still holds the connection: {read:?}"
        );
    }
}
