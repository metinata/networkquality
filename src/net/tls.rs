//! TLS settings: the client's, and the key exchange of the built-in server.
//!
//! - ALPN offers only `h2`: the method requires HTTP/2.
//! - Session resumption and 0-RTT are off, so that every foreign probe makes
//!   a full handshake and its timing means the same thing every time.
//! - The key share is X25519, which browsers send and so most servers accept
//!   (see [`provider`]): a TLS 1.3 handshake takes one round trip. A server
//!   that wants another group asks for it with a HelloRetryRequest, which the
//!   timings count as a second round trip.
//! - Certificates are checked with the operating system's verifier (which
//!   also trusts company root certificates), unless `-k` is given.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;

use crate::error::{Error, Result};

/// The *ring* provider, with X25519 as the first key exchange group.
///
/// rustls deprecated *ring* because it lacks post-quantum key exchange,
/// which this tool does not need: the connections carry only test data.
/// *ring* builds everywhere without CMake or NASM, which keeps the tool easy
/// to build and cross-compile.
///
/// A client sends a key share for its first group only. *ring*'s list starts
/// with P-384, but X25519 is the group every browser sends, so most servers
/// take it. Apple's server answers a P-384 share with a HelloRetryRequest, so
/// every handshake took a round trip more, and the TLS time of each foreign
/// probe was two round trips.
#[allow(deprecated)]
pub fn provider() -> Arc<CryptoProvider> {
    use rustls::crypto::ring::kx_group::{SECP256R1, SECP384R1, X25519};
    let mut provider = rustls::crypto::ring::default_provider();
    provider.kx_groups = vec![X25519, SECP256R1, SECP384R1];
    Arc::new(provider)
}

/// The provider of the built-in server (`-S`): X25519 and P-256 only.
///
/// A rustls server does not pick the first group of its list that the client
/// supports, but the one it ranks best, and it ranks P-384 above X25519. With
/// P-384 in its list, it would answer the X25519 share of every client,
/// this one included, with a HelloRetryRequest, which costs every connection
/// a round trip more.
#[allow(deprecated)]
pub fn server_provider() -> Arc<CryptoProvider> {
    use rustls::crypto::ring::kx_group::{SECP256R1, X25519};
    let mut provider = rustls::crypto::ring::default_provider();
    provider.kx_groups = vec![X25519, SECP256R1];
    Arc::new(provider)
}

pub fn client_config(insecure: bool) -> Result<Arc<ClientConfig>> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls {
            host: "-".into(),
            detail: e.to_string(),
        })?;
    let mut config = if insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateCheck(
                provider.signature_verification_algorithms,
            )))
            .with_no_client_auth()
    } else {
        builder
            .with_platform_verifier()
            .map_err(|e| Error::Tls {
                host: "-".into(),
                detail: format!("cannot use the system's certificate store: {e}"),
            })?
            .with_no_client_auth()
    };
    config.alpn_protocols = vec![b"h2".to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    Ok(Arc::new(config))
}

/// `-k`: accept any certificate (for test servers with a self-signed one).
/// The handshake signature is still verified with the presented key, so the
/// timing includes the same work as a normal handshake.
#[derive(Debug)]
struct NoCertificateCheck(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for NoCertificateCheck {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use rustls::NamedGroup;

    use super::*;

    #[test]
    fn the_key_share_is_x25519() {
        let groups: Vec<NamedGroup> = provider().kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(
            groups,
            [
                NamedGroup::X25519,
                NamedGroup::secp256r1,
                NamedGroup::secp384r1
            ]
        );
    }
}
