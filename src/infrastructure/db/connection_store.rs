use crate::infrastructure::db::{self, device_credential_store};
use anyhow::{Result, anyhow};
use futures_util::TryStreamExt;
use sqlx::{QueryBuilder, Row, Sqlite, sqlite::SqliteRow};
use std::path::PathBuf;

pub(super) mod helpers;
use self::helpers::{parse_device_encoding, parse_linux_shell_flavor, parse_ssh_security_profile};
use crate::domain::connection::{
    SshSecurityProfile, normalize_name_list, normalize_optional_text, normalize_vars_json,
    parse_labels_json, parse_vars_json, validate_persisted_connect_timeout,
    validate_persisted_port,
};
use crate::domain::device::{DeviceEncoding, LinuxShellFlavor};

pub type SavedConnection = crate::domain::connection::SavedConnection<
    SshSecurityProfile,
    LinuxShellFlavor,
    DeviceEncoding,
>;

#[cfg(feature = "server")]
pub fn storage_path() -> PathBuf {
    db::db_path()
}

#[cfg(feature = "cli")]
pub async fn list_connections() -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT name FROM connections ORDER BY name")
            .fetch_all(db::pool())
            .await?,
    )
}

pub async fn list_connections_by_endpoint(host: &str, port: u16) -> Result<Vec<String>> {
    endpoint_names(&mut *db::pool().acquire().await?, host, port).await
}

async fn endpoint_names(
    connection: &mut sqlx::SqliteConnection,
    host: &str,
    port: u16,
) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT name FROM connections
         WHERE TRIM(host) = ? COLLATE NOCASE AND COALESCE(port, 22) = ? ORDER BY name",
    )
    .bind(host.trim())
    .bind(i64::from(port))
    .fetch_all(connection)
    .await?)
}

pub async fn list_connections_by_labels_any(labels: &[String]) -> Result<Vec<String>> {
    let required = labels
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect::<std::collections::HashSet<_>>();
    if required.is_empty() {
        return Ok(Vec::new());
    }

    let mut rows = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT name, labels_json FROM connections ORDER BY name",
    )
    .fetch(db::pool());
    let mut names = Vec::new();
    while let Some((name, raw)) = rows.try_next().await? {
        let parsed = parse_labels_json(raw.unwrap_or_else(|| "[]".to_string()))?;
        if parsed.iter().any(|label| required.contains(label.as_str())) {
            names.push(name);
        }
    }
    Ok(names)
}

pub async fn list_connections_by_groups_any(groups: &[String]) -> Result<Vec<String>> {
    let required = groups
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>();
    if required.is_empty() {
        return Ok(Vec::new());
    }

    Ok(sqlx::query_scalar(
        "SELECT DISTINCT connection_name FROM inventory_group_members
         WHERE group_name IN (SELECT value FROM json_each(?)) ORDER BY connection_name",
    )
    .bind(serde_json::to_string(&required)?)
    .fetch_all(db::pool())
    .await?)
}

pub fn load_connection_raw(name: &str) -> Result<SavedConnection> {
    db::run_sync(require_connection(name))
}

pub(crate) async fn require_connection(name: &str) -> Result<SavedConnection> {
    find_connection_raw(name)
        .await?
        .ok_or_else(|| anyhow!("saved connection '{name}' not found"))
}

pub(crate) struct ConnectionRecord {
    pub name: String,
    pub data: SavedConnection,
    pub credential: db::device_credential_store::CredentialSummary,
}

fn connection_query(with_credential: bool) -> QueryBuilder<Sqlite> {
    let mut query = QueryBuilder::new(
        "SELECT c.name, c.revision, c.host, c.credential_id, c.port, c.connect_timeout_secs, c.device_model,
                c.software_version, c.serial_number, c.ssh_security, c.linux_shell_flavor, c.output_encoding,
                c.device_profile, c.enabled, c.labels_json, c.vars_json,
                (SELECT json_group_array(group_name) FROM (
                    SELECT group_name FROM inventory_group_members
                    WHERE connection_name = c.name ORDER BY group_name
                )) AS groups_json",
    );
    if with_credential {
        query
            .push(", ")
            .push(device_credential_store::SUMMARY_COLUMNS)
            .push(" FROM connections c LEFT JOIN device_credentials d ON d.id = c.credential_id");
    } else {
        query.push(" FROM connections c");
    }
    query
}

