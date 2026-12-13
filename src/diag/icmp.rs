//! Echo requests (ping) to the gateway without administrator rights.
//!
//! - Windows: `IcmpSendEcho` from iphlpapi, which any user may call.
//! - Linux and macOS: an unprivileged ICMP datagram socket. On Linux this
//!   needs the user's group in `net.ipv4.ping_group_range`, which most
//!   distributions allow; otherwise the caller falls back to TCP.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

pub struct IcmpPinger {
    inner: imp::Pinger,
}

impl IcmpPinger {
    pub fn new(target: Ipv4Addr) -> Option<IcmpPinger> {
        imp::Pinger::new(target).map(|inner| IcmpPinger { inner })
    }

    /// Sends one echo request and waits for its reply. Returns the round
    /// trip time, or `None` on timeout or error.
    pub fn ping(&mut self, timeout: Duration) -> Option<Duration> {
        self.inner.ping(timeout)
    }
}

/// The Internet checksum (RFC 1071).
#[cfg_attr(windows, allow(dead_code))]
fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for chunk in data.chunks(2) {
        let word = if chunk.len() == 2 {
            u16::from_be_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_be_bytes([chunk[0], 0])
        };
        sum += u32::from(word);
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// An ICMPv4 echo request with the given identifier and sequence number.
#[cfg_attr(windows, allow(dead_code))]
fn echo_request(ident: u16, seq: u16) -> Vec<u8> {
    let mut packet = vec![8u8, 0, 0, 0];
    packet.extend_from_slice(&ident.to_be_bytes());
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(b"networkquality-gw");
    let sum = checksum(&packet);
    packet[2..4].copy_from_slice(&sum.to_be_bytes());
    packet
}

/// True if `data` is an echo reply with sequence number `seq` and, if given,
/// identifier `ident`. Linux delivers the ICMP message alone; macOS includes
/// the IPv4 header.
#[cfg_attr(windows, allow(dead_code))]
fn is_reply(data: &[u8], ident: Option<u16>, seq: u16) -> bool {
    let icmp = if data.first().is_some_and(|b| b >> 4 == 4) {
        let ihl = usize::from(data[0] & 0x0f) * 4;
        data.get(ihl..).unwrap_or_default()
    } else {
        data
    };
    icmp.len() >= 8
        && icmp[0] == 0
        && icmp[1] == 0
        && ident.is_none_or(|id| icmp[4..6] == id.to_be_bytes())
        && icmp[6..8] == seq.to_be_bytes()
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    };

    pub struct Pinger {
        handle: HANDLE,
        target: Ipv4Addr,
    }

    // SAFETY: the ICMP handle is not tied to a thread; it is used by one
    // thread at a time through `&mut self`.
    unsafe impl Send for Pinger {}

    #[repr(C, align(8))]
    struct ReplyBuffer([u8; 512]);

    impl Pinger {
        pub fn new(target: Ipv4Addr) -> Option<Pinger> {
            // SAFETY: no arguments; the result is checked below.
            let handle = unsafe { IcmpCreateFile() };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return None;
            }
            Some(Pinger { handle, target })
        }

        pub fn ping(&mut self, timeout: Duration) -> Option<Duration> {
            let data = *b"networkquality-gw";
            let mut reply = ReplyBuffer([0; 512]);
            let started = Instant::now();
            // SAFETY: the handle is open, `data` and `reply` are valid for the
            // sizes passed, and the reply buffer is large enough for one
            // ICMP_ECHO_REPLY plus the echoed data and 8 bytes, as required.
            let count = unsafe {
                IcmpSendEcho(
                    self.handle,
                    u32::from_ne_bytes(self.target.octets()),
                    data.as_ptr().cast(),
                    data.len() as u16,
                    std::ptr::null(),
                    reply.0.as_mut_ptr().cast(),
                    reply.0.len() as u32,
                    timeout.as_millis().clamp(1, u128::from(u32::MAX)) as u32,
                )
            };
            let elapsed = started.elapsed();
            if count == 0 {
                return None;
            }
            // SAFETY: IcmpSendEcho returned at least one reply, so the buffer
            // starts with an initialized ICMP_ECHO_REPLY; it is 8-aligned.
            let first: ICMP_ECHO_REPLY = unsafe { std::ptr::read(reply.0.as_ptr().cast()) };
            // IP_SUCCESS is 0.
            (first.Status == 0).then_some(elapsed)
        }
    }

    impl Drop for Pinger {
        fn drop(&mut self) {
            // SAFETY: the handle came from IcmpCreateFile and is closed once.
            unsafe { IcmpCloseHandle(self.handle) };
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use std::mem::MaybeUninit;
    use std::net::{SocketAddr, SocketAddrV4};
    use std::sync::atomic::{AtomicU16, Ordering};

    /// Whether replies carry the identifier this program sent. Linux puts
    /// its own in place of it, and gives each socket only the replies to
    /// its pings. macOS keeps it, and gives every socket every reply, so
    /// several pinging sockets must each check for theirs.
    const REPLY_IDENT: bool = !cfg!(any(target_os = "linux", target_os = "android"));

    /// A different identifier for each socket of this program.
    fn next_ident() -> u16 {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        (std::process::id() as u16).wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub struct Pinger {
        socket: Socket,
        target: SockAddr,
        ident: u16,
        seq: u16,
    }

    impl Pinger {
        pub fn new(target: Ipv4Addr) -> Option<Pinger> {
            let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4)).ok()?;
            Some(Pinger {
                socket,
                target: SockAddr::from(SocketAddr::V4(SocketAddrV4::new(target, 0))),
                ident: next_ident(),
                seq: 0,
            })
        }

        pub fn ping(&mut self, timeout: Duration) -> Option<Duration> {
            self.seq = self.seq.wrapping_add(1);
            let packet = echo_request(self.ident, self.seq);
            let started = Instant::now();
            self.socket.send_to(&packet, &self.target).ok()?;
            loop {
                let left = timeout.checked_sub(started.elapsed())?;
                self.socket
                    .set_read_timeout(Some(left.max(Duration::from_millis(1))))
                    .ok()?;
                let mut buf = [MaybeUninit::<u8>::uninit(); 1500];
                let (n, _) = self.socket.recv_from(&mut buf).ok()?;
                // SAFETY: recv_from initialized the first `n` bytes.
                let data = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n) };
                if is_reply(data, REPLY_IDENT.then_some(self.ident), self.seq) {
                    return Some(started.elapsed());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_of_a_known_packet() {
        // Echo request, id 1, seq 1, no payload: checksum is 0xf7fd.
        let p = [8u8, 0, 0, 0, 0, 1, 0, 1];
        assert_eq!(checksum(&p), 0xf7fd);
        // A packet with its checksum filled in sums to zero.
        let packet = echo_request(0x1234, 7);
        assert_eq!(checksum(&packet), 0);
        // Odd lengths are padded with a zero byte.
        assert_eq!(checksum(&[0xff]), !0xff00);
    }

    #[test]
    fn recognizes_replies_with_and_without_ip_header() {
        let mut reply = echo_request(1, 42);
        reply[0] = 0; // echo reply
        assert!(is_reply(&reply, None, 42));
        assert!(!is_reply(&reply, None, 43));
        let mut with_ip = vec![0x45u8];
        with_ip.extend_from_slice(&[0; 19]);
        with_ip.extend_from_slice(&reply);
        assert!(is_reply(&with_ip, None, 42));
        // An echo request is not a reply.
        assert!(!is_reply(&echo_request(1, 42), None, 42));
        assert!(!is_reply(&[0, 0], None, 42));
        // Where the system leaves the identifier as sent, a reply to another
        // socket's ping, with the same sequence number, is not ours.
        assert!(is_reply(&reply, Some(1), 42));
        assert!(!is_reply(&reply, Some(2), 42));
    }
}
