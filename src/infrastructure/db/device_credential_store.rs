pub use crate::domain::credential::{DeviceAuthType, DeviceCredentialInput, DeviceCredentialMeta};
use crate::domain::credential::{
    normalize_credential_name, normalize_username as normalize_credential_username,
};
use crate::infrastructure::db;
use crate::infrastructure::db::keyring_store;
use anyhow::{Result, anyhow};
use rneter::session::SshAuthMethod;
use serde::{Deserialize, Serialize};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, sqlite::SqliteRow};
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDeviceCredential {
    pub id: String,
    pub name: String,
    pub username: String,
    pub auth: SshAuthMethod,
    pub password: String,
    pub enable_password: Option<String>,
    pub enable_enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AuthMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private_key_path: Option<String>,
    #[serde(default)]
    has_passphrase: bool,
}

#[cfg(feature = "server")]
pub(super) fn configured_for_plan(row: &sqlx::sqlite::SqliteRow) -> Result<bool> {
    if row.try_get::<Option<bool>, _>("has_user")? != Some(true) {
        return Ok(false);
    }
    let auth = row
        .try_get::<Option<&str>, _>("auth_type")?
        .and_then(|kind| kind.parse().ok());
    let has_secret = row.try_get::<bool, _>("has_secret")?;
    Ok(match auth {
        Some(DeviceAuthType::Agent) => !cfg!(windows),
        Some(DeviceAuthType::Password | DeviceAuthType::PrivateKey) => has_secret,
        Some(DeviceAuthType::PrivateKeyFile) => {
            let metadata = parse_auth_metadata(row.try_get("auth_metadata_json")?)?;
            metadata
                .private_key_path
                .is_some_and(|path| !path.trim().is_empty())
                && (!metadata.has_passphrase || has_secret)
        }
        None => false,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StoredAuthSecret {
    PrivateKey {
        key_data: String,
        passphrase: Option<String>,
    },
    PrivateKeyFile {
        passphrase: Option<String>,
    },
}

impl ResolvedDeviceCredential {
    pub fn runtime_enable_password(&self) -> Option<String> {
        self.enable_enabled
            .then(|| self.enable_password.clone().unwrap_or_default())
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CredentialError {
    #[error("device credential '{0}' not found")]
    Missing(String),
    #[error("device credential '{0}' already exists")]
    Duplicate(String),
    #[error("device credential changed or was deleted; refresh and retry")]
    Changed,
    #[error("device credential '{0}' is referenced by connections: {1}")]
    Referenced(String, String),
    #[error("{0}")]
    Invalid(String),
    #[error("Cannot access the master key; restore access to the original key store and retry")]
    KeyUnavailable,
    #[error("Unable to access stored device credentials")]
    Storage,
}

impl CredentialError {
    pub(crate) fn classify(error: anyhow::Error) -> Self {
        if error.is::<keyring_store::MasterKeyError>()
            || matches!(
                error.downcast_ref::<keyring_store::EncryptError>(),
                Some(keyring_store::EncryptError::Key(_))
            )
        {
            return Self::KeyUnavailable;
        }
        error.downcast::<Self>().unwrap_or(Self::Storage)
    }
}

pub(crate) struct CredentialRecord {
    pub meta: DeviceCredentialMeta,
    pub revision: i64,
    pub references: Vec<String>,
}

fn metadata_query() -> QueryBuilder<Sqlite> {
    let mut query = QueryBuilder::new("SELECT d.id, d.username, d.revision, ");
    query.push(SUMMARY_COLUMNS);
    query
}

#[cfg(any(feature = "cli", test))]
pub(crate) async fn list_credentials() -> Result<Vec<DeviceCredentialMeta>> {
    list_credentials_on(&mut *db::pool().acquire().await?).await
}

pub(crate) async fn list_credentials_on(
    connection: &mut SqliteConnection,
) -> Result<Vec<DeviceCredentialMeta>> {
    use futures_util::TryStreamExt;
    let mut query = metadata_query();
    let mut rows = query
        .push(
            ", COUNT(c.name) AS connection_count FROM device_credentials d
        LEFT JOIN connections c ON c.credential_id = d.id GROUP BY d.id ORDER BY d.name",
        )
        .build()
        .fetch(connection);
    let mut items = Vec::new();
    while let Some(row) = rows.try_next().await? {
        items.push(meta_from_row(
            &row,
            row.try_get::<i64, _>("connection_count")?.try_into()?,
        )?);
    }
    Ok(items)
}

enum Lookup<'a> {
    Id(&'a str),
    Name(&'a str),
    #[cfg(feature = "cli")]
    Selector(&'a str),
}

fn select_by_name_or_id(query: &mut QueryBuilder<Sqlite>, value: &str) {
    query
        .push("d.name = ")
        .push_bind(value)
        .push(" OR d.id = ")
        .push_bind(value)
        .push(" ORDER BY d.name = ")
        .push_bind(value)
        .push(" DESC LIMIT 1");
}

async fn find_on(
    connection: &mut SqliteConnection,
    lookup: Lookup<'_>,
) -> Result<Option<CredentialRecord>> {
    let mut query = metadata_query();
    query.push(
        ", (SELECT json_group_array(name) FROM (
        SELECT name FROM connections WHERE credential_id = d.id ORDER BY name
    )) AS linked FROM device_credentials d WHERE ",
    );
    match lookup {
        Lookup::Id(id) => {
            query.push("d.id = ").push_bind(id);
        }
        Lookup::Name(name) => {
            query.push("d.name = ").push_bind(name);
        }
        #[cfg(feature = "cli")]
        Lookup::Selector(value) => select_by_name_or_id(&mut query, value),
    };
    let Some(row) = query.build().fetch_optional(connection).await? else {
        return Ok(None);
    };
    let references: Vec<String> = serde_json::from_str(row.try_get("linked")?)?;
    Ok(Some(CredentialRecord {
        meta: meta_from_row(&row, references.len() as u64)?,
        revision: row.try_get("revision")?,
        references,
    }))
}

pub(crate) async fn credential_detail(id: &str) -> Result<CredentialRecord> {
    find_on(&mut *db::pool().acquire().await?, Lookup::Id(id))
        .await?
        .ok_or_else(|| CredentialError::Missing(id.into()).into())
}

pub(crate) async fn credential_by_name(name: &str) -> Result<Option<CredentialRecord>> {
    let name = normalize_name(name)?;
    find_on(&mut *db::pool().acquire().await?, Lookup::Name(&name)).await
}

#[cfg(feature = "cli")]
pub(crate) async fn select_credential(selector: &str) -> Result<CredentialRecord> {
    find_on(
        &mut *db::pool().acquire().await?,
        Lookup::Selector(selector.trim()),
    )
    .await?
    .ok_or_else(|| CredentialError::Missing(selector.into()).into())
}

pub(crate) async fn select_id(selector: &str) -> Result<String, CredentialError> {
    let mut query = QueryBuilder::new("SELECT d.id FROM device_credentials d WHERE ");
    select_by_name_or_id(&mut query, selector.trim());
    query
        .build_query_scalar()
        .fetch_optional(db::pool())
        .await
        .map_err(|_| CredentialError::Storage)?
        .ok_or_else(|| CredentialError::Missing(selector.into()))
}

#[cfg(all(test, feature = "server"))]
pub fn get_credential(id: &str) -> Result<DeviceCredentialMeta> {
    Ok(db::run_sync(credential_detail(id))?.meta)
}

pub(crate) async fn resolve_credential(id: &str) -> Result<ResolvedDeviceCredential> {
    resolve_credential_on(db::pool(), id.trim())
        .await
        .map_err(|error| CredentialError::classify(error).into())
}

#[cfg(feature = "server")]
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub(crate) enum SecretField {
    #[error("login_secret")]
    Login,
    #[error("enable_secret")]
    Enable,
    #[error("auth_metadata")]
    Metadata,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AuthDataError {
    #[error("invalid stored SSH auth metadata")]
    Metadata,
    #[error("invalid stored SSH auth data")]
    Secret,
    #[error("missing login password")]
    MissingPassword,
}

#[cfg(feature = "server")]
pub(crate) struct ExportRecord(SqliteRow);

#[cfg(feature = "server")]
impl ExportRecord {
    pub(crate) fn id(&self) -> Result<String> {
        Ok(self.0.try_get("id")?)
    }

    pub(crate) async fn resolve(self) -> Result<(i64, DeviceCredentialInput)> {
        use anyhow::Context;

        let row = self.0;
        let revision = row.try_get("revision")?;
        let mut input = DeviceCredentialInput {
            name: row.try_get("name")?,
            username: row.try_get("username")?,
            auth_type: stored_auth_type(&row)?,
            enable_enabled: row.try_get("enable_enabled")?,
            ..Default::default()
        };
        let metadata = parse_auth_metadata(row.try_get("auth_metadata_json")?)
            .context(SecretField::Metadata)?;
        let stored = zeroize::Zeroizing::new(
            keyring_store::load_secret(Some(row.try_get("password_ref")?))
                .await
                .context(SecretField::Login)?,
        );
        let mut enable = zeroize::Zeroizing::new(if input.enable_enabled {
            keyring_store::load_secret(row.try_get("enable_password_ref")?)
                .await
                .context(SecretField::Enable)?
        } else {
            None
        });
        decode_login(&mut input, metadata, stored.as_deref())?;
        input.enable_password = enable.take();
        Ok((revision, input))
    }
}

#[cfg(feature = "server")]
fn export_query(columns: &'static str, ids: &[String], limit: u16) -> Result<QueryBuilder<Sqlite>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT ");
    query.push(columns).push(" FROM device_credentials");
    if !ids.is_empty() {
        query
            .push(" WHERE id IN (SELECT value FROM json_each(")
            .push_bind(serde_json::to_string(ids)?)
            .push("))");
    }
    query.push(" ORDER BY id LIMIT ").push_bind(limit);
    Ok(query)
}

#[cfg(feature = "server")]
pub(crate) async fn export_selection(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
    ids: &[String],
    limit: u16,
    byte_limit: usize,
) -> Result<Option<Vec<ExportRecord>>> {
    let sizes = export_query(
        "length(CAST(id AS BLOB)) + length(CAST(name AS BLOB)) + length(CAST(username AS BLOB))
         + length(CAST(auth_type AS BLOB)) + length(CAST(auth_metadata_json AS BLOB))
         + length(CAST(password_ref AS BLOB)) + coalesce(length(CAST(enable_password_ref AS BLOB)), 0)",
        ids,
        limit,
    )?
    .build_query_scalar::<i64>()
    .fetch_all(&mut **transaction)
    .await?;
    if sizes.iter().sum::<i64>() > i64::try_from(byte_limit)? {
        return Ok(None);
    }
    let records = export_query(
        "id, revision, name, username, auth_type, auth_metadata_json, password_ref,
         enable_enabled, enable_password_ref",
        ids,
        limit,
    )?
    .build()
    .fetch_all(&mut **transaction)
    .await?
    .into_iter()
    .map(ExportRecord)
    .collect();
    Ok(Some(records))
}

#[cfg(feature = "server")]
pub(crate) async fn terminal_auth(
    login: &super::inventory_catalog::TerminalLogin,
) -> Result<Option<SshAuthMethod>> {
    let Some(row) = sqlx::query("SELECT password_ref, auth_type, auth_metadata_json FROM device_credentials WHERE id = ? AND revision = ?")
        .bind(&login.id).bind(login.revision).fetch_optional(db::pool()).await? else { return Ok(None) };
    let metadata = parse_auth_metadata(row.try_get("auth_metadata_json")?)?;
    let secret = zeroize::Zeroizing::new(
        keyring_store::load_secret(Some(row.try_get("password_ref")?)).await?,
    );
    let auth = resolve_auth_method(stored_auth_type(&row)?, metadata, secret.as_deref())?;
    Ok(Some(auth))
}

pub(crate) async fn resolve_credential_on<'db>(
    connection: impl sqlx::Executor<'db, Database = Sqlite>,
    id: &str,
) -> Result<ResolvedDeviceCredential> {
    let row = sqlx::query(
            "SELECT id, name, username, password_ref, enable_password_ref, enable_enabled, auth_type, auth_metadata_json FROM device_credentials WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(connection)
        .await?
        .ok_or_else(|| CredentialError::Missing(id.into()))?;
    let auth_type = stored_auth_type(&row)?;
    let metadata = parse_auth_metadata(row.try_get("auth_metadata_json")?)?;
    let stored_secret = keyring_store::load_secret(Some(row.try_get("password_ref")?)).await?;
    let auth = resolve_auth_method(auth_type, metadata, stored_secret.as_deref())?;
    let password = match &auth {
        SshAuthMethod::Password(password) => password.clone(),
        _ => String::new(),
    };
    let enable_password = keyring_store::load_secret(row.try_get("enable_password_ref")?)
        .await?
        .filter(|value| !value.is_empty());
    Ok(ResolvedDeviceCredential {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        username: row.try_get("username")?,
        auth,
        password,
        enable_password,
        enable_enabled: row.try_get("enable_enabled")?,
    })
}

pub(crate) async fn create(input: &DeviceCredentialInput) -> Result<CredentialRecord> {
    let name = normalize_name(&input.name)?;
    let username = normalize_username(&input.username)?;
    let id = new_id();
    let prepared_auth = prepare_auth(input, None).await?;
    let enable_password_ref = store_enable_password(input).await?;
    let mut transaction = db::begin_catalog_write().await?;
    let now = now_ms();
    let duplicate =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM device_credentials WHERE name = ?")
            .bind(&name)
            .fetch_one(&mut *transaction)
            .await?;
    if duplicate > 0 {
        return Err(CredentialError::Duplicate(name).into());
    }
    sqlx::query(
        r#"
            INSERT INTO device_credentials
                (id, name, username, password_ref, enable_password_ref,
                 enable_enabled, auth_type, auth_metadata_json, created_at_ms, updated_at_ms)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
    )
    .bind(&id)
    .bind(&name)
    .bind(&username)
    .bind(&prepared_auth.secret_ref)
    .bind(&enable_password_ref)
    .bind(if input.enable_enabled { 1_i64 } else { 0 })
    .bind(input.auth_type.as_str())
    .bind(&prepared_auth.metadata_json)
    .bind(now as i64)
    .bind(now as i64)
    .execute(&mut *transaction)
    .await?;
    finish_save(transaction, &id).await
}

pub(crate) async fn update(
    id: &str,
    expected_revision: Option<i64>,
    input: &DeviceCredentialInput,
) -> Result<CredentialRecord> {
    let name = normalize_name(&input.name)?;
    let username = normalize_username(&input.username)?;
    let existing = credential_secret_refs(id).await?;
    if expected_revision.is_some_and(|revision| revision != existing.revision) {
        return Err(CredentialError::Changed.into());
    }
    let prepared_auth = prepare_auth(input, Some(&existing)).await?;
    let enable_password_ref = store_enable_password(input).await?;
    let mut transaction = db::begin_catalog_write().await?;
    let duplicate = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM device_credentials WHERE name = ? AND id <> ?",
    )
    .bind(&name)
    .bind(id)
    .fetch_one(&mut *transaction)
    .await?;
    if duplicate > 0 {
        return Err(CredentialError::Duplicate(name).into());
    }
    let changed = sqlx::query(
        r#"
            UPDATE device_credentials
            SET name = ?, username = ?, password_ref = ?, enable_password_ref = ?,
                enable_enabled = ?, auth_type = ?, auth_metadata_json = ?, updated_at_ms = ?
            WHERE id = ? AND revision = ?
            "#,
    )
    .bind(&name)
    .bind(&username)
    .bind(&prepared_auth.secret_ref)
    .bind(&enable_password_ref)
    .bind(if input.enable_enabled { 1_i64 } else { 0 })
    .bind(input.auth_type.as_str())
    .bind(&prepared_auth.metadata_json)
    .bind(now_ms() as i64)
    .bind(id)
    .bind(existing.revision)
    .execute(&mut *transaction)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(CredentialError::Changed.into());
    }
    finish_save(transaction, id).await
}

async fn finish_save(
    mut transaction: sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
) -> Result<CredentialRecord> {
    db::inventory_catalog::advance_credentials(&mut transaction).await?;
    let saved = find_on(&mut transaction, Lookup::Id(id))
        .await?
        .ok_or_else(|| anyhow!("saved device credential not found"))?;
    transaction.commit().await?;
    Ok(saved)
}

pub(crate) async fn delete(id: &str, expected_revision: Option<i64>) -> Result<bool> {
    let mut transaction = db::begin_catalog_write().await?;
    let references = sqlx::query_scalar::<_, String>(
        "SELECT name FROM connections WHERE credential_id = ? ORDER BY name",
    )
    .bind(id)
    .fetch_all(&mut *transaction)
    .await?;
    if !references.is_empty() {
        return Err(CredentialError::Referenced(id.into(), references.join(", ")).into());
    }
    let deleted =
        sqlx::query("DELETE FROM device_credentials WHERE id = ? AND (? IS NULL OR revision = ?)")
            .bind(id)
            .bind(expected_revision)
            .bind(expected_revision)
            .execute(&mut *transaction)
            .await?
            .rows_affected()
            > 0;
    if deleted {
        db::inventory_catalog::advance_credentials(&mut transaction).await?;
    } else if expected_revision.is_some() {
        return Err(CredentialError::Changed.into());
    }
    transaction.commit().await?;
    Ok(deleted)
}

#[cfg(test)]
pub fn create_credential(input: &DeviceCredentialInput) -> Result<DeviceCredentialMeta> {
    Ok(db::run_sync(create(input))?.meta)
}

#[cfg(test)]
pub fn update_credential(id: &str, input: &DeviceCredentialInput) -> Result<DeviceCredentialMeta> {
    Ok(db::run_sync(update(id, None, input))?.meta)
}

#[cfg(test)]
pub fn delete_credential(id: &str) -> Result<bool> {
    db::run_sync(delete(id, None))
}

struct CredentialSecretRefs {
    revision: i64,
    auth_type: DeviceAuthType,
    secret_ref: String,
    metadata: AuthMetadata,
}

async fn credential_secret_refs(id: &str) -> Result<CredentialSecretRefs> {
    let row = sqlx::query(
        "SELECT revision, password_ref, auth_type, auth_metadata_json FROM device_credentials WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db::pool())
    .await?
    .ok_or_else(|| CredentialError::Missing(id.into()))?;
    Ok(CredentialSecretRefs {
        revision: row.try_get("revision")?,
        auth_type: stored_auth_type(&row)?,
        secret_ref: row.try_get("password_ref")?,
        metadata: parse_auth_metadata(row.try_get("auth_metadata_json")?)?,
    })
}

#[derive(Default)]
pub(crate) struct CredentialSummary {
    pub name: Option<String>,
    pub has_password: bool,
    pub has_enable_password: bool,
    #[cfg(feature = "server")]
    pub enable_enabled: bool,
}

pub(super) const SUMMARY_COLUMNS: &str = "d.name AS credential_name, d.auth_type, d.auth_metadata_json,
    d.password_ref <> '' AS has_secret, COALESCE(d.enable_password_ref, '') <> '' AS has_enable_password,
    d.enable_enabled";

#[derive(Debug, thiserror::Error)]
#[error("Invalid device credential")]
pub(crate) struct UnknownCredential;

pub(super) async fn binding_summary(
    connection: &mut sqlx::SqliteConnection,
    id: &str,
) -> Result<CredentialSummary> {
    let row = sqlx::QueryBuilder::<sqlx::Sqlite>::new("SELECT ")
        .push(SUMMARY_COLUMNS)
        .push(" FROM device_credentials d WHERE d.id = ")
        .push_bind(id)
        .build()
        .fetch_optional(connection)
        .await?
        .ok_or(UnknownCredential)?;
    let summary = connection_summary(&row)?;
    anyhow::ensure!(summary.name.is_some(), "invalid stored credential metadata");
    Ok(summary)
}

pub(super) fn connection_summary(row: &sqlx::sqlite::SqliteRow) -> Result<CredentialSummary> {
    let Some(name) = row.try_get::<Option<String>, _>("credential_name")? else {
        return Ok(CredentialSummary::default());
    };
    let Ok(auth_type) = row
        .try_get::<&str, _>("auth_type")?
        .parse::<DeviceAuthType>()
    else {
        return Ok(CredentialSummary::default());
    };
    if parse_auth_metadata(row.try_get("auth_metadata_json")?).is_err() {
        return Ok(CredentialSummary::default());
    }
    Ok(CredentialSummary {
        name: Some(name),
        has_password: auth_type == DeviceAuthType::Password && row.try_get("has_secret")?,
        has_enable_password: row.try_get("has_enable_password")?,
        #[cfg(feature = "server")]
        enable_enabled: row.try_get("enable_enabled")?,
    })
}

fn stored_auth_type(row: &SqliteRow) -> Result<DeviceAuthType> {
    DeviceAuthType::from_str(row.try_get("auth_type")?).map_err(|_| CredentialError::Storage.into())
}

fn meta_from_row(row: &SqliteRow, connection_count: u64) -> Result<DeviceCredentialMeta> {
    let auth_type = stored_auth_type(row)?;
    let metadata = parse_auth_metadata(row.try_get("auth_metadata_json")?)?;
    let has_auth_secret = row.try_get("has_secret")?;
    Ok(DeviceCredentialMeta {
        id: row.try_get("id")?,
        name: row.try_get("credential_name")?,
        username: row.try_get("username")?,
        auth_type,
        has_auth_secret,
        has_password: auth_type == DeviceAuthType::Password && has_auth_secret,
        private_key_path: metadata.private_key_path,
        has_passphrase: metadata.has_passphrase,
        has_enable_password: row.try_get("has_enable_password")?,
        enable_enabled: row.try_get("enable_enabled")?,
        connection_count,
    })
}

struct PreparedAuth {
    secret_ref: String,
    metadata_json: String,
}

async fn prepare_auth(
    input: &DeviceCredentialInput,
    existing: Option<&CredentialSecretRefs>,
) -> Result<PreparedAuth> {
    let existing = existing.filter(|value| value.auth_type == input.auth_type);
    let existing_secret =
        keyring_store::load_secret(existing.map(|value| value.secret_ref.as_str())).await?;
    let existing_metadata = existing
        .map(|value| value.metadata.clone())
        .unwrap_or_default();

    let (secret, metadata) = match input.auth_type {
        DeviceAuthType::Password => {
            let password = non_empty(input.password.as_deref())
                .map(ToOwned::to_owned)
                .or(existing_secret)
                .ok_or_else(|| CredentialError::Invalid("login password is required".into()))?;
            (Some(password), AuthMetadata::default())
        }
        DeviceAuthType::PrivateKey => {
            let existing_payload = existing_secret
                .as_deref()
                .map(parse_stored_auth_secret)
                .transpose()?;
            let (existing_key, existing_passphrase) = match existing_payload {
                Some(StoredAuthSecret::PrivateKey {
                    key_data,
                    passphrase,
                }) => (Some(key_data), passphrase),
                Some(_) => return Err(anyhow!("stored private-key credential is invalid")),
                None => (None, None),
            };
            let key_data = non_empty(input.private_key.as_deref())
                .map(ToOwned::to_owned)
                .or(existing_key)
                .ok_or_else(|| CredentialError::Invalid("inline private key is required".into()))?;
            let passphrase = input
                .passphrase
                .as_deref()
                .map(str::trim)
                .map(ToOwned::to_owned)
                .or(existing_passphrase)
                .filter(|value| !value.is_empty());
            let metadata = AuthMetadata {
                has_passphrase: passphrase.is_some(),
                ..Default::default()
            };
            (
                Some(serde_json::to_string(&StoredAuthSecret::PrivateKey {
                    key_data,
                    passphrase,
                })?),
                metadata,
            )
        }
        DeviceAuthType::PrivateKeyFile => {
            let existing_payload = existing_secret
                .as_deref()
                .map(parse_stored_auth_secret)
                .transpose()?;
            let existing_passphrase = match existing_payload {
                Some(StoredAuthSecret::PrivateKeyFile { passphrase }) => passphrase,
                Some(_) => return Err(anyhow!("stored private-key-file credential is invalid")),
                None => None,
            };
            let path = non_empty(input.private_key_path.as_deref())
                .map(ToOwned::to_owned)
                .or(existing_metadata.private_key_path)
                .ok_or_else(|| {
                    CredentialError::Invalid("private key file path is required".into())
                })?;
            let passphrase = input
                .passphrase
                .as_deref()
                .map(str::trim)
                .map(ToOwned::to_owned)
                .or(existing_passphrase)
                .filter(|value| !value.is_empty());
            let metadata = AuthMetadata {
                private_key_path: Some(path),
                has_passphrase: passphrase.is_some(),
            };
            let secret = passphrase.map(|passphrase| {
                serde_json::to_string(&StoredAuthSecret::PrivateKeyFile {
                    passphrase: Some(passphrase),
                })
            });
            (secret.transpose()?, metadata)
        }
        DeviceAuthType::Agent => (None, AuthMetadata::default()),
    };

    let preserve_secret = match input.auth_type {
        DeviceAuthType::Password => non_empty(input.password.as_deref()).is_none(),
        DeviceAuthType::PrivateKey => {
            non_empty(input.private_key.as_deref()).is_none() && input.passphrase.is_none()
        }
        DeviceAuthType::PrivateKeyFile => input.passphrase.is_none(),
        DeviceAuthType::Agent => false,
    };
    let secret_ref = match existing {
        Some(stored) if preserve_secret && secret.is_some() => stored.secret_ref.clone(),
        _ => keyring_store::store_secret(secret.as_deref())
            .await?
            .unwrap_or_default(),
    };
    Ok(PreparedAuth {
        secret_ref,
        metadata_json: serde_json::to_string(&metadata)?,
    })
}

fn decode_login(
    input: &mut DeviceCredentialInput,
    metadata: AuthMetadata,
    secret: Option<&str>,
) -> Result<(), AuthDataError> {
    let validate_passphrase = |value: Option<&str>| {
        if metadata.has_passphrase != value.is_some()
            || value.is_some_and(|text| text.trim().is_empty())
        {
            return Err(AuthDataError::Secret);
        }
        Ok(())
    };
    match input.auth_type {
        DeviceAuthType::Password => {
            input.password = Some(
                non_empty(secret)
                    .ok_or(AuthDataError::MissingPassword)?
                    .to_owned(),
            );
        }
        DeviceAuthType::PrivateKey => {
            let StoredAuthSecret::PrivateKey {
                key_data,
                passphrase,
            } = parse_stored_auth_secret(secret.ok_or(AuthDataError::Secret)?)?
            else {
                return Err(AuthDataError::Secret);
            };
            if key_data.trim().is_empty() {
                return Err(AuthDataError::Secret);
            }
            validate_passphrase(passphrase.as_deref())?;
            input.private_key = Some(key_data);
            input.passphrase = passphrase;
        }
        DeviceAuthType::PrivateKeyFile => {
            let path = metadata
                .private_key_path
                .filter(|path| !path.trim().is_empty())
                .ok_or(AuthDataError::Metadata)?;
            let passphrase = match secret.map(parse_stored_auth_secret).transpose()? {
                Some(StoredAuthSecret::PrivateKeyFile { passphrase }) => passphrase,
                Some(StoredAuthSecret::PrivateKey { .. }) => return Err(AuthDataError::Secret),
                None => None,
            };
            validate_passphrase(passphrase.as_deref())?;
            input.private_key_path = Some(path);
            input.passphrase = passphrase;
        }
        DeviceAuthType::Agent => (),
    }
    Ok(())
}

fn resolve_auth_method(
    auth_type: DeviceAuthType,
    metadata: AuthMetadata,
    secret: Option<&str>,
) -> Result<SshAuthMethod> {
    let mut login = DeviceCredentialInput {
        auth_type,
        ..Default::default()
    };
    decode_login(&mut login, metadata, secret)?;
    match auth_type {
        DeviceAuthType::Password => Ok(SshAuthMethod::password(
            login.password.ok_or(CredentialError::Storage)?,
        )),
        DeviceAuthType::PrivateKey => Ok(SshAuthMethod::private_key(
            login.private_key.ok_or(CredentialError::Storage)?,
            login.passphrase,
        )),
        DeviceAuthType::PrivateKeyFile => Ok(SshAuthMethod::private_key_file(
            PathBuf::from(login.private_key_path.ok_or(CredentialError::Storage)?),
            login.passphrase,
        )),
        DeviceAuthType::Agent => {
            #[cfg(not(target_os = "windows"))]
            {
                Ok(SshAuthMethod::agent())
            }
            #[cfg(target_os = "windows")]
            {
                Err(anyhow!(
                    "ssh-agent authentication is not supported on Windows"
                ))
            }
        }
    }
}

fn parse_stored_auth_secret(secret: &str) -> Result<StoredAuthSecret, AuthDataError> {
    serde_json::from_str(secret).map_err(|_| AuthDataError::Secret)
}

fn parse_auth_metadata(raw: &str) -> Result<AuthMetadata, AuthDataError> {
    serde_json::from_str(raw).map_err(|_| AuthDataError::Metadata)
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|item| !item.trim().is_empty())
}

fn normalize_name(raw: &str) -> Result<String> {
    normalize_credential_name(raw)
        .map_err(|error| CredentialError::Invalid(error.to_string()).into())
}

fn normalize_username(raw: &str) -> Result<String> {
    normalize_credential_username(raw)
        .map_err(|error| CredentialError::Invalid(error.to_string()).into())
}

async fn store_enable_password(input: &DeviceCredentialInput) -> Result<Option<String>> {
    if !input.enable_enabled {
        return Ok(None);
    }
    Ok(keyring_store::store_secret(input.enable_password.as_deref()).await?)
}

fn new_id() -> String {
    format!("cred-{}-{:016x}", now_ms(), rand::random::<u64>())
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::db;
    use anyhow::Result;

    #[tokio::test]
    async fn stale_edits_cannot_replace_or_delete_a_newer_secret() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let mut input = DeviceCredentialInput {
            name: "ops".into(),
            username: "user".into(),
            password: Some("fixture-initial".into()),
            ..Default::default()
        };
        let initial = create(&input).await?;
        let id = &initial.meta.id;
        assert_eq!(select_id(" ops ").await?, *id);
        assert_eq!(select_id(id).await?, *id);
        let secret = async || {
            sqlx::query_scalar::<_, String>(
                "SELECT password_ref FROM device_credentials WHERE id=?",
            )
            .bind(id)
            .fetch_one(db::pool())
            .await
        };
        let original = secret().await?;
        input.password = None;
        input.username = "renamed".into();
        let edited = update(id, Some(initial.revision), &input).await?;
        assert!(secret().await? == original);
        input.password = Some("fixture-replacement".into());
        let (first, second) = tokio::join!(
            update(id, Some(edited.revision), &input),
            update(id, Some(edited.revision), &input)
        );
        let conflict = match (first, second) {
            (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
            _ => anyhow::bail!("exactly one concurrent update must succeed"),
        };
        assert!(matches!(
            CredentialError::classify(conflict),
            CredentialError::Changed
        ));
        assert!(matches!(
            CredentialError::classify(delete(id, Some(edited.revision)).await.unwrap_err()),
            CredentialError::Changed
        ));
        assert_eq!(credential_detail(id).await?.revision, 3);
        let saved = secret().await?;
        assert!(saved != original && saved.starts_with("enc:v1:"));
        assert!(keyring_store::load_secret(Some(&saved)).await? == input.password);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT credential_catalog_revision FROM inventory_catalog"
            )
            .fetch_one(db::pool())
            .await?,
            3
        );
        db::close_test_db(&path).await;
        Ok(())
    }

    #[tokio::test]
    async fn lookup_preserves_name_precedence_and_exact_id_semantics() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        sqlx::query("INSERT INTO device_credentials (id,name,username,password_ref,auth_type,created_at_ms,updated_at_ms)
            VALUES ('shared','one','one','','agent',1,1), ('two','shared','two','','agent',1,1)")
            .execute(db::pool()).await?;
        assert_eq!(select_id("shared").await?, "two");
        assert_eq!(credential_detail("shared").await?.meta.name, "one");
        assert_eq!(credential_by_name("shared").await?.unwrap().meta.id, "two");
        assert!(credential_by_name("two").await?.is_none());
        assert!(matches!(
            select_id("absent").await,
            Err(CredentialError::Missing(_))
        ));
        db::close_test_db(&path).await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn credential_crud_resolves_secrets_and_blocks_referenced_delete() -> Result<()> {
        let _guard = db::isolated_test_db();
        db::init_sync()?;

        let created = create_credential(&DeviceCredentialInput {
            name: "ops-account".to_string(),
            username: "admin".to_string(),
            password: Some("login-secret".to_string()),
            enable_password: Some("enable-secret".to_string()),
            enable_enabled: true,
            ..Default::default()
        })?;
        assert_eq!(created.name, "ops-account");
        assert_eq!(created.username, "admin");
        assert!(created.has_password);
        assert!(created.has_enable_password);

        let resolved = resolve_credential(&created.id).await?;
        assert_eq!(resolved.username, "admin");
        assert_eq!(resolved.password, "login-secret");
        assert_eq!(resolved.enable_password.as_deref(), Some("enable-secret"));

        let enabled_without_password = update_credential(
            &created.id,
            &DeviceCredentialInput {
                name: "ops-renamed".to_string(),
                username: "operator".to_string(),
                password: None,
                enable_password: None,
                enable_enabled: true,
                ..Default::default()
            },
        )?;
        assert!(enabled_without_password.enable_enabled);
        assert!(!enabled_without_password.has_enable_password);
        let resolved_without_password = resolve_credential(&created.id).await?;
        assert_eq!(
            resolved_without_password.runtime_enable_password(),
            Some(String::new())
        );

        let updated = update_credential(
            &created.id,
            &DeviceCredentialInput {
                name: "ops-renamed".to_string(),
                username: "operator".to_string(),
                password: None,
                enable_password: None,
                enable_enabled: false,
                ..Default::default()
            },
        )?;
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.name, "ops-renamed");
        assert!(!updated.has_enable_password);
        assert!(!updated.enable_enabled);
        assert_eq!(
            resolve_credential(&created.id).await?.password,
            "login-secret"
        );
        assert_eq!(
            resolve_credential(&created.id)
                .await?
                .runtime_enable_password(),
            None
        );

        let private_key = create_credential(&DeviceCredentialInput {
            name: "inline-key".to_string(),
            username: "key-user".to_string(),
            auth_type: DeviceAuthType::PrivateKey,
            private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\ntest-key".to_string()),
            passphrase: Some("key-passphrase".to_string()),
            ..Default::default()
        })?;
        assert_eq!(private_key.auth_type, DeviceAuthType::PrivateKey);
        assert!(private_key.has_auth_secret);
        assert!(private_key.has_passphrase);
        assert!(matches!(
            resolve_credential(&private_key.id).await?.auth,
            SshAuthMethod::PrivateKey {
                key_data,
                passphrase: Some(passphrase),
            } if key_data.contains("OPENSSH PRIVATE KEY") && passphrase == "key-passphrase"
        ));
        let retained_private_key = update_credential(
            &private_key.id,
            &DeviceCredentialInput {
                name: "inline-key-renamed".to_string(),
                username: "key-user".to_string(),
                auth_type: DeviceAuthType::PrivateKey,
                ..Default::default()
            },
        )?;
        assert!(retained_private_key.has_auth_secret);
        assert!(retained_private_key.has_passphrase);
        assert!(matches!(
            resolve_credential(&private_key.id).await?.auth,
            SshAuthMethod::PrivateKey {
                key_data,
                passphrase: Some(passphrase),
            } if key_data.contains("OPENSSH PRIVATE KEY") && passphrase == "key-passphrase"
        ));

        let key_file = create_credential(&DeviceCredentialInput {
            name: "key-file".to_string(),
            username: "key-user".to_string(),
            auth_type: DeviceAuthType::PrivateKeyFile,
            private_key_path: Some("/run/secrets/id_ed25519".to_string()),
            ..Default::default()
        })?;
        assert_eq!(
            key_file.private_key_path.as_deref(),
            Some("/run/secrets/id_ed25519")
        );
        assert!(matches!(
            resolve_credential(&key_file.id).await?.auth,
            SshAuthMethod::PrivateKeyFile { path, passphrase: None }
                if path.as_path() == std::path::Path::new("/run/secrets/id_ed25519")
        ));

        #[cfg(not(target_os = "windows"))]
        {
            let agent = create_credential(&DeviceCredentialInput {
                name: "ssh-agent".to_string(),
                username: "agent-user".to_string(),
                auth_type: DeviceAuthType::Agent,
                ..Default::default()
            })?;
            assert!(!agent.has_auth_secret);
            assert!(matches!(
                resolve_credential(&agent.id).await?.auth,
                SshAuthMethod::Agent
            ));
        }

        db::run_sync(async {
            sqlx::query(
                "INSERT INTO connections (name, credential_id, created_at_ms, updated_at_ms) VALUES (?, ?, ?, ?)",
            )
            .bind("credential-ref-connection")
            .bind(&created.id)
            .bind(1_i64)
            .bind(1_i64)
            .execute(db::pool())
            .await?;
            Ok::<_, anyhow::Error>(())
        })?;
        let err = delete_credential(&created.id).expect_err("referenced credentials cannot delete");
        assert!(err.to_string().contains("credential-ref-connection"));
        Ok(())
    }
}