fn decode_connection(row: &SqliteRow) -> Result<SavedConnection> {
    Ok(SavedConnection {
        host: row.try_get("host")?,
        credential_id: row.try_get("credential_id")?,
        port: row
            .try_get::<Option<i64>, _>("port")?
            .map(u16::try_from)
            .transpose()?,
        connect_timeout_secs: row
            .try_get::<Option<i64>, _>("connect_timeout_secs")?
            .map(|value| {
                u64::try_from(value)
                    .ok()
                    .filter(|value| *value > 0)
                    .ok_or_else(|| anyhow!("connect_timeout_secs must be positive"))
            })
            .transpose()?,
        device_model: row.try_get("device_model")?,
        software_version: row.try_get("software_version")?,
        serial_number: row.try_get("serial_number")?,
        ssh_security: row
            .try_get::<Option<String>, _>("ssh_security")?
            .map(|value| parse_ssh_security_profile(&value))
            .transpose()?,
        linux_shell_flavor: row
            .try_get::<Option<String>, _>("linux_shell_flavor")?
            .map(|value| parse_linux_shell_flavor(&value))
            .transpose()?,
        output_encoding: parse_device_encoding(&row.try_get::<String, _>("output_encoding")?)?,
        device_profile: row.try_get("device_profile")?,
        enabled: row.try_get::<i64, _>("enabled")? != 0,
        labels: parse_labels_json(
            row.try_get::<Option<String>, _>("labels_json")?
                .unwrap_or_else(|| "[]".to_string()),
        )?,
        vars: parse_vars_json(
            row.try_get::<Option<String>, _>("vars_json")?
                .unwrap_or_else(|| "{}".to_string()),
        )?,
        groups: serde_json::from_str(row.try_get("groups_json")?)?,
    })
}

fn decode_record(row: SqliteRow) -> Result<ConnectionRecord> {
    Ok(ConnectionRecord {
        name: row.try_get("name")?,
        data: decode_connection(&row)?,
        credential: db::device_credential_store::connection_summary(&row)?,
    })
}

pub(crate) async fn connection_records() -> Result<Vec<ConnectionRecord>> {
    let mut query = connection_query(true);
    let mut rows = query.push(" ORDER BY c.name").build().fetch(db::pool());
    let mut records = Vec::new();
    while let Some(row) = rows.try_next().await? {
        records.push(decode_record(row)?);
    }
    Ok(records)
}

pub(crate) async fn connection_record(name: &str) -> Result<Option<ConnectionRecord>> {
    connection_query(true)
        .push(" WHERE c.name = ")
        .push_bind(safe_connection_name(name)?)
        .build()
        .fetch_optional(db::pool())
        .await?
        .map(decode_record)
        .transpose()
}

pub(crate) async fn find_connection_raw(name: &str) -> Result<Option<SavedConnection>> {
    connection_query(false)
        .push(" WHERE c.name = ")
        .push_bind(safe_connection_name(name)?)
        .build()
        .fetch_optional(db::pool())
        .await?
        .as_ref()
        .map(decode_connection)
        .transpose()
}

pub(crate) async fn store_connection(name: &str, data: SavedConnection) -> Result<PathBuf> {
    ConnectionWrite::begin(name).await?.save(name, data).await?;
    Ok(db::db_path())
}

#[cfg(test)]
pub fn save_connection(name: &str, data: &SavedConnection) -> Result<PathBuf> {
    db::run_sync(store_connection(name, data.clone()))
}

#[cfg(all(test, feature = "server"))]
pub fn rename_connection(source: &str, target: &str, data: &SavedConnection) -> Result<()> {
    db::run_sync(async {
        ConnectionWrite::begin(source)
            .await?
            .save(target, data.clone())
            .await?;
        Ok(())
    })
}

pub async fn delete_connection(name: &str) -> Result<bool> {
    let safe = safe_connection_name(name)?;
    let mut transaction = db::begin_catalog_write().await?;
    let deleted = sqlx::query_scalar::<_, bool>(
        "DELETE FROM connections WHERE name = ? RETURNING credential_id IS NOT NULL",
    )
    .bind(&safe)
    .fetch_optional(&mut *transaction)
    .await?;
    if let Some(was_bound) = deleted {
        db::inventory_catalog::advance(&mut transaction).await?;
        if was_bound {
            db::inventory_catalog::advance_credentials(&mut transaction).await?;
        }
    }
    transaction.commit().await?;
    Ok(deleted.is_some())
}

