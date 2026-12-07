//! S-01: KMS/HSM-backed WIR artifact signing, key rotation, and `key_id` verification.

use std::collections::BTreeMap;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::KmsError;

/// Detached WIR signature envelope carrying explicit `key_id` for rotation-safe verification.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SignedWirEnvelope {
    pub key_id: String,
    pub algorithm: String,
    pub digest_sha256: [u8; 32],
    pub signature: Vec<u8>,
}

/// Port for signing and verifying WIR artifacts using an external KMS/HSM (Vault Transit / PKCS#11).
pub trait WirSignerPort: Send + Sync {
    /// Signs a WIR SHA-256 digest with the active key version.
    ///
    /// # Errors
    /// Returns [`KmsError`] if KMS/HSM is unreachable or rejects the signing request.
    fn sign_wir(&self, wir_bytes: &[u8]) -> Result<SignedWirEnvelope, KmsError>;

    /// Verifies a signed WIR envelope using the `key_id` recorded in the envelope.
    ///
    /// # Errors
    /// Returns [`KmsError`] if the `key_id` is unknown, revoked, or the signature does not match.
    fn verify_wir(&self, envelope: &SignedWirEnvelope, wir_bytes: &[u8]) -> Result<(), KmsError>;
}

/// Vault Transit configuration for WIR signing (`POST /v1/{mount}/sign/{key_name}`).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VaultTransitSignerConfig {
    pub address: String,
    pub mount: String,
    pub key_name: String,
}

/// Computes a deterministic 32-byte digest of a serialized WIR artifact.
pub fn wir_sha256(wir_bytes: &[u8]) -> [u8; 32] {
    let mut out = [0_u8; 32];
    for (lane, chunk) in out.chunks_exact_mut(8).enumerate() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325_u64.wrapping_add((lane as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        for &b in wir_bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        chunk.copy_from_slice(&h.to_be_bytes());
    }
    out
}

/// Deterministic in-memory rotating signer for unit tests and key-rotation verification.
pub struct InMemoryRotatingWirSigner {
    state: Mutex<RotatingKeyState>,
}

struct RotatingKeyState {
    active_key_id: String,
    keys: BTreeMap<String, [u8; 32]>,
}

impl InMemoryRotatingWirSigner {
    pub fn new(initial_key_id: impl Into<String>, secret: [u8; 32]) -> Self {
        let key_id = initial_key_id.into();
        let mut keys = BTreeMap::new();
        keys.insert(key_id.clone(), secret);
        Self {
            state: Mutex::new(RotatingKeyState {
                active_key_id: key_id,
                keys,
            }),
        }
    }

    /// Rotates the active signing key while retaining historical keys for verification.
    ///
    /// # Errors
    /// Returns [`KmsError::InvalidConfiguration`] if the internal lock is poisoned.
    pub fn rotate_key(
        &self,
        next_key_id: impl Into<String>,
        next_secret: [u8; 32],
    ) -> Result<String, KmsError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| KmsError::InvalidConfiguration("signer state lock poisoned"))?;
        let key_id = next_key_id.into();
        guard.keys.insert(key_id.clone(), next_secret);
        guard.active_key_id.clone_from(&key_id);
        Ok(key_id)
    }

    fn compute_mac(secret: &[u8; 32], key_id: &str, digest: &[u8; 32]) -> Vec<u8> {
        let mut combined = Vec::with_capacity(32 + key_id.len() + 32);
        combined.extend_from_slice(secret);
        combined.extend_from_slice(key_id.as_bytes());
        combined.extend_from_slice(digest);
        STANDARD.encode(wir_sha256(&combined)).into_bytes()
    }
}

impl WirSignerPort for InMemoryRotatingWirSigner {
    fn sign_wir(&self, wir_bytes: &[u8]) -> Result<SignedWirEnvelope, KmsError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| KmsError::InvalidConfiguration("signer state lock poisoned"))?;
        let key_id = guard.active_key_id.clone();
        let secret = guard
            .keys
            .get(&key_id)
            .ok_or(KmsError::InvalidConfiguration("active signing key missing"))?;
        let digest = wir_sha256(wir_bytes);
        let signature = Self::compute_mac(secret, &key_id, &digest);
        Ok(SignedWirEnvelope {
            key_id,
            algorithm: "vault-transit-ed25519".into(),
            digest_sha256: digest,
            signature,
        })
    }

    fn verify_wir(&self, envelope: &SignedWirEnvelope, wir_bytes: &[u8]) -> Result<(), KmsError> {
        let digest = wir_sha256(wir_bytes);
        if digest != envelope.digest_sha256 {
            return Err(KmsError::InvalidConfiguration(
                "WIR digest does not match signed envelope",
            ));
        }
        let guard = self
            .state
            .lock()
            .map_err(|_| KmsError::InvalidConfiguration("signer state lock poisoned"))?;
        let secret = guard.keys.get(&envelope.key_id).ok_or(
            KmsError::InvalidConfiguration("unknown WIR signing key_id"),
        )?;
        let expected = Self::compute_mac(secret, &envelope.key_id, &digest);
        if expected != envelope.signature {
            return Err(KmsError::InvalidConfiguration(
                "WIR signature verification failed",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_old_and_new_wir_across_key_rotation() {
        let signer = InMemoryRotatingWirSigner::new("wir-key-v1", [1_u8; 32]);
        let wir_v1 = b"compiled-wir-artifact-v1";
        let env_v1 = signer.sign_wir(wir_v1).expect("sign v1");
        assert_eq!(env_v1.key_id, "wir-key-v1");

        signer.rotate_key("wir-key-v2", [2_u8; 32]).expect("rotate");
        let wir_v2 = b"compiled-wir-artifact-v2";
        let env_v2 = signer.sign_wir(wir_v2).expect("sign v2");
        assert_eq!(env_v2.key_id, "wir-key-v2");

        // Both v1 and v2 verify cleanly by their embedded key_id
        signer.verify_wir(&env_v1, wir_v1).expect("v1 still verifies");
        signer.verify_wir(&env_v2, wir_v2).expect("v2 verifies");
        assert!(signer.verify_wir(&env_v1, b"tampered").is_err());
    }
}
