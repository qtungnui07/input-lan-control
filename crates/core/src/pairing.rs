//! PIN pairing.
//!
//! Device **A** shows a 6-digit PIN, the user types it on device **B**. Both
//! run SPAKE2 with the PIN as password over the (already TLS-encrypted, but
//! not yet authenticated) connection, then exchange key-confirmation tags that
//! bind the TLS certificate fingerprints each side observed. A man in the
//! middle sees different certificates on each leg, so confirmation fails, and
//! SPAKE2 gives an attacker only one online guess per pairing attempt.
//! On success both sides store the other's certificate fingerprint (TOFU).

use hmac::{Hmac, Mac};
use rand::Rng;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

pub const PIN_LEN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Shows the PIN.
    Displayer,
    /// Types the PIN.
    Enterer,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PairError {
    #[error("PIN must be {PIN_LEN} digits")]
    BadPinFormat,
    #[error("key exchange failed")]
    Spake,
    #[error("wrong PIN or connection tampered with")]
    Confirm,
}

/// Generate a random 6-digit PIN.
pub fn generate_pin() -> String {
    format!("{:06}", rand::thread_rng().gen_range(0..1_000_000))
}

pub fn normalize_pin(pin: &str) -> Result<String, PairError> {
    let digits: String = pin.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == PIN_LEN && digits.chars().all(|c| c.is_ascii_digit()) {
        Ok(digits)
    } else {
        Err(PairError::BadPinFormat)
    }
}

/// One side of a pairing exchange.
pub struct Pairing {
    role: Role,
    spake: Option<Spake2<Ed25519Group>>,
    outbound: Vec<u8>,
    /// Fingerprints (displayer, enterer) as observed by this side.
    transcript: Vec<u8>,
    key: Option<Vec<u8>>,
}

impl Pairing {
    /// `displayer_id`/`enterer_id` are device ids; `displayer_fp`/`enterer_fp`
    /// the certificate fingerprints as seen on *this* side of the connection.
    pub fn start(
        role: Role,
        pin: &str,
        displayer_id: &str,
        enterer_id: &str,
        displayer_fp: &str,
        enterer_fp: &str,
    ) -> Result<Self, PairError> {
        let pin = normalize_pin(pin)?;
        let pw = Password::new(pin.as_bytes());
        let id_a = Identity::new(displayer_id.as_bytes());
        let id_b = Identity::new(enterer_id.as_bytes());
        let (spake, outbound) = match role {
            Role::Displayer => Spake2::<Ed25519Group>::start_a(&pw, &id_a, &id_b),
            Role::Enterer => Spake2::<Ed25519Group>::start_b(&pw, &id_a, &id_b),
        };
        let mut transcript = Vec::new();
        transcript.extend_from_slice(displayer_fp.as_bytes());
        transcript.push(0);
        transcript.extend_from_slice(enterer_fp.as_bytes());
        Ok(Self {
            role,
            spake: Some(spake),
            outbound,
            transcript,
            key: None,
        })
    }

    /// The SPAKE2 message to send to the peer.
    pub fn message(&self) -> &[u8] {
        &self.outbound
    }

    /// Process the peer's SPAKE2 message; returns our confirmation tag.
    pub fn receive(&mut self, peer_msg: &[u8]) -> Result<Vec<u8>, PairError> {
        let spake = self.spake.take().ok_or(PairError::Spake)?;
        let key = spake.finish(peer_msg).map_err(|_| PairError::Spake)?;
        self.key = Some(key);
        Ok(self.tag(self.role))
    }

    /// Check the peer's confirmation tag.
    pub fn verify(&self, peer_tag: &[u8]) -> Result<(), PairError> {
        if self.key.is_none() {
            return Err(PairError::Confirm);
        }
        let peer_role = match self.role {
            Role::Displayer => Role::Enterer,
            Role::Enterer => Role::Displayer,
        };
        self.mac(peer_role)
            .verify_slice(peer_tag)
            .map_err(|_| PairError::Confirm)
    }

    fn mac(&self, role: Role) -> Hmac<Sha256> {
        let key = self.key.as_deref().unwrap_or_default();
        let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(b"sharedesk-pair-confirm-v1");
        mac.update(&[match role {
            Role::Displayer => b'A',
            Role::Enterer => b'B',
        }]);
        mac.update(&self.transcript);
        mac
    }

    fn tag(&self, role: Role) -> Vec<u8> {
        self.mac(role).finalize().into_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = (Result<(), PairError>, Result<(), PairError>);

    fn run(pin_a: &str, pin_b: &str, fps_seen_by_b: (&str, &str)) -> Outcome {
        let mut a = Pairing::start(Role::Displayer, pin_a, "dev-a", "dev-b", "fpA", "fpB").unwrap();
        let mut b = Pairing::start(
            Role::Enterer,
            pin_b,
            "dev-a",
            "dev-b",
            fps_seen_by_b.0,
            fps_seen_by_b.1,
        )
        .unwrap();
        let tag_a = a.receive(b.message()).unwrap();
        let tag_b = b.receive(a.message()).unwrap();
        (a.verify(&tag_b), b.verify(&tag_a))
    }

    #[test]
    fn same_pin_pairs() {
        assert_eq!(run("123456", "123456", ("fpA", "fpB")), (Ok(()), Ok(())));
    }

    #[test]
    fn wrong_pin_fails_both_sides() {
        assert_eq!(
            run("123456", "654321", ("fpA", "fpB")),
            (Err(PairError::Confirm), Err(PairError::Confirm))
        );
    }

    #[test]
    fn man_in_the_middle_detected() {
        // B saw a different certificate for A than A really has.
        assert_eq!(
            run("123456", "123456", ("fpMITM", "fpB")),
            (Err(PairError::Confirm), Err(PairError::Confirm))
        );
    }

    #[test]
    fn pin_format() {
        assert_eq!(normalize_pin(" 123 456 "), Ok("123456".into()));
        assert_eq!(normalize_pin("12345"), Err(PairError::BadPinFormat));
        assert_eq!(normalize_pin("12a456"), Err(PairError::BadPinFormat));
        let p = generate_pin();
        assert_eq!(p.len(), 6);
        assert!(normalize_pin(&p).is_ok());
    }
}