pub fn safe_connection_name(raw: &str) -> Result<String> {
    crate::domain::connection::safe_connection_name(raw).map_err(Into::into)
}

#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("Source connection no longer exists")]
    NotFound,
    #[error("Target connection already exists")]
    NameConflict,
    #[error("Remove explicit schedule, orchestration or device binding references before renaming")]
    Referenced,
}

pub(crate) struct ConnectionWrite {
    pub(super) transaction: sqlx::Transaction<'static, Sqlite>,
    source: String,
    previous: Option<SavedConnection>,
    revision: Option<i64>,
}

impl ConnectionWrite {
    pub(crate) async fn begin(source: &str) -> Result<Self> {
        let source = safe_connection_name(source)?;
        let mut transaction = db::begin_catalog_write().await?;
        let row = connection_query(false)
            .push(" WHERE c.name = ")
            .push_bind(&source)
            .build()
            .fetch_optional(&mut *transaction)
            .await?;
        let previous = row
            .as_ref()
            .map(decode_connection)
            .transpose()
            .map_err(|_| anyhow!("Unable to read saved connection"))?;
        let revision = row
            .as_ref()
            .map(|row| row.try_get("revision"))
            .transpose()?;
        Ok(Self {
            transaction,
            source,
            previous,
            revision,
        })
    }

    pub(crate) fn previous(&self) -> Option<&SavedConnection> {
        self.previous.as_ref()
    }

    pub(crate) async fn credential_id(&mut self, name: &str) -> Result<String> {
        let name = crate::domain::credential::normalize_credential_name(name)
            .map_err(|_| device_credential_store::UnknownCredential)?;
        sqlx::query_scalar("SELECT id FROM device_credentials WHERE name = ?")
            .bind(name)
            .fetch_optional(&mut *self.transaction)
            .await?
            .ok_or_else(|| device_credential_store::UnknownCredential.into())
    }

    pub(crate) async fn endpoint_names(&mut self, host: &str, port: u16) -> Result<Vec<String>> {
        endpoint_names(&mut self.transaction, host, port).await
    }

    pub(crate) async fn save(
        self,
        target: &str,
        mut data: SavedConnection,
    ) -> Result<ConnectionRecord> {
        let Self {
            mut transaction,
            source,
            previous,
            revision,
        } = self;
        let name = safe_connection_name(target)?;
        validate_persisted_port(data.port)?;
        validate_persisted_connect_timeout(data.connect_timeout_secs)?;
        data.groups = normalize_name_list(&data.groups)?;
        data.labels = normalize_name_list(&data.labels)?;
        data.serial_number = normalize_optional_text(data.serial_number);
        let credential = match data.credential_id.as_deref() {
            Some(id) => device_credential_store::binding_summary(&mut transaction, id).await?,
            None => Default::default(),
        };
        let renamed = source != name;
        if renamed {
            anyhow::ensure!(previous.is_some(), RenameError::NotFound);
            check_rename(&mut transaction, &source, &name).await?;
        }
        let old_groups = previous
            .as_ref()
            .map(|item| item.groups.as_slice())
            .unwrap_or_default();
        let rewrite_groups = renamed || old_groups != data.groups;
        if rewrite_groups && !old_groups.is_empty() {
            sqlx::query("DELETE FROM inventory_group_members WHERE connection_name = ?")
                .bind(&source)
                .execute(&mut *transaction)
                .await?;
        }
        if renamed {
            let updated = sqlx::query("UPDATE connections SET name = ? WHERE name = ?")
                .bind(&name)
                .bind(&source)
                .execute(&mut *transaction)
                .await?;
            anyhow::ensure!(updated.rows_affected() == 1, "incomplete connection rename");
        }
        let timestamp = chrono::Utc::now().timestamp_millis();
        let new_revision =
            upsert_connection_row(&mut transaction, &name, &data, timestamp, rewrite_groups)
                .await?;
        if rewrite_groups && !data.groups.is_empty() {
            insert_memberships(&mut transaction, &name, &data.groups, timestamp).await?;
        }
        if revision != Some(new_revision) {
            db::inventory_catalog::advance(&mut transaction).await?;
        }
        if previous.and_then(|item| item.credential_id) != data.credential_id {
            db::inventory_catalog::advance_credentials(&mut transaction).await?;
        }
        transaction.commit().await?;
        Ok(ConnectionRecord {
            name,
            data,
            credential,
        })
    }
}

