use super::{
    KEY_LEN, Key, KeyIssue, MasterKeyError, backend, decrypt_secret_with_key, encrypt_with_key,
};
use crate::infrastructure::db;
use futures_util::TryStreamExt;
use keyring_core::Entry;
use rand::{TryRng, rngs::SysRng};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::OnceCell;

const VERIFICATION_TEXT: &str = "rauto/master-key-verification/v1";
type KeyResult<Value> = Result<Value, MasterKeyError>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Write,
}

#[cfg(not(test))]
static CACHE: OnceCell<Key> = OnceCell::const_new();

#[cfg(test)]
type TestStore = (Arc<OnceCell<Key>>, Arc<Entry>);

#[cfg(test)]
tokio::task_local! {
    static TEST_KEYRING: TestStore;
}

#[cfg(test)]
static TEST_CACHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, Arc<OnceCell<Key>>>>,
> = std::sync::LazyLock::new(Default::default);

#[cfg(test)]
pub(crate) fn forget_test_cache(path: &Path) {
    TEST_CACHES.lock().unwrap().remove(path);
}

#[cfg(test)]
pub(crate) async fn with_test_keyring<Output>(
    entry: Arc<Entry>,
    operation: impl Future<Output = Output>,
) -> Output {
    TEST_KEYRING.scope((Arc::default(), entry), operation).await
}

#[cfg(test)]
pub(crate) fn mock_entry() -> Arc<Entry> {
    use keyring_core::api::CredentialStoreApi;
    Arc::new(
        keyring_core::mock::Store::new()
            .unwrap()
            .build("test", "master", None)
            .unwrap(),
    )
}

pub(super) async fn master_key(access: Access) -> KeyResult<Key> {
    #[cfg(not(test))]
    let cache = &CACHE;
    #[cfg(test)]
    let (cache, entry) = TEST_KEYRING
        .try_with(|(cache, entry)| (cache.clone(), Some(entry.clone())))
        .unwrap_or_else(|_| {
            let cache = TEST_CACHES
                .lock()
                .unwrap()
                .entry(db::db_path())
                .or_default()
                .clone();
            (cache, None)
        });
    cache
        .get_or_try_init(|| {
            #[cfg(not(test))]
            let open = backend::open;
            #[cfg(test)]
            let open = || Ok(entry);
            initialize(db::db_path(), access, open)
        })
        .await
        .copied()
}

async fn blocking<Value: Send + 'static>(
    operation: impl FnOnce() -> KeyResult<Value> + Send + 'static,
) -> KeyResult<Value> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| MasterKeyError::new("cache", KeyIssue::Unavailable))?
}

fn history_error(_: sqlx::Error) -> MasterKeyError {
    MasterKeyError::new("sqlite", KeyIssue::History)
}

enum Evidence {
    Empty,
    Verified,
    Partial,
    Mismatch,
}

async fn verification_marker(connection: &mut SqliteConnection) -> KeyResult<Option<String>> {
    sqlx::query_scalar("SELECT ciphertext FROM master_key_verification WHERE singleton = 1")
        .fetch_optional(connection)
        .await
        .map_err(history_error)
}

pub(crate) async fn validate_restored_key(
    connection: &mut SqliteConnection,
    database: &Path,
) -> KeyResult<()> {
    let path = database.with_file_name("keys").join("master.key");
    let Some(key) = backend::read_file(&path)? else {
        return Ok(());
    };
    let marker = verification_marker(connection).await?;
    match evidence(connection, marker.as_deref(), Some(&key)).await? {
        Evidence::Mismatch => Err(MasterKeyError::new("file", KeyIssue::Mismatch)),
        Evidence::Empty | Evidence::Verified | Evidence::Partial => Ok(()),
    }
}

async fn evidence(
    connection: &mut SqliteConnection,
    marker: Option<&str>,
    key: Option<&Key>,
) -> KeyResult<Evidence> {
    if let Some(marker) = marker {
        return Ok(
            if key.is_some_and(|key| {
                decrypt_secret_with_key(marker, key).is_ok_and(|text| text == VERIFICATION_TEXT)
            }) {
                Evidence::Verified
            } else {
                Evidence::Mismatch
            },
        );
    }
    let mut records = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT CAST(password_ref AS BLOB) FROM device_credentials WHERE password_ref <> ''
         UNION ALL SELECT CAST(enable_password_ref AS BLOB) FROM device_credentials WHERE enable_password_ref <> ''
         UNION ALL SELECT CAST(snapshot AS BLOB) FROM workflow_plans WHERE snapshot IS NOT NULL",
    ).fetch(connection);
    let mut valid = false;
    let mut invalid = false;
    while let Some(stored) = records.try_next().await.map_err(history_error)? {
        let Some(key) = key else {
            return Ok(Evidence::Mismatch);
        };
        if std::str::from_utf8(&stored).is_ok_and(|text| decrypt_secret_with_key(text, key).is_ok())
        {
            valid = true;
        } else {
            invalid = true;
        }
        if valid && invalid {
            return Ok(Evidence::Partial);
        }
    }
    Ok(match (valid, invalid) {
        (true, _) => Evidence::Verified,
        (false, true) => Evidence::Mismatch,
        (false, false) => Evidence::Empty,
    })
}

