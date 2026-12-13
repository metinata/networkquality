//! How much of an upload has reached the server.
//!
//! An upload body is counted when HTTP/2 takes a chunk of it. That can be
//! long before the chunk leaves the computer: HTTP/2, TLS and the operating
//! system each hold some data back. A load connection that has just opened
//! fills those buffers at once, and the test opens one every interval, so
//! counting there overstates the upload speed. It overstates it most on slow
//! lines, the ones that need the advice most. The operating system knows how
//! many bytes the server has acknowledged, and an upload is measured with
//! that where it can be read: on Linux and on Windows.

use socket2::Socket;

/// Reads how many bytes the server has acknowledged on one TCP connection.
///
/// It holds its own handle to the socket, so a reading can never land on
/// another socket that reuses the number after the connection has closed.
/// The socket stays open until the meter is dropped as well.
pub struct AckMeter {
    socket: Socket,
    /// The reading when the meter was made: Linux counts the SYN as a byte.
    base: u64,
    last: u64,
}

impl AckMeter {
    /// None where the operating system does not report acknowledged bytes.
    pub fn new(tcp: &tokio::net::TcpStream) -> Option<AckMeter> {
        let socket = socket2::SockRef::from(tcp).try_clone().ok()?;
        let base = bytes_acked(&socket)?;
        Some(AckMeter {
            socket,
            base,
            last: base,
        })
    }

    /// Bytes acknowledged so far, including the few that TLS and HTTP/2
    /// add (about 0.2%). If a reading fails, the last one is kept.
    pub fn acked(&mut self) -> u64 {
        if let Some(n) = bytes_acked(&self.socket) {
            self.last = self.last.max(n);
        }
        self.last - self.base
    }
}

/// `tcpi_bytes_acked` of `struct tcp_info` (Linux 4.1 and later).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn bytes_acked(socket: &Socket) -> Option<u64> {
    use std::os::fd::AsRawFd;

    // tcpi_bytes_acked is the u64 at byte 120, after 8 single bytes, 24
    // u32 fields and two u64 pacing rates.
    const INDEX: usize = 120 / 8;
    let mut info = [0u64; 32];
    let mut len = size_of_val(&info) as libc::socklen_t;
    // SAFETY: `info` is valid for writes of `len` bytes, and the kernel
    // writes at most `len` bytes and stores the length it wrote.
    let r = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            info.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (r == 0 && len as usize >= (INDEX + 1) * 8).then_some(info[INDEX])
}

/// From `SIO_TCP_INFO` (Windows 10 1703 and later): bytes sent, minus those
/// not yet acknowledged and those sent again. Microsoft does not document
/// whether `BytesOut` counts retransmissions. If it does not, subtracting
/// them reads low by the retransmitted bytes, usually under 1%.
///
/// `BytesOut` also counts the data of zero-window probes that the receiver
/// drops: up to one segment each. That reads high only while the server
/// stops reading, which a test server does not do.
#[cfg(windows)]
fn bytes_acked(socket: &Socket) -> Option<u64> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SIO_TCP_INFO, SOCKET, TCP_INFO_v0, WSAIoctl};

    let version: u32 = 0;
    let mut info = TCP_INFO_v0::default();
    let mut returned = 0u32;
    // SAFETY: the input and output buffers are valid for the sizes given,
    // and without an OVERLAPPED the call completes before it returns.
    let r = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as SOCKET,
            SIO_TCP_INFO,
            (&raw const version).cast(),
            size_of::<u32>() as u32,
            (&raw mut info).cast(),
            size_of::<TCP_INFO_v0>() as u32,
            &mut returned,
            std::ptr::null_mut(),
            None,
        )
    };
    (r == 0).then(|| {
        let pending = u64::from(info.BytesInFlight) + u64::from(info.BytesRetrans);
        info.BytesOut.saturating_sub(pending)
    })
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
fn bytes_acked(_: &Socket) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test(flavor = "multi_thread")]
    async fn counts_what_the_peer_has_received() {
        const SENT: usize = 3 * 1024 * 1024;
        // A receive window that never closes: on loopback a zero-window
        // probe carries a 64 KB segment, which Windows counts as sent.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(8 * 1024 * 1024).unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(1).unwrap();
        let addr = listener.local_addr().unwrap();
        let reader = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; SENT];
            s.read_exact(&mut buf).await.unwrap();
            buf.len()
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        let Some(mut meter) = AckMeter::new(&client) else {
            #[cfg(any(target_os = "linux", target_os = "android", windows))]
            panic!("this system reports acknowledged bytes");
            #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
            return;
        };
        assert_eq!(meter.acked(), 0);
        // In TLS-record-sized writes, as an upload connection makes them.
        for chunk in vec![7u8; SENT].chunks(16 * 1024) {
            client.write_all(chunk).await.unwrap();
        }
        assert_eq!(reader.await.unwrap(), SENT);
        // The last acknowledgements may still be on their way.
        for _ in 0..100 {
            if meter.acked() >= SENT as u64 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Windows adds 40 bytes, apparently a header.
        let acked = meter.acked();
        assert!((SENT as u64..=SENT as u64 + 64).contains(&acked), "{acked}");
    }
}
