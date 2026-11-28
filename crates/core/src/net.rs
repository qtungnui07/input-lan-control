//! QUIC endpoint setup.
//!
//! Every device has a self-signed certificate. TLS 1.3 runs with mutual
//! authentication: both sides present their certificate and prove possession
//! of the private key (handshake signatures are verified normally), but no CA
//! chain is checked. Instead the engine compares the peer's certificate
//! fingerprint with the one pinned at pairing time.

use crate::identity::{fingerprint, Identity};
use crate::proto::ALPN;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// SNI used for every connection (certificates are not name-checked).
pub const SERVER_NAME: &str = "sharedesk";

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Accepts any certificate but still verifies handshake signatures.
#[derive(Debug)]
struct PinLater(Arc<CryptoProvider>);

impl PinLater {
    fn tls12(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn tls13(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

impl ServerCertVerifier for PinLater {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for PinLater {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(2)));
    t.max_idle_timeout(Some(
        quinn::IdleTimeout::try_from(Duration::from_secs(8)).expect("valid timeout"),
    ));
    // Enough streams for parallel file pulls.
    t.max_concurrent_uni_streams(256u32.into());
    t.stream_receive_window((8u32 << 20).into());
    t.receive_window((32u32 << 20).into());
    t.send_window(32 << 20);
    Arc::new(t)
}

/// Create a QUIC endpoint that both listens on `bind` and dials out.
pub fn endpoint(identity: &Identity, bind: SocketAddr) -> anyhow::Result<quinn::Endpoint> {
    let prov = provider();
    let verifier = Arc::new(PinLater(prov.clone()));

    let mut server_tls = rustls::ServerConfig::builder_with_provider(prov.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier.clone())
        .with_single_cert(vec![identity.cert.clone()], identity.private_key())?;
    server_tls.alpn_protocols = vec![ALPN.to_vec()];
    let server_quic = quinn::crypto::rustls::QuicServerConfig::try_from(server_tls)?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(server_quic));
    server.transport_config(transport());

    let mut client_tls = rustls::ClientConfig::builder_with_provider(prov)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![identity.cert.clone()], identity.private_key())?;
    client_tls.alpn_protocols = vec![ALPN.to_vec()];
    let client_quic = quinn::crypto::rustls::QuicClientConfig::try_from(client_tls)?;
    let mut client = quinn::ClientConfig::new(Arc::new(client_quic));
    client.transport_config(transport());

    let mut ep = quinn::Endpoint::server(server, bind)?;
    ep.set_default_client_config(client);
    Ok(ep)
}

/// Fingerprint of the certificate the peer presented on this connection.
pub fn peer_fingerprint(conn: &quinn::Connection) -> Option<String> {
    let any = conn.peer_identity()?;
    let certs = any.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    certs.first().map(|c| fingerprint(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mutual_tls_exposes_both_fingerprints() {
        let a_id = Identity::generate().unwrap();
        let b_id = Identity::generate().unwrap();
        let a = endpoint(&a_id, "127.0.0.1:0".parse().unwrap()).unwrap();
        let b = endpoint(&b_id, "127.0.0.1:0".parse().unwrap()).unwrap();
        let a_addr = a.local_addr().unwrap();

        let accept = tokio::spawn(async move {
            let conn = a.accept().await.unwrap().await.unwrap();
            let fp = peer_fingerprint(&conn).unwrap();
            let (mut s, mut r) = conn.accept_bi().await.unwrap();
            let got = r.read_to_end(16).await.unwrap();
            s.write_all(b"pong").await.unwrap();
            s.finish().unwrap();
            let _ = s.stopped().await;
            (fp, got)
        });
        let conn = b.connect(a_addr, SERVER_NAME).unwrap().await.unwrap();
        assert_eq!(peer_fingerprint(&conn).unwrap(), a_id.fingerprint);
        let (mut s, mut r) = conn.open_bi().await.unwrap();
        s.write_all(b"ping").await.unwrap();
        s.finish().unwrap();
        assert_eq!(r.read_to_end(16).await.unwrap(), b"pong");
        let (fp_seen_by_a, got) = accept.await.unwrap();
        assert_eq!(fp_seen_by_a, b_id.fingerprint);
        assert_eq!(got, b"ping");
    }
}
