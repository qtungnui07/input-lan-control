//! Version comparison and download verification for the self-updater.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Parse `v1.2.3` / `1.2.3`.
pub fn parse_version(s: &str) -> Option<semver::Version> {
    semver::Version::parse(s.trim().trim_start_matches(['v', 'V'])).ok()
}

/// Is `candidate` strictly newer than `current`? Pre-releases are ignored
/// unless the current build is itself a pre-release.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    let (Some(cur), Some(cand)) = (parse_version(current), parse_version(candidate)) else {
        return false;
    };
    if !cand.pre.is_empty() && cur.pre.is_empty() {
        return false;
    }
    cand > cur
}

/// Extract the hash from a `.sha256` file (`<hex>` or `<hex>  file.msi`).
pub fn parse_sha256_file(text: &str) -> Option<[u8; 32]> {
    let token = text.split_whitespace().next()?;
    let bytes = hex::decode(token).ok()?;
    bytes.try_into().ok()
}

pub fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VerifyError {
    #[error("checksum file is malformed")]
    BadChecksumFile,
    #[error("downloaded file does not match its SHA-256 checksum")]
    Mismatch,
    #[error("cannot read downloaded file: {0}")]
    Io(String),
}

/// Verify a downloaded installer against the release's `.sha256` text.
pub fn verify_download(path: &Path, sha256_text: &str) -> Result<(), VerifyError> {
    let expected = parse_sha256_file(sha256_text).ok_or(VerifyError::BadChecksumFile)?;
    let actual = sha256_file(path).map_err(|e| VerifyError::Io(e.to_string()))?;
    if actual == expected {
        Ok(())
    } else {
        Err(VerifyError::Mismatch)
    }
}

/// What the app should say about a peer's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerVersion {
    Same,
    /// Compatible, but the peer runs a newer app — suggest updating here.
    PeerNewer,
    /// Compatible, peer runs an older app.
    PeerOlder,
    /// Different protocol: cannot talk. `peer_newer` says which side to update.
    Incompatible {
        peer_newer: bool,
    },
}

pub fn compare_peer(
    my_protocol: u32,
    my_version: &str,
    peer_protocol: u32,
    peer_version: &str,
) -> PeerVersion {
    let newer = is_newer(my_version, peer_version);
    if peer_protocol != my_protocol {
        return PeerVersion::Incompatible {
            peer_newer: peer_protocol > my_protocol || newer,
        };
    }
    if newer {
        PeerVersion::PeerNewer
    } else if is_newer(peer_version, my_version) {
        PeerVersion::PeerOlder
    } else {
        PeerVersion::Same
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.1.0", "v0.1.1"));
        assert!(is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(
            !is_newer("0.1.0", "0.2.0-beta.1"),
            "stable ignores pre-releases"
        );
        assert!(is_newer("0.2.0-beta.1", "0.2.0-beta.2"));
        assert!(!is_newer("0.1.0", "garbage"));
    }

    #[test]
    fn checksum_file_formats() {
        let hex = "a".repeat(64);
        assert!(parse_sha256_file(&hex).is_some());
        assert!(parse_sha256_file(&format!("{hex}  ShareDesk-0.1.1-x64.msi\n")).is_some());
        assert!(parse_sha256_file("zzzz").is_none());
        assert!(parse_sha256_file("").is_none());
    }

    #[test]
    fn rejects_tampered_download() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ShareDesk.msi");
        std::fs::File::create(&p)
            .unwrap()
            .write_all(b"real installer")
            .unwrap();
        let good = hex::encode(sha256_file(&p).unwrap());
        assert_eq!(
            verify_download(&p, &format!("{good}  ShareDesk.msi")),
            Ok(())
        );

        std::fs::write(&p, b"evil installer").unwrap();
        assert_eq!(verify_download(&p, &good), Err(VerifyError::Mismatch));
        assert_eq!(
            verify_download(&p, "nope"),
            Err(VerifyError::BadChecksumFile)
        );
    }

    #[test]
    fn peer_version_messages() {
        assert_eq!(compare_peer(1, "0.1.0", 1, "0.1.0"), PeerVersion::Same);
        assert_eq!(compare_peer(1, "0.1.0", 1, "0.1.2"), PeerVersion::PeerNewer);
        assert_eq!(compare_peer(1, "0.1.2", 1, "0.1.0"), PeerVersion::PeerOlder);
        assert_eq!(
            compare_peer(1, "0.1.0", 2, "0.2.0"),
            PeerVersion::Incompatible { peer_newer: true }
        );
        assert_eq!(
            compare_peer(2, "0.2.0", 1, "0.1.0"),
            PeerVersion::Incompatible { peer_newer: false }
        );
    }
}
