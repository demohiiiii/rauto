use crate::infrastructure::db;
use anyhow::{Result, anyhow};
use sqlx::Row;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) mod helpers;
use self::helpers::{parse_device_encoding, parse_linux_shell_flavor, parse_ssh_security_profile};
use crate::domain::connection::{
    SshSecurityProfile, normalize_labels_json, normalize_name_list, normalize_vars_json,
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

pub fn list_connections() -> Result<Vec<String>> {
    db::run_sync(async {
        let rows = sqlx::query("SELECT name FROM connections ORDER BY name ASC")
            .fetch_all(db::pool())
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| row.get::<String, _>("name"))
            .collect())
    })
}

pub fn list_connections_by_endpoint(host: &str, port: u16) -> Result<Vec<String>> {
    let host = host.trim().to_string();
    db::run_sync(async move {
        let rows = sqlx::query(
            r#"
            SELECT name
            FROM connections
            WHERE TRIM(host) = ? COLLATE NOCASE AND COALESCE(port, 22) = ?
            ORDER BY name ASC
            "#,
        )
        .bind(host)
        .bind(i64::from(port))
        .fetch_all(db::pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| row.get::<String, _>("name"))
            .collect())
    })
}

pub fn list_connections_by_labels_any(labels: &[String]) -> Result<Vec<String>> {
    let mut required = labels
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| item.to_string())
        .collect::<Vec<_>>();
    required.sort();
    required.dedup();
    if required.is_empty() {
        return Ok(Vec::new());
    }

    db::run_sync(async move {
        let rows = sqlx::query("SELECT name, labels_json FROM connections ORDER BY name ASC")
            .fetch_all(db::pool())
            .await?;
        let mut names = Vec::new();
        for row in rows {
            let name = row.get::<String, _>("name");
            let parsed = parse_labels_json(
                row.try_get::<Option<String>, _>("labels_json")?
                    .unwrap_or_else(|| "[]".to_string()),
            )?;
            if required
                .iter()
                .any(|wanted| parsed.iter().any(|label| label == wanted))
            {
                names.push(name);
            }
        }
        Ok(names)
    })
}

pub fn list_connections_by_groups_any(groups: &[String]) -> Result<Vec<String>> {
    let mut required = groups
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| item.to_string())
        .collect::<Vec<_>>();
    required.sort();
    required.dedup();
    if required.is_empty() {
        return Ok(Vec::new());
    }

    db::run_sync(async move {
        let mut names = Vec::new();
        for group in required {
            let rows = sqlx::query(
                r#"
                SELECT connection_name
                FROM inventory_group_members
                WHERE group_name = ?
                ORDER BY connection_name ASC
                "#,
            )
            .bind(group)
            .fetch_all(db::pool())
            .await?;
            for row in rows {
                names.push(row.get::<String, _>("connection_name"));
            }
        }
        names.sort();
        names.dedup();
        Ok(names)
    })
}

pub fn load_connection_raw(name: &str) -> Result<SavedConnection> {
    find_connection_raw(name)?.ok_or_else(|| anyhow!("saved connection '{name}' not found"))
}

pub fn find_connection_raw(name: &str) -> Result<Option<SavedConnection>> {
    let safe = safe_connection_name(name)?;
    db::run_sync(async move {
        let Some(row) = sqlx::query(
            r#"
            SELECT host, credential_id, port, connect_timeout_secs, device_model, software_version,
                   ssh_security, linux_shell_flavor, output_encoding, device_profile,
                   enabled, labels_json, vars_json
            FROM connections
            WHERE name = ?
            "#,
        )
        .bind(&safe)
        .fetch_optional(db::pool())
        .await?
        else {
            return Ok(None);
        };
        let groups = load_connection_groups_async(&safe).await?;

        Ok(Some(SavedConnection {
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
            groups,
        }))
    })
}

pub fn save_connection(name: &str, data: &SavedConnection) -> Result<PathBuf> {
    let safe = safe_connection_name(name)?;
    persist_connection(&safe, &safe, data)?;
    Ok(db::db_path())
}

#[cfg(feature = "server")]
pub fn rename_connection(source: &str, target: &str, data: &SavedConnection) -> Result<PathBuf> {
    persist_connection(
        &safe_connection_name(source)?,
        &safe_connection_name(target)?,
        data,
    )?;
    Ok(db::db_path())
}

pub fn delete_connection(name: &str) -> Result<bool> {
    let safe = safe_connection_name(name)?;
    db::run_sync(async move {
        let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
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
    })
}

pub fn has_saved_password(data: &SavedConnection) -> bool {
    data.credential_id
        .as_deref()
        .and_then(|id| crate::infrastructure::db::device_credential_store::get_credential(id).ok())
        .is_some_and(|credential| credential.has_password)
}

