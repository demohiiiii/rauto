use crate::infrastructure::db;
use crate::infrastructure::db::connection_store;
use anyhow::Result;
use sqlx::{QueryBuilder, Row, Sqlite, sqlite::SqliteRow};
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::domain::execution::{HistoryBinding, HistoryEntry};

pub async fn save_recording(
    binding: HistoryBinding<'_>,
    operation: &str,
    command_label: &str,
    mode: Option<&str>,
    record_level: &str,
    jsonl: &str,
) -> Result<HistoryEntry> {
    let ts_ms = now_ms();
    let connection_key = if let Some(name) = binding.connection_name {
        match connection_store::safe_connection_name(name) {
            Ok(v) => v,
            Err(_) => adhoc_connection_key(
                binding.host,
                binding.port,
                binding.username,
                binding.device_profile,
            ),
        }
    } else {
        adhoc_connection_key(
            binding.host,
            binding.port,
            binding.username,
            binding.device_profile,
        )
    };

    let op = slug(operation);
    let id = format!("{ts_ms}_{op}_{}", crate::infrastructure::runtime::new_id());
    let entry = HistoryEntry {
        id: id.clone(),
        ts_ms,
        connection_key: connection_key.clone(),
        connection_name: binding.connection_name.map(|s| s.to_string()),
        host: binding.host.to_string(),
        port: binding.port,
        username: binding.username.to_string(),
        device_profile: binding.device_profile.to_string(),
        operation: operation.to_string(),
        command_label: command_label.to_string(),
        mode: Some(match mode {
            Some(m) if !m.trim().is_empty() => m.to_string(),
            _ => "Enable".to_string(),
        }),
        record_level: record_level.to_string(),
        record_path: recording_locator(&id),
    };
    insert_history_entry(&entry, jsonl).await?;
    Ok(entry)
}