async fn upsert_connection_row(
    connection: &mut sqlx::SqliteConnection,
    name: &str,
    stored: &SavedConnection,
    timestamp: i64,
    rewrite_groups: bool,
) -> Result<i64> {
    let revision = sqlx::query_scalar(
            r"
            INSERT INTO connections (
                name, host, credential_id, port, connect_timeout_secs, device_model, software_version, serial_number,
                ssh_security, linux_shell_flavor, output_encoding, device_profile, enabled, labels_json,
                vars_json, created_at_ms, updated_at_ms
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(name) DO UPDATE SET
                revision = revision + (? OR host IS NOT excluded.host OR port IS NOT excluded.port
                    OR device_model IS NOT excluded.device_model
                    OR software_version IS NOT excluded.software_version
                    OR serial_number IS NOT excluded.serial_number
                    OR device_profile IS NOT excluded.device_profile
                    OR enabled IS NOT excluded.enabled OR labels_json IS NOT excluded.labels_json),
                host = excluded.host,
                credential_id = excluded.credential_id,
                port = excluded.port,
                connect_timeout_secs = excluded.connect_timeout_secs,
                device_model = excluded.device_model,
                software_version = excluded.software_version,
                serial_number = excluded.serial_number,
                ssh_security = excluded.ssh_security,
                linux_shell_flavor = excluded.linux_shell_flavor,
                output_encoding = excluded.output_encoding,
                device_profile = excluded.device_profile,
                enabled = excluded.enabled,
                labels_json = excluded.labels_json,
                vars_json = excluded.vars_json,
                updated_at_ms = excluded.updated_at_ms
            RETURNING revision
            ",
        )
        .bind(name)
        .bind(&stored.host)
        .bind(&stored.credential_id)
        .bind(stored.port.map(i64::from))
        .bind(stored.connect_timeout_secs.map(i64::try_from).transpose()?)
        .bind(&stored.device_model)
        .bind(&stored.software_version)
        .bind(&stored.serial_number)
        .bind(stored.ssh_security.map(|value| value.to_string()))
        .bind(stored.linux_shell_flavor.map(|value| value.to_string()))
        .bind(stored.output_encoding.to_string())
        .bind(&stored.device_profile)
        .bind(i64::from(stored.enabled))
        .bind(serde_json::to_string(&stored.labels)?)
        .bind(normalize_vars_json(stored.vars.clone())?)
        .bind(timestamp)
        .bind(timestamp)
        .bind(rewrite_groups)
        .fetch_one(connection)
        .await?;
    Ok(revision)
}

async fn insert_memberships(
    connection: &mut sqlx::SqliteConnection,
    name: &str,
    groups: &[String],
    timestamp: i64,
) -> Result<()> {
    let names = serde_json::to_string(groups)?;
    sqlx::query(
        "INSERT INTO inventory_groups (name, description, created_at_ms, updated_at_ms)
         SELECT value, NULL, ?, ? FROM json_each(?) WHERE true
         ON CONFLICT(name) DO UPDATE SET updated_at_ms = excluded.updated_at_ms",
    )
    .bind(timestamp)
    .bind(timestamp)
    .bind(&names)
    .execute(&mut *connection)
    .await?;
    let inserted = sqlx::query(
        "INSERT INTO inventory_group_members (group_name, connection_name, created_at_ms)
         SELECT value, ?, ? FROM json_each(?)",
    )
    .bind(name)
    .bind(timestamp)
    .bind(names)
    .execute(&mut *connection)
    .await?;
    anyhow::ensure!(
        inserted.rows_affected() == groups.len() as u64,
        "incomplete membership update"
    );
    Ok(())
}

async fn check_rename(
    connection: &mut sqlx::SqliteConnection,
    source: &str,
    target: &str,
) -> Result<()> {
    let conflict: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connections WHERE name = ?)")
            .bind(target)
            .fetch_one(&mut *connection)
            .await?;
    anyhow::ensure!(!conflict, RenameError::NameConflict);
    let references = sqlx::query_scalar::<_, String>(
        "WITH plans AS (
            SELECT action_payload_json AS payload FROM schedules AS schedule
            WHERE owner_key IS NULL OR enabled = 1 OR timer_id IS NOT NULL
               OR EXISTS (SELECT 1 FROM schedule_runs WHERE schedule_id = schedule.id
                          AND status IN ('queued','running'))
         )
         SELECT connection_name FROM netfact_bindings
         UNION ALL SELECT json_extract(payload, '$.connection_name') FROM plans
            WHERE json_type(payload, '$.connection_name') = 'text'
         UNION ALL SELECT json_extract(payload, '$.target.connection_name') FROM plans
            WHERE json_type(payload, '$.target.connection_name') = 'text'
         UNION ALL SELECT item.value FROM plans, json_each(payload, '$.targets') AS item
            WHERE item.type = 'text'
         UNION ALL SELECT item.value FROM orchestration_templates,
            json_each(content, '$.stages') AS stage,
            json_each(CASE WHEN stage.type = 'object' THEN stage.value END, '$.jobs') AS job,
            json_each(CASE WHEN job.type = 'object' THEN job.value END, '$.targets') AS item
            WHERE item.type = 'text'",
    )
    .fetch_all(connection)
    .await?;
    let referenced = references.iter().any(|raw| {
        crate::domain::connection::safe_connection_name(raw)
            .is_ok_and(|name| name == source || name == target)
    });
    anyhow::ensure!(!referenced, RenameError::Referenced);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        SavedConnection, delete_connection, list_connections_by_groups_any,
        list_connections_by_labels_any, load_connection_raw, save_connection,
    };
    use crate::domain::connection::SshSecurityProfile;
    use crate::domain::device::DeviceEncoding;
    use crate::infrastructure::db;
    use anyhow::Result;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_connections_by_labels_any_matches_saved_labels() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;
        let left = "conn_store_label_left";
        let right = "conn_store_label_right";
        delete_connection(left).await?;
        delete_connection(right).await?;

        save_connection(
            left,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.41".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: Some(SshSecurityProfile::Balanced),
                linux_shell_flavor: None,
                output_encoding: DeviceEncoding::Gbk,
                device_profile: Some("linux".to_string()),
                enabled: true,
                labels: vec!["edge".to_string(), "prod".to_string()],
                vars: serde_json::json!({}),
                groups: vec![],
            },
        )?;
        save_connection(
            right,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.42".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: Some(SshSecurityProfile::Balanced),
                linux_shell_flavor: None,
                output_encoding: Default::default(),
                device_profile: Some("linux".to_string()),
                enabled: true,
                labels: vec!["core".to_string()],
                vars: serde_json::json!({}),
                groups: vec![],
            },
        )?;

        let items = list_connections_by_labels_any(&["edge".to_string(), "qa".to_string()]).await?;
        assert_eq!(items, vec![left.to_string()]);
        assert_eq!(
            load_connection_raw(left)?.output_encoding,
            DeviceEncoding::Gbk
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_connections_by_groups_any_matches_saved_groups() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;
        let left = "conn_store_group_left";
        let right = "conn_store_group_right";
        delete_connection(left).await?;
        delete_connection(right).await?;

        save_connection(
            left,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.51".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: Some(SshSecurityProfile::Balanced),
                linux_shell_flavor: None,
                output_encoding: Default::default(),
                device_profile: Some("linux".to_string()),
                enabled: true,
                labels: vec![],
                vars: serde_json::json!({}),
                groups: vec!["access".to_string(), "lab".to_string()],
            },
        )?;
        save_connection(
            right,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.52".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: Some(SshSecurityProfile::Balanced),
                linux_shell_flavor: None,
                output_encoding: Default::default(),
                device_profile: Some("linux".to_string()),
                enabled: true,
                labels: vec![],
                vars: serde_json::json!({}),
                groups: vec!["core".to_string()],
            },
        )?;

        let items = list_connections_by_groups_any(&[
            "access".into(),
            " core ".into(),
            "access".into(),
            "missing".into(),
        ])
        .await?;
        assert_eq!(items, vec![left.to_string(), right.to_string()]);
        Ok(())
    }
}
