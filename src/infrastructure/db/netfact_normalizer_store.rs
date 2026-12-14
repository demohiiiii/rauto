//! Immutable Rhai normalizers and local profile/format bindings in SQLite.
use super::pool;
use crate::domain::netfact::normalization::{self, Normalized, Normalizer, NormalizerBinding};
use anyhow::{Result, bail};
use sqlx::{Sqlite, Transaction};
use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;

pub async fn list() -> Result<Vec<Normalizer>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT definition_json FROM netfact_normalizers ORDER BY id,version")
            .fetch_all(pool())
            .await?;
    let mut entries = rows
        .into_iter()
        .map(|(json,)| serde_json::from_str(&json).map_err(Into::into))
        .collect::<Result<Vec<Normalizer>>>()?;
    for (normalizer, _) in normalization::bundled() {
        if !entries
            .iter()
            .any(|entry| entry.id == normalizer.id && entry.version == normalizer.version)
        {
            entries.push(normalizer);
        }
    }
    Ok(entries)
}

pub async fn get(id: &str, version: &str) -> Result<Option<Normalizer>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT definition_json FROM netfact_normalizers WHERE id=? AND version=?")
            .bind(id)
            .bind(version)
            .fetch_optional(pool())
            .await?;
    if let Some((json,)) = row {
        return Ok(Some(serde_json::from_str(&json)?));
    }
    Ok(normalization::bundled()
        .into_iter()
        .map(|(definition, _)| definition)
        .find(|definition| definition.id == id && definition.version == version))
}

pub async fn register(normalizer: Normalizer) -> Result<Normalizer> {
    normalizer.validate()?;
    if normalizer.id.starts_with("builtin.") {
        bail!("builtin normalizer identities are reserved");
    }
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<(String,)> =
        sqlx::query_as("SELECT definition_json FROM netfact_normalizers WHERE id=? AND version=?")
            .bind(&normalizer.id)
            .bind(&normalizer.version)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((json,)) = existing {
        if serde_json::from_str::<Normalizer>(&json)? != normalizer {
            bail!("normalizer version is immutable; register a new version");
        }
    } else {
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM netfact_normalizers")
            .fetch_one(&mut *tx)
            .await?;
        if count >= 128 {
            bail!("normalizer catalog supports at most 128 versions");
        }
        sqlx::query("INSERT INTO netfact_normalizers(id,version,definition_json) VALUES(?,?,?)")
            .bind(&normalizer.id)
            .bind(&normalizer.version)
            .bind(serde_json::to_string(&normalizer)?)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(normalizer)
}

pub async fn bind(binding: NormalizerBinding) -> Result<NormalizerBinding> {
    binding.validate()?;
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    // Materialize a bundled definition only when explicitly selected.
    if let Some((normalizer, _)) = normalization::bundled()
        .into_iter()
        .find(|(n, _)| n.id == binding.normalizer_id && n.version == binding.version)
    {
        sqlx::query(
            "INSERT OR IGNORE INTO netfact_normalizers(id,version,definition_json) VALUES(?,?,?)",
        )
        .bind(&normalizer.id)
        .bind(&normalizer.version)
        .bind(serde_json::to_string(&normalizer)?)
        .execute(&mut *tx)
        .await?;
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM netfact_normalizers WHERE id=? AND version=?)",
    )
    .bind(&binding.normalizer_id)
    .bind(&binding.version)
    .fetch_one(&mut *tx)
    .await?;
    if !exists {
        bail!("normalizer version not found");
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM netfact_normalizer_bindings WHERE profile=? AND format=?)",
    )
    .bind(&binding.profile)
    .bind(&binding.format)
    .fetch_one(&mut *tx)
    .await?;
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM netfact_normalizer_bindings")
        .fetch_one(&mut *tx)
        .await?;
    if !exists && count >= 4096 {
        bail!("normalizer binding limit exceeded");
    }
    sqlx::query("INSERT INTO netfact_normalizer_bindings(profile,format,normalizer_id,version) VALUES(?,?,?,?) ON CONFLICT(profile,format) DO UPDATE SET normalizer_id=excluded.normalizer_id,version=excluded.version")
        .bind(&binding.profile).bind(&binding.format).bind(&binding.normalizer_id).bind(&binding.version)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(binding)
}