pub enum HistoryScope<'scope> {
    All,
    Saved(&'scope str),
    #[cfg(any(feature = "server", test))]
    Temporary(&'scope str, u16),
}

const METADATA: &str = "id, ts_ms, connection_key, connection_name, host, port, username,
    device_profile, operation, command_label, mode, record_level, record_path";

fn restrict_connection(query: &mut QueryBuilder<Sqlite>, name: &str) -> Result<()> {
    query
        .push(" AND connection_name IS NOT NULL AND connection_key = ")
        .push_bind(connection_store::safe_connection_name(name)?);
    Ok(())
}

pub async fn list_history(scope: HistoryScope<'_>, limit: usize) -> Result<Vec<HistoryEntry>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT ");
    query
        .push(METADATA)
        .push(" FROM history_entries WHERE record_jsonl <> ''");
    match scope {
        HistoryScope::All => {}
        HistoryScope::Saved(name) => restrict_connection(&mut query, name)?,
        #[cfg(any(feature = "server", test))]
        HistoryScope::Temporary(host, port) => {
            query
                .push(" AND connection_name IS NULL AND TRIM(host) = ")
                .push_bind(host.trim())
                .push(" COLLATE NOCASE AND port = ")
                .push_bind(i64::from(port));
        }
    }
    query.push(" ORDER BY ts_ms DESC, id DESC");
    if limit > 0 {
        query
            .push(" LIMIT ")
            .push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    }
    query
        .build()
        .try_map(row_to_history_entry)
        .fetch_all(db::pool())
        .await
        .map_err(Into::into)
}

#[cfg(any(feature = "server", test))]
pub async fn list_history_devices() -> Result<Vec<HistoryEntry>> {
    sqlx::query(
        r#"
            SELECT id, ts_ms, connection_key, connection_name, host, port, username,
                   device_profile, operation, command_label, mode, record_level, record_path
            FROM (
                SELECT id, ts_ms, connection_key, connection_name, host, port, username,
                       device_profile, operation, command_label, mode, record_level, record_path,
                       ROW_NUMBER() OVER (
                           PARTITION BY
                               CASE WHEN connection_name IS NULL THEN 0 ELSE 1 END,
                               CASE
                                   WHEN connection_name IS NULL THEN LOWER(TRIM(host))
                                   ELSE connection_name
                               END,
                               CASE WHEN connection_name IS NULL THEN port ELSE 0 END
                           ORDER BY ts_ms DESC, id DESC
                       ) AS device_rank
                FROM history_entries
                WHERE record_jsonl <> ''
            )
            WHERE device_rank = 1
            ORDER BY ts_ms DESC, id DESC
            "#,
    )
    .try_map(row_to_history_entry)
    .fetch_all(db::pool())
    .await
    .map_err(Into::into)
}

pub async fn recording(
    connection_name: Option<&str>,
    id: Option<&str>,
) -> Result<Option<(HistoryEntry, String)>> {
    let mut query = QueryBuilder::<Sqlite>::new("SELECT ");
    query
        .push(METADATA)
        .push(", record_jsonl FROM history_entries WHERE record_jsonl <> ''");
    if let Some(name) = connection_name {
        restrict_connection(&mut query, name)?;
    }
    if let Some(id) = id {
        query.push(" AND id = ").push_bind(id);
    } else {
        query.push(" ORDER BY ts_ms DESC, id DESC LIMIT 1");
    }
    let Some(row) = query.build().fetch_optional(db::pool()).await? else {
        return Ok(None);
    };
    let jsonl = row.try_get("record_jsonl")?;
    Ok(Some((row_to_history_entry(row)?, jsonl)))
}

pub async fn delete_history(connection_name: Option<&str>, id: &str) -> Result<bool> {
    let mut query = QueryBuilder::<Sqlite>::new("DELETE FROM history_entries WHERE id = ");
    query.push_bind(id);
    if let Some(name) = connection_name {
        restrict_connection(&mut query, name)?;
    }
    Ok(query.build().execute(db::pool()).await?.rows_affected() > 0)
}

async fn insert_history_entry(entry: &HistoryEntry, jsonl: &str) -> Result<()> {
    sqlx::query(
            r#"
            INSERT INTO history_entries (
                id, ts_ms, connection_key, connection_name, host, port, username,
                device_profile, operation, command_label, mode, record_level, record_path, record_jsonl
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&entry.id)
        .bind(entry.ts_ms as i64)
        .bind(&entry.connection_key)
        .bind(&entry.connection_name)
        .bind(&entry.host)
        .bind(i64::from(entry.port))
        .bind(&entry.username)
        .bind(&entry.device_profile)
        .bind(&entry.operation)
        .bind(&entry.command_label)
        .bind(&entry.mode)
        .bind(&entry.record_level)
        .bind(&entry.record_path)
        .bind(jsonl)
        .execute(db::pool())
        .await?;
    Ok(())
}

fn row_to_history_entry(row: SqliteRow) -> sqlx::Result<HistoryEntry> {
    Ok(HistoryEntry {
        id: row.try_get("id")?,
        ts_ms: u128::from(row.try_get::<u64, _>("ts_ms")?),
        connection_key: row.try_get("connection_key")?,
        connection_name: row.try_get("connection_name")?,
        host: row.try_get("host")?,
        port: row.try_get("port")?,
        username: row.try_get("username")?,
        device_profile: row.try_get("device_profile")?,
        operation: row.try_get("operation")?,
        command_label: row.try_get("command_label")?,
        mode: row.try_get("mode")?,
        record_level: row.try_get("record_level")?,
        record_path: row.try_get("record_path")?,
    })
}

fn recording_locator(id: &str) -> String {
    format!("sqlite://{}#history/{}", db::db_path().display(), id)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn adhoc_connection_key(host: &str, port: u16, username: &str, profile: &str) -> String {
    let s = format!("adhoc_{}_{}_{}_{}", host, port, username, profile);
    slug(&s)
}

fn slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    out.trim_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    async fn setup_test_db(test_name: &str) -> (db::TestDbPathGuard, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "rauto-session-history-{test_name}-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init()
            .await
            .expect("initialize session history test database");
        (guard, path)
    }

    async fn cleanup_test_db(guard: db::TestDbPathGuard, path: &Path) {
        db::close_test_db(path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[tokio::test]
    async fn temporary_connection_recordings_are_available_in_global_history() {
        let (guard, path) = setup_test_db("temporary").await;
        let entry = save_recording(
            HistoryBinding {
                connection_name: None,
                host: "192.0.2.20",
                port: 22,
                username: "audit-user",
                device_profile: "h3c_comware",
            },
            "config_fetch",
            "display current-configuration",
            Some("Enable"),
            "key-events-only",
            r#"{"ts_ms":1,"event":{"kind":"raw_chunk","data":"ok"}}"#,
        )
        .await
        .expect("save temporary connection history");

        assert!(entry.connection_name.is_none());
        assert!(entry.connection_key.starts_with("adhoc_"));
        let history = list_history(HistoryScope::All, 10)
            .await
            .expect("list global history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, entry.id);
        assert_eq!(
            recording(None, Some(&entry.id))
                .await
                .expect("load recording")
                .map(|(_, jsonl)| jsonl)
                .as_deref(),
            Some(r#"{"ts_ms":1,"event":{"kind":"raw_chunk","data":"ok"}}"#)
        );

        let other_temporary = save_recording(
            HistoryBinding {
                connection_name: None,
                host: "192.0.2.21",
                port: 2222,
                username: "audit-user",
                device_profile: "h3c_comware",
            },
            "show",
            "display version",
            Some("Enable"),
            "key-events-only",
            r#"{"ts_ms":2,"event":{"kind":"raw_chunk","data":"ok"}}"#,
        )
        .await
        .expect("save second temporary connection history");
        let saved = save_recording(
            HistoryBinding {
                connection_name: Some("edge-saved"),
                host: "192.0.2.22",
                port: 22,
                username: "audit-user",
                device_profile: "h3c_comware",
            },
            "exec",
            "display clock",
            Some("Enable"),
            "key-events-only",
            r#"{"ts_ms":3,"event":{"kind":"raw_chunk","data":"ok"}}"#,
        )
        .await
        .expect("save saved connection history");

        let temporary_history = list_history(HistoryScope::Temporary("192.0.2.20", 22), 10)
            .await
            .expect("list history for one temporary device");
        assert_eq!(temporary_history.len(), 1);
        assert_eq!(temporary_history[0].id, entry.id);

        let devices = list_history_devices().await.expect("list history devices");
        assert_eq!(devices.len(), 3);
        assert!(devices.iter().any(|device| device.id == entry.id));
        assert!(devices.iter().any(|device| device.id == other_temporary.id));
        assert!(devices.iter().any(|device| device.id == saved.id));

        assert!(
            recording(Some(&entry.connection_key), Some(&entry.id))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !delete_history(Some(&entry.connection_key), &entry.id)
                .await
                .unwrap()
        );
        assert!(!delete_history(Some("other"), &saved.id).await.unwrap());
        let wrong = saved.id.replacen('_', ".", 1);
        assert!(!delete_history(None, &wrong).await.unwrap());
        assert!(recording(None, Some(&wrong)).await.unwrap().is_none());
        assert_eq!(
            recording(Some("edge-saved"), None)
                .await
                .unwrap()
                .unwrap()
                .0
                .id,
            saved.id
        );
        assert!(delete_history(Some("edge-saved"), &saved.id).await.unwrap());
        assert!(recording(None, Some(&saved.id)).await.unwrap().is_none());

        cleanup_test_db(guard, &path).await;
    }
}
