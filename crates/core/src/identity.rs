//! Device identity: a self-signed TLS certificate whose SHA-256 fingerprint
//! is pinned by peers at pairing time.

use crate::config::{write_atomic, Paths};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

pub struct Identity {
    pub cert: CertificateDer<'static>,
    key: Vec<u8>,
    pub fingerprint: String,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self {
            cert: self.cert.clone(),
            key: self.key.clone(),
            fingerprint: self.fingerprint.clone(),
        }
    }
}

impl Identity {
    pub fn generate() -> anyhow::Result<Self> {
        let ck = rcgen::generate_simple_self_signed(vec!["sharedesk".to_string()])?;
        let cert = CertificateDer::from(ck.cert.der().to_vec());
        let key = ck.key_pair.serialize_der();
        Ok(Self::from_parts(cert, key))
    }

    fn from_parts(cert: CertificateDer<'static>, key: Vec<u8>) -> Self {
        let fingerprint = fingerprint(&cert);
        Self {
            cert,
            key,
            fingerprint,
        }
    }

    /// Load `identity.crt`/`identity.key` from the config folder, creating
    /// them on first run.
    pub fn load_or_create(paths: &Paths) -> anyhow::Result<Self> {
        let crt = paths.config_dir.join("identity.crt");
        let key = paths.config_dir.join("identity.key");
        if let (Ok(c), Ok(k)) = (std::fs::read(&crt), std::fs::read(&key)) {
            return Ok(Self::from_parts(CertificateDer::from(c), k));
        }
        let id = Self::generate()?;
        write_atomic(&crt, &id.cert)?;
        write_atomic(&key, &id.key)?;
        Ok(id)
    }

    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()))
    }
}

/// Hex SHA-256 of a DER certificate.
pub fn fingerprint(cert: &[u8]) -> String {
    hex::encode(Sha256::digest(cert))
}

/// Short human form, e.g. `3F9A-1C22`, shown in the device list.
pub fn short_fingerprint(fp: &str) -> String {
    let up = fp.to_ascii_uppercase();
    if up.len() < 8 {
        return up;
    }
    format!("{}-{}", &up[..4], &up[4..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_persists() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let a = Identity::load_or_create(&paths).unwrap();
        let b = Identity::load_or_create(&paths).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_eq!(a.fingerprint.len(), 64);
        assert_eq!(short_fingerprint("3f9a1c22ff"), "3F9A-1C22");
    }
}