pub(super) async fn initialize(
    database: PathBuf,
    access: Access,
    open: impl FnOnce() -> KeyResult<Option<Arc<Entry>>> + Send + 'static,
) -> KeyResult<Key> {
    let path = database.with_file_name("keys").join("master.key");
    let lock_path = database.with_file_name("master-key.lock");
    let (lock, file) = blocking(move || {
        let lock = backend::lock(&lock_path)?;
        Ok((lock, backend::read_file(&path)))
    })
    .await?;
    let options = SqliteConnectOptions::new().filename(&database);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(history_error)?;
    let marker = verification_marker(&mut connection).await?;
    let file_key = file.as_ref().ok().copied().flatten();
    let file_evidence = evidence(&mut connection, marker.as_deref(), file_key.as_ref()).await?;
    if let Some(key) = file_key
        && matches!(file_evidence, Evidence::Verified)
    {
        return remember(&mut connection, marker, key).await;
    }

    let (entry, system_key) = blocking(move || {
        let entry = open()?;
        let key = entry
            .as_deref()
            .map(backend::read_entry)
            .transpose()?
            .flatten();
        Ok((entry, key))
    })
    .await?;
    if let Some(key) = system_key {
        let system_evidence = evidence(&mut connection, marker.as_deref(), Some(&key)).await?;
        match system_evidence {
            Evidence::Empty | Evidence::Partial
                if file_key.is_some_and(|file| file != key)
                    && !matches!(file_evidence, Evidence::Mismatch) =>
            {
                return Err(MasterKeyError::new("keyring", KeyIssue::Conflict));
            }
            Evidence::Mismatch => (),
            Evidence::Empty => {
                file?;
                return remember(&mut connection, marker, key).await;
            }
            Evidence::Verified | Evidence::Partial => {
                return remember(&mut connection, marker, key).await;
            }
        }
    }
    if let Some(key) = file? {
        if matches!(file_evidence, Evidence::Mismatch) {
            return Err(MasterKeyError::new("file", KeyIssue::Mismatch));
        }
        return remember(&mut connection, marker, key).await;
    }
    let name = if entry.is_some() { "keyring" } else { "file" };
    if system_key.is_some() {
        return Err(MasterKeyError::new(name, KeyIssue::Mismatch));
    }
    if access == Access::Read || !matches!(file_evidence, Evidence::Empty) {
        return Err(MasterKeyError::new(name, KeyIssue::Missing));
    }
    let (_lock, key) = blocking(move || {
        let _system_lock = if entry.is_some() {
            backend::system_lock(&database)?
        } else {
            None
        };
        if let Some(entry) = &entry
            && let Some(key) = backend::read_entry(entry)?
        {
            return Ok((lock, key));
        }
        let mut key = [0; KEY_LEN];
        SysRng
            .try_fill_bytes(&mut key)
            .map_err(|_| MasterKeyError::new(name, KeyIssue::Unavailable))?;
        match entry {
            Some(entry) => key = backend::create_entry(&entry, &key)?,
            None => {
                backend::create_file(&database.with_file_name("keys").join("master.key"), &key)?
            }
        }
        Ok((lock, key))
    })
    .await?;
    remember(&mut connection, marker, key).await
}

async fn remember(
    connection: &mut SqliteConnection,
    marker: Option<String>,
    key: Key,
) -> KeyResult<Key> {
    if marker.is_none() {
        let ciphertext = encrypt_with_key(VERIFICATION_TEXT, &key)
            .map_err(|_| MasterKeyError::new("aes_gcm", KeyIssue::Unavailable))?;
        sqlx::query("INSERT INTO master_key_verification(singleton, ciphertext) VALUES (1, ?)")
            .bind(ciphertext)
            .execute(connection)
            .await
            .map_err(history_error)?;
    }
    Ok(key)
}