pub async fn bindings() -> Result<Vec<NormalizerBinding>> {
    let rows: Vec<(String,String,String,String)> = sqlx::query_as("SELECT profile,format,normalizer_id,version FROM netfact_normalizer_bindings ORDER BY profile,format")
        .fetch_all(pool()).await?;
    let mut entries: Vec<_> = rows
        .into_iter()
        .map(
            |(profile, format, normalizer_id, version)| NormalizerBinding {
                profile,
                format,
                normalizer_id,
                version,
            },
        )
        .collect();
    for (_, defaults) in normalization::bundled() {
        for binding in defaults {
            if !entries
                .iter()
                .any(|b| b.profile == binding.profile && b.format == binding.format)
            {
                entries.push(binding);
            }
        }
    }
    Ok(entries)
}

pub(crate) async fn resolve(
    tx: &mut Transaction<'_, Sqlite>,
    profile: &str,
    format: &str,
) -> Result<Normalizer> {
    let row: Option<(String,)> = sqlx::query_as("SELECT n.definition_json FROM netfact_normalizers n JOIN netfact_normalizer_bindings b ON b.normalizer_id=n.id AND b.version=n.version WHERE b.profile=? AND b.format=?")
        .bind(profile).bind(format).fetch_optional(&mut **tx).await?;
    if let Some((json,)) = row {
        return Ok(serde_json::from_str(&json)?);
    }
    normalization::bundled()
        .into_iter()
        .find(|(_, bindings)| {
            bindings
                .iter()
                .any(|b| b.profile == profile && b.format == format)
        })
        .map(|(normalizer, _)| normalizer)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no rauto normalizer bound for profile '{profile}' and format '{format}'"
            )
        })
}

pub async fn convert(
    normalizer: Normalizer,
    profile: String,
    format: String,
    content: String,
) -> Result<Normalized> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let permit = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        SLOTS
            .get_or_init(|| Arc::new(Semaphore::new(4)))
            .clone()
            .acquire_owned(),
    )
    .await??;
    tokio::task::spawn_blocking(move || {
        // Cancellation of the caller must not release capacity before execution stops.
        let _permit = permit;
        normalization::normalize(&normalizer, &profile, &format, &content)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::db;

    #[tokio::test]
    async fn versions_are_immutable_and_bindings_survive_database_reopen() {
        let path = std::env::temp_dir().join(format!(
            "rauto-normalizers-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        let definition = Normalizer {
            dataset_id: None,
            id: "vendor.interface".into(),
            version: "1".into(),
            textfsm: None,
            script: "fn normalize(input) { #{data: input.rows} }".into(),
            complete: true,
        };
        register(definition.clone()).await.unwrap();
        register(definition.clone()).await.unwrap();
        let mut changed = definition.clone();
        changed.complete = false;
        assert!(register(changed.clone()).await.is_err());
        let binding = NormalizerBinding {
            profile: "fortinet".into(),
            format: "interfaces-json".into(),
            normalizer_id: definition.id.clone(),
            version: definition.version.clone(),
        };
        bind(binding.clone()).await.unwrap();
        let mut tx = pool().begin().await.unwrap();
        assert_eq!(
            resolve(&mut tx, "fortinet", "interfaces-json")
                .await
                .unwrap(),
            definition
        );
        tx.rollback().await.unwrap();
        changed.version = "2".into();
        register(changed.clone()).await.unwrap();
        bind(NormalizerBinding {
            version: "2".into(),
            ..binding
        })
        .await
        .unwrap();
        db::close_test_db(&path).await;
        db::init().await.unwrap();
        let mut tx = pool().begin().await.unwrap();
        assert_eq!(
            resolve(&mut tx, "fortinet", "interfaces-json")
                .await
                .unwrap(),
            changed
        );
        assert!(resolve(&mut tx, "other", "interfaces-json").await.is_err());
        tx.rollback().await.unwrap();
        db::close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
