use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::TryStreamExt;
use rand::{TryRng, rngs::SysRng};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

mod backend;
#[cfg(test)]
mod tests;

const SECRET_FORMAT_PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;
type Key = [u8; 32];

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
    let key = load_or_create_master_key_cached(true).await?;
    let cipher = Aes256Gcm::new(&key.into());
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
    Ok(Some(format!(
        "{SECRET_FORMAT_PREFIX}{}",
        BASE64_STANDARD.encode(payload)
    )))
}

pub(crate) async fn load_secret(secret_ref: Option<&str>) -> Result<Option<String>> {
    let Some(stored) = secret_ref.filter(|item| !item.trim().is_empty()) else {
        return Ok(None);
    };
    let key = load_or_create_master_key_cached(false).await?;
    Ok(Some(decrypt_secret_with_key(stored, &key)?))
}

fn decrypt_secret_with_key(stored: &str, key: &Key) -> Result<String> {
    let encoded = stored
        .strip_prefix(SECRET_FORMAT_PREFIX)
        .ok_or_else(|| anyhow!("unsupported secret format"))?;
    let payload = BASE64_STANDARD
        .decode(encoded)
        .map_err(|_| anyhow!("invalid encrypted secret"))?;
    let (nonce, ciphertext) = payload
        .split_at_checked(NONCE_LEN)
        .ok_or_else(|| anyhow!("invalid encrypted secret length"))?;
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Nonce::try_from(nonce).map_err(|_| anyhow!("invalid nonce"))?;
    let plaintext = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| anyhow!("cannot decrypt secret"))?;
    String::from_utf8(plaintext).map_err(|_| anyhow!("invalid secret text"))
}

#[derive(Default)]
struct KeyCache {
    key: OnceLock<Key>,
    initialization: Mutex<()>,
}

impl KeyCache {
    fn initialize(
        &self,
        load: impl FnOnce() -> Result<Key, MasterKeyError>,
    ) -> Result<Key, MasterKeyError> {
        let _guard = self
            .initialization
            .lock()
            .map_err(|_| MasterKeyError::new("cache", KeyIssue::Unavailable))?;
        if let Some(key) = self.key.get() {
            return Ok(*key);
        }
        let key = load()?;
        Ok(*self.key.get_or_init(|| key))
    }
}

#[cfg(test)]
tokio::task_local! {
    static TEST_KEYRING: (Arc<KeyCache>, Arc<keyring_core::Entry>);
}

#[cfg(test)]
pub(crate) async fn with_test_keyring<Output>(
    entry: Arc<keyring_core::Entry>,
    operation: impl Future<Output = Output>,
) -> Output {
    TEST_KEYRING.scope((Arc::default(), entry), operation).await
}

#[cfg(test)]
pub(crate) fn mock_entry() -> Arc<keyring_core::Entry> {
    use keyring_core::api::CredentialStoreApi;
    Arc::new(
        keyring_core::mock::Store::new()
            .unwrap()
            .build("test", "master", None)
            .unwrap(),
    )
}

async fn load_or_create_master_key_cached(create: bool) -> Result<Key, MasterKeyError> {
    #[cfg(not(test))]
    static CACHE: std::sync::LazyLock<Arc<KeyCache>> = std::sync::LazyLock::new(Arc::default);
    #[cfg(not(test))]
    let cache = CACHE.clone();
    #[cfg(test)]
    let Ok((cache, entry)) = TEST_KEYRING.try_with(Clone::clone) else {
        return Ok(std::array::from_fn(|index| index as u8));
    };
    if let Some(key) = cache.key.get() {
        return Ok(*key);
    }
    let database = super::db_path();
    tokio::task::spawn_blocking(move || {
        cache.initialize(|| {
            let path = database.with_file_name("keys").join("master.key");
            #[cfg(not(test))]
            let open = backend::open;
            #[cfg(test)]
            let open = || Ok(Some(entry));
            load_or_create_master_key(&database, &path, create, open)
        })
    })
    .await
    .map_err(|_| MasterKeyError::new("cache", KeyIssue::Unavailable))?
}

fn load_or_create_master_key(
    database: &Path,
    path: &Path,
    create: bool,
    open: impl FnOnce() -> Result<Option<Arc<keyring_core::Entry>>, MasterKeyError>,
) -> Result<Key, MasterKeyError> {
    let file_key = backend::read_file(path)?;
    let entry = if file_key.is_none() { open()? } else { None };
    let (backend, key) = match entry.as_deref() {
        Some(entry) => ("keyring", backend::read_entry(entry)?),
        None => ("file", file_key),
    };
    let failure = |issue| MasterKeyError::new(backend, issue);
    if key.is_none() && !create {
        return Err(failure(KeyIssue::Missing));
    }
    tokio::runtime::Handle::current()
        .block_on(verify_history(database, key.as_ref()))
        .map_err(failure)?;
    if let Some(key) = key {
        return Ok(key);
    }
    let mut key = [0; 32];
    SysRng
        .try_fill_bytes(&mut key)
        .map_err(|_| failure(KeyIssue::Unavailable))?;
    match entry {
        Some(entry) => backend::create_entry(&entry, &key)?,
        None => backend::create_file(path, &key)?,
    }
    Ok(key)
}

async fn verify_history(database: &Path, key: Option<&Key>) -> Result<(), KeyIssue> {
    let options = SqliteConnectOptions::new()
        .filename(database)
        .read_only(true);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(|_| KeyIssue::History)?;
    let mut records = sqlx::query_scalar::<_, String>(
        "SELECT password_ref FROM device_credentials WHERE password_ref <> ''
         UNION ALL SELECT enable_password_ref FROM device_credentials WHERE enable_password_ref <> ''
         UNION ALL SELECT snapshot FROM workflow_plans WHERE snapshot IS NOT NULL",
    ).fetch(&mut connection);
    while let Some(stored) = records.try_next().await.map_err(|_| KeyIssue::History)? {
        let key = key.ok_or(KeyIssue::Missing)?;
        decrypt_secret_with_key(&stored, key).map_err(|_| KeyIssue::Mismatch)?;
    }
    Ok(())
}
