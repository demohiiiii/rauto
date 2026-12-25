use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rand::{TryRng, rngs::SysRng};

mod backend;
mod master_key;
pub(super) use master_key::validate_restored_key;
use master_key::{Access, master_key};
#[cfg(test)]
pub(crate) use master_key::{forget_test_cache, mock_entry, with_test_keyring};
#[cfg(all(test, feature = "server"))]
pub(crate) fn mock_locked_keyring() -> keyring_core::Error {
    #[cfg(target_os = "macos")]
    return apple_native_keyring_store::keychain::decode_error(
        security_framework::base::Error::from_code(-25308),
    );
    #[cfg(not(target_os = "macos"))]
    keyring_core::Error::NoStorageAccess("private-system-error".into())
}

#[cfg(test)]
mod tests;

const SECRET_FORMAT_PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
type Key = [u8; KEY_LEN];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KeyIssue {
    #[error("missing")]
    Missing,
    #[error("access_denied")]
    Denied,
    #[error("unavailable")]
    Unavailable,
    #[error("invalid_key")]
    Invalid,
    #[error("history_mismatch")]
    Mismatch,
    #[error("backend_conflict")]
    Conflict,
    #[error("history_unavailable")]
    History,
    #[error("write_failed")]
    Write,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "Cannot access the master key ({issue}); restore access to the original key store and retry"
)]
pub(crate) struct MasterKeyError {
    pub backend: &'static str,
    pub issue: KeyIssue,
    pub os_status: Option<i32>,
}

impl MasterKeyError {
    fn new(backend: &'static str, issue: KeyIssue) -> Self {
        Self {
            backend,
            issue,
            os_status: None,
        }
    }

    #[cfg(feature = "server")]
    pub fn retryable(&self) -> bool {
        matches!(
            self.issue,
            KeyIssue::Unavailable | KeyIssue::History | KeyIssue::Write
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EncryptError {
    #[error(transparent)]
    Key(#[from] MasterKeyError),
    #[error("Cannot encrypt secret")]
    Encryption,
}

pub(crate) async fn store_secret(value: Option<&str>) -> Result<Option<String>, EncryptError> {
    let Some(value) = value.filter(|item| !item.trim().is_empty()) else {
        return Ok(None);
    };
    let key = master_key(Access::Write).await?;
    encrypt_with_key(value, &key).map(Some)
}

fn encrypt_with_key(value: &str, key: &Key) -> Result<String, EncryptError> {
    let cipher = Aes256Gcm::new(key.into());
    let mut nonce = [0_u8; NONCE_LEN];
    SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| EncryptError::Encryption)?;
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), value.as_bytes())
        .map_err(|_| EncryptError::Encryption)?;
    let mut payload = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    payload.extend_from_slice(&nonce);
    payload.extend_from_slice(&ciphertext);
    Ok(format!(
        "{SECRET_FORMAT_PREFIX}{}",
        BASE64_STANDARD.encode(payload)
    ))
}

pub(crate) async fn load_secret(secret_ref: Option<&str>) -> Result<Option<String>> {
    let Some(stored) = secret_ref.filter(|item| !item.trim().is_empty()) else {
        return Ok(None);
    };
    let key = master_key(Access::Read).await?;
    Ok(Some(decrypt_secret_with_key(stored, &key)?))
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DecryptError {
    #[error("unsupported secret format")]
    UnsupportedFormat,
    #[error("cannot decrypt secret")]
    Unreadable,
}

fn decrypt_secret_with_key(stored: &str, key: &Key) -> Result<String, DecryptError> {
    let encoded = stored
        .strip_prefix(SECRET_FORMAT_PREFIX)
        .ok_or(DecryptError::UnsupportedFormat)?;
    let payload = BASE64_STANDARD
        .decode(encoded)
        .map_err(|_| DecryptError::Unreadable)?;
    let (nonce, ciphertext) = payload
        .split_at_checked(NONCE_LEN)
        .ok_or(DecryptError::Unreadable)?;
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Nonce::try_from(nonce).map_err(|_| DecryptError::Unreadable)?;
    let plaintext = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| DecryptError::Unreadable)?;
    String::from_utf8(plaintext).map_err(|_| DecryptError::Unreadable)
}
