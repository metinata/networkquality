//! Request bodies: an empty one for GETs and the endless upload body.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty};
use hyper::body::{Body, Frame, SizeHint};

/// The one request body type, so that a load connection can carry both its
/// upload and the GET probes multiplexed on it.
pub type ReqBody = BoxBody<Bytes, Infallible>;

pub fn empty() -> ReqBody {
    Empty::<Bytes>::new().boxed()
}

/// Size of one chunk of the upload body.
pub const UPLOAD_CHUNK: usize = 16 * 1024;

/// An endless upload body. It counts every chunk it hands to HTTP/2; with
/// flow control that is at most one window ahead of what the network has
/// carried, which is negligible over a measurement interval.
pub struct UploadBody {
    chunk: Bytes,
    sent: Arc<AtomicU64>,
}

impl UploadBody {
    pub fn new(chunk: Bytes, sent: Arc<AtomicU64>) -> UploadBody {
        UploadBody { chunk, sent }
    }
}

impl Body for UploadBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.sent
            .fetch_add(self.chunk.len() as u64, Ordering::Relaxed);
        Poll::Ready(Some(Ok(Frame::data(self.chunk.clone()))))
    }

    fn is_end_stream(&self) -> bool {
        false
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

/// Bytes that do not compress, so no middlebox can shrink the upload.
pub fn random_bytes(len: usize, seed: u64) -> Bytes {
    // xorshift64*: fast and good enough for filler data.
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        out.extend_from_slice(&state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(len);
    Bytes::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_bytes_have_the_requested_length_and_vary() {
        let b = random_bytes(1000, 42);
        assert_eq!(b.len(), 1000);
        assert_ne!(b[..8], b[8..16]);
        assert_ne!(random_bytes(64, 1), random_bytes(64, 2));
        assert_eq!(random_bytes(64, 7), random_bytes(64, 7));
    }

    #[tokio::test]
    async fn upload_body_never_ends_and_counts_what_it_yields() {
        let sent = Arc::new(AtomicU64::new(0));
        let mut body = UploadBody::new(random_bytes(1024, 3), sent.clone());
        assert!(!body.is_end_stream());
        for _ in 0..5 {
            let frame = body.frame().await.unwrap().unwrap();
            assert_eq!(frame.data_ref().unwrap().len(), 1024);
        }
        assert_eq!(sent.load(Ordering::Relaxed), 5 * 1024);
    }
}