pub fn has_saved_enable_password(data: &SavedConnection) -> bool {
    data.credential_id
        .as_deref()
        .and_then(|id| crate::infrastructure::db::device_credential_store::get_credential(id).ok())
        .is_some_and(|credential| credential.has_enable_password)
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

fn persist_connection(source: &str, name: &str, data: &SavedConnection) -> Result<()> {
    validate_persisted_port(data.port)?;
    validate_persisted_connect_timeout(data.connect_timeout_secs)?;
    let groups = normalize_name_list(&data.groups)?;

    let timestamp = now_ms()?;
    db::run_sync(async move {
        let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        let previous = sqlx::query_as::<_, (i64, Option<String>)>(
            "SELECT revision, credential_id FROM connections WHERE name = ?",
        )
        .bind(source)
        .fetch_optional(&mut *transaction)
        .await?;
        let renamed = source != name;
        if renamed {
            anyhow::ensure!(previous.is_some(), RenameError::NotFound);
            check_rename(&mut transaction, source, name).await?;
        }
        let old_groups = sqlx::query_scalar::<_, String>(
            "SELECT group_name FROM inventory_group_members WHERE connection_name = ? ORDER BY group_name",
        ).bind(source).fetch_all(&mut *transaction).await?;
        let rewrite_groups = renamed || old_groups != groups;
        if rewrite_groups {
            sqlx::query("DELETE FROM inventory_group_members WHERE connection_name = ?")
                .bind(source)
                .execute(&mut *transaction)
                .await?;
        }
        if renamed {
            sqlx::query("UPDATE connections SET name = ? WHERE name = ?")
                .bind(name)
                .bind(source)
                .execute(&mut *transaction)
                .await?;
        }

        let revision =
            upsert_connection_row(&mut transaction, name, data, timestamp, rewrite_groups).await?;
        if rewrite_groups {
            insert_memberships(&mut transaction, name, &groups, timestamp).await?;
        }
        if previous.as_ref().map(|(revision, _)| *revision) != Some(revision) {
            db::inventory_catalog::advance(&mut transaction).await?;
        }
        if previous.and_then(|(_, binding)| binding) != data.credential_id {
            db::inventory_catalog::advance_credentials(&mut transaction).await?;
        }
        transaction.commit().await?;
        Ok(())
    })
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
                name, host, credential_id, port, connect_timeout_secs, device_model, software_version,
                ssh_security, linux_shell_flavor, output_encoding, device_profile, enabled, labels_json,
                vars_json, created_at_ms, updated_at_ms
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(name) DO UPDATE SET
                revision = revision + (? OR host IS NOT excluded.host OR port IS NOT excluded.port
                    OR device_model IS NOT excluded.device_model
                    OR software_version IS NOT excluded.software_version
                    OR device_profile IS NOT excluded.device_profile
                    OR enabled IS NOT excluded.enabled OR labels_json IS NOT excluded.labels_json),
                host = excluded.host,
                credential_id = excluded.credential_id,
                port = excluded.port,
                connect_timeout_secs = excluded.connect_timeout_secs,
                device_model = excluded.device_model,
                software_version = excluded.software_version,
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
        .bind(stored.ssh_security.map(|value| value.to_string()))
        .bind(stored.linux_shell_flavor.map(|value| value.to_string()))
        .bind(stored.output_encoding.to_string())
        .bind(&stored.device_profile)
        .bind(i64::from(stored.enabled))
        .bind(normalize_labels_json(&stored.labels)?)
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
    for group_name in groups {
        sqlx::query(
            "INSERT INTO inventory_groups (name, description, created_at_ms, updated_at_ms)
                     VALUES (?, NULL, ?, ?)
                     ON CONFLICT(name) DO UPDATE SET updated_at_ms = excluded.updated_at_ms",
        )
        .bind(group_name)
        .bind(timestamp)
        .bind(timestamp)
        .execute(&mut *connection)
        .await?;

        sqlx::query(
            "INSERT INTO inventory_group_members (group_name, connection_name, created_at_ms)
                     VALUES (?, ?, ?)",
        )
        .bind(group_name)
        .bind(name)
        .bind(timestamp)
        .execute(&mut *connection)
        .await?;
    }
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

fn now_ms() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

async fn load_connection_groups_async(name: &str) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT group_name FROM inventory_group_members WHERE connection_name = ? ORDER BY group_name ASC",
    )
    .bind(name)
    .fetch_all(db::pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| row.get::<String, _>("group_name"))
        .collect())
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

    #[test]
    fn list_connections_by_labels_any_matches_saved_labels() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;
        let left = "conn_store_label_left";
        let right = "conn_store_label_right";
        let _ = delete_connection(left);
        let _ = delete_connection(right);

        save_connection(
            left,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.41".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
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

        let items = list_connections_by_labels_any(&["edge".to_string(), "qa".to_string()])?;
        assert_eq!(items, vec![left.to_string()]);
        assert_eq!(
            load_connection_raw(left)?.output_encoding,
            DeviceEncoding::Gbk
        );
        Ok(())
    }

    #[test]
    fn list_connections_by_groups_any_matches_saved_groups() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;
        let left = "conn_store_group_left";
        let right = "conn_store_group_right";
        let _ = delete_connection(left);
        let _ = delete_connection(right);

        save_connection(
            left,
            &SavedConnection {
                credential_id: None,
                host: Some("192.0.2.51".to_string()),
                port: Some(22),
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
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

        let items = list_connections_by_groups_any(&["access".to_string(), "core".to_string()])?;
        assert_eq!(items, vec![left.to_string(), right.to_string()]);
        Ok(())
    }
}
