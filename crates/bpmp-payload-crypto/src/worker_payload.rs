//! S-03: Tenant-DEK AES-256-GCM encryption for remote worker input/output payloads.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use bpmp_domain_core::KeyScope;

use crate::{AES_GCM_NONCE_BYTES, CryptoError, DataKeyResolverPort};

/// Encrypted remote worker payload bound to `(tenant_id, instance_id, task_id)` via AAD.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct EncryptedWorkerPayload {
    pub key_scope: KeyScope,
    pub key_version: String,
    pub key_epoch: u64,
    pub nonce: [u8; AES_GCM_NONCE_BYTES],
    pub ciphertext: Vec<u8>,
}

fn worker_aad(tenant_id: &str, instance_id: &str, task_id: &str) -> Vec<u8> {
    format!("bpmp-worker-v1|{tenant_id}|{instance_id}|{task_id}").into_bytes()
}

/// Encrypts a remote worker input or output payload using the tenant's active DEK.
///
/// # Errors
/// Returns [`CryptoError`] if the tenant DEK cannot be resolved or AEAD encryption fails.
pub fn encrypt_worker_payload<R: DataKeyResolverPort>(
    resolver: &R,
    key_scope: &KeyScope,
    tenant_id: &str,
    instance_id: &str,
    task_id: &str,
    plaintext: &[u8],
) -> Result<EncryptedWorkerPayload, CryptoError> {
    let resolved = resolver.resolve_for_encrypt(key_scope)?;
    let cipher = Aes256Gcm::new_from_slice(resolved.key_bytes.as_slice())
        .map_err(|_| CryptoError::EncryptionFailed)?;
    let nonce_bytes = Aes256Gcm::generate_nonce(&mut OsRng);
    let aad = worker_aad(tenant_id, instance_id, task_id);
    let ciphertext = cipher
        .encrypt(
            &nonce_bytes,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::EncryptionFailed)?;
    let mut nonce = [0_u8; AES_GCM_NONCE_BYTES];
    nonce.copy_from_slice(nonce_bytes.as_slice());
    Ok(EncryptedWorkerPayload {
        key_scope: resolved.key_scope,
        key_version: resolved.key_version,
        key_epoch: resolved.key_epoch,
        nonce,
        ciphertext,
    })
}

/// Decrypts a remote worker payload and verifies tenant/instance/task AAD binding.
///
/// # Errors
/// Returns [`CryptoError`] if key resolution fails, ciphertext is tampered, or AAD mismatches.
pub fn decrypt_worker_payload<R: DataKeyResolverPort>(
    resolver: &R,
    tenant_id: &str,
    instance_id: &str,
    task_id: &str,
    encrypted: &EncryptedWorkerPayload,
) -> Result<Vec<u8>, CryptoError> {
    let resolved = resolver.resolve_for_decrypt(
        &encrypted.key_scope,
        &encrypted.key_version,
        encrypted.key_epoch,
    )?;
    let cipher = Aes256Gcm::new_from_slice(resolved.key_bytes.as_slice())
        .map_err(|_| CryptoError::DecryptionFailed)?;
    let nonce = Nonce::from_slice(&encrypted.nonce);
    let aad = worker_aad(tenant_id, instance_id, task_id);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &encrypted.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::DecryptionFailed)
}
