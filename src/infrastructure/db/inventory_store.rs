pub use crate::domain::connection::InventoryGroup;
use crate::domain::connection::{
    normalize_name_list, normalize_optional_text, normalize_simple_name,
};
use crate::infrastructure::db;
use anyhow::{Result, ensure};
use sqlx::Row;
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn list_groups() -> Result<Vec<InventoryGroup>> {
    db::run_sync(async {
        let rows = sqlx::query(
            r#"
            SELECT name, description
            FROM inventory_groups
            ORDER BY name ASC
            "#,
        )
        .fetch_all(db::pool())
        .await?;

        let mut groups = Vec::with_capacity(rows.len());
        for row in rows {
            let name = row.get::<String, _>("name");
            groups.push(build_group(&name, row).await?);
        }
        Ok(groups)
    })
}

pub fn get_group(name: &str) -> Result<Option<InventoryGroup>> {
    let safe_name = normalize_inventory_name(name)?;
    db::run_sync(async move {
        let row = sqlx::query(
            r#"
            SELECT name, description
            FROM inventory_groups
            WHERE name = ?
            "#,
        )
        .bind(&safe_name)
        .fetch_optional(db::pool())
        .await?;

        match row {
            Some(row) => Ok(Some(build_group(&safe_name, row).await?)),
            None => Ok(None),
        }
    })
}

pub fn upsert_group(name: &str, group: &InventoryGroup) -> Result<()> {
    let safe_name = normalize_inventory_name(name)?;
    let description = empty_to_none(group.description.clone());
    let hosts = BTreeSet::from_iter(normalize_string_list(&group.hosts)?);
    let now = now_ms() as i64;

    db::run_sync(async move {
        let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        let previous = members(&mut transaction, &safe_name).await?;

        sqlx::query(
            r#"
            INSERT INTO inventory_groups (name, description, created_at_ms, updated_at_ms)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(name) DO UPDATE SET
                description = excluded.description,
                updated_at_ms = excluded.updated_at_ms
            "#,
        )
        .bind(&safe_name)
        .bind(&description)
        .bind(now)
        .bind(now)
        .execute(&mut *transaction)
        .await?;

        for name in previous.difference(&hosts) {
            sqlx::query(
                "DELETE FROM inventory_group_members WHERE group_name = ? AND connection_name = ?",
            )
            .bind(&safe_name)
            .bind(name)
            .execute(&mut *transaction)
            .await?;
        }
        for name in hosts.difference(&previous) {
            let inserted = sqlx::query(
                "INSERT INTO inventory_group_members (group_name, connection_name, created_at_ms)
                 SELECT ?, name, ? FROM connections WHERE name = ?",
            )
            .bind(&safe_name)
            .bind(now)
            .bind(name)
            .execute(&mut *transaction)
            .await?;
            ensure!(
                inserted.rows_affected() == 1,
                "saved connection '{}' not found",
                name
            );
        }
        advance_members(&mut transaction, previous.symmetric_difference(&hosts)).await?;
        transaction.commit().await?;
        Ok(())
    })
}

pub fn delete_group(name: &str) -> Result<bool> {
    let safe_name = normalize_inventory_name(name)?;
    db::run_sync(async move {
        let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        let previous = members(&mut transaction, &safe_name).await?;
        let rows = sqlx::query("DELETE FROM inventory_groups WHERE name = ?")
            .bind(&safe_name)
            .execute(&mut *transaction)
            .await?
            .rows_affected();
        advance_members(&mut transaction, previous.iter()).await?;
        transaction.commit().await?;
        Ok(rows > 0)
    })
}

async fn members(connection: &mut sqlx::SqliteConnection, group: &str) -> Result<BTreeSet<String>> {
    Ok(sqlx::query_scalar(
        "SELECT connection_name FROM inventory_group_members WHERE group_name = ?",
    )
    .bind(group)
    .fetch_all(connection)
    .await?
    .into_iter()
    .collect())
}

async fn advance_members<'a>(
    connection: &mut sqlx::SqliteConnection,
    names: impl Iterator<Item = &'a String>,
) -> Result<()> {
    let mut changed = false;
    for name in names {
        sqlx::query("UPDATE connections SET revision = revision + 1 WHERE name = ?")
            .bind(name)
            .execute(&mut *connection)
            .await?;
        changed = true;
    }
    if changed {
        db::inventory_catalog::advance(connection).await?;
    }
    Ok(())
}

async fn build_group(name: &str, row: sqlx::sqlite::SqliteRow) -> Result<InventoryGroup> {
    Ok(InventoryGroup {
        name: name.to_string(),
        description: row.try_get("description")?,
        hosts: group_host_names(name).await?,
    })
}

async fn group_host_names(group_name: &str) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT connection_name FROM inventory_group_members WHERE group_name = ? ORDER BY connection_name ASC",
    )
    .bind(group_name)
    .fetch_all(db::pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| row.get::<String, _>("connection_name"))
        .collect())
}

fn normalize_inventory_name(raw: &str) -> Result<String> {
    normalize_simple_name(raw).map_err(Into::into)
}

fn normalize_string_list(values: &[String]) -> Result<Vec<String>> {
    normalize_name_list(values).map_err(Into::into)
}

fn empty_to_none(value: Option<String>) -> Option<String> {
    normalize_optional_text(value)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::{InventoryGroup, get_group, list_groups};
    use crate::infrastructure::db;
    use crate::infrastructure::db::connection_store::{SavedConnection, save_connection};
    use anyhow::Result;
    use serde_json::json;

    fn sample_connection(
        host: &str,
        groups: Vec<&str>,
        vars: serde_json::Value,
    ) -> SavedConnection {
        SavedConnection {
            credential_id: None,
            host: Some(host.to_string()),
            port: Some(22),
            connect_timeout_secs: None,
            device_model: None,
            software_version: None,
            device_profile: Some("linux".into()),
            enabled: true,
            labels: vec!["edge".into()],
            vars,
            groups: groups.into_iter().map(|item| item.to_string()).collect(),
            ssh_security: None,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
        }
    }

    #[test]
    fn inventory_revisions_follow_membership_differences_and_rollback() -> Result<()> {
        let _guard = db::isolated_test_db();
        db::init_sync()?;
        let mut data = sample_connection("192.0.2.1", vec![], json!({}));
        for name in ["a", "b", "c"] {
            save_connection(name, &data)?;
        }
        let revisions = || {
            db::run_sync(async {
                Ok(sqlx::query_as::<_, (i64, i64, i64, i64)>(
                    "SELECT catalog_revision,
                 (SELECT revision FROM connections WHERE name='a'),
                 (SELECT revision FROM connections WHERE name='b'),
                 (SELECT revision FROM connections WHERE name='c') FROM inventory_catalog",
                )
                .fetch_one(db::pool())
                .await?)
            })
        };
        data.vars = json!({"private":"unpublished"});
        save_connection("a", &data)?;
        assert_eq!(revisions()?, (3, 1, 1, 1));
        let edit = |hosts: &[&str]| {
            super::upsert_group(
                "lab",
                &InventoryGroup {
                    name: "lab".into(),
                    description: None,
                    hosts: hosts.iter().map(|name| name.to_string()).collect(),
                },
            )
        };
        edit(&["b", "a"])?;
        edit(&["a", "b", "a"])?;
        assert_eq!(revisions()?, (4, 2, 2, 1));
        assert!(edit(&["c", "missing"]).is_err());
        assert_eq!(get_group("lab")?.unwrap().hosts, ["a", "b"]);
        assert_eq!(revisions()?, (4, 2, 2, 1));
        edit(&["b", "c"])?;
        assert_eq!(revisions()?, (5, 3, 2, 2));
        super::delete_group("lab")?;
        assert_eq!(revisions()?, (6, 3, 3, 3));
        Ok(())
    }

    #[cfg(feature = "server")]
    #[test]
    fn inventory_rename_rejects_explicit_automation_targets() -> Result<()> {
        use db::connection_store::rename_connection;
        let _guard = db::isolated_test_db();
        db::init_sync()?;
        let data = sample_connection("192.0.2.1", vec!["lab"], json!({}));
        save_connection("edge", &data)?;
        db::run_sync(async {
            sqlx::query(r#"INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms)
                VALUES('job','job','0 0 * * *','UTC','config_fetch','{"targets":["edge.toml"]}',1,1)"#).execute(db::pool()).await?;
            sqlx::query("UPDATE schedules SET enabled=0")
                .execute(db::pool())
                .await?;
            Ok(())
        })?;
        assert!(rename_connection("edge", "core", &data).is_err());
        db::run_sync(async {
            sqlx::query("DELETE FROM schedules")
                .execute(db::pool())
                .await?;
            sqlx::query(r#"INSERT INTO orchestration_templates VALUES('job','{"stages":[{"jobs":[{"targets":[" core.toml "]}]}]}',1,1)"#).execute(db::pool()).await?;
            Ok(())
        })?;
        assert!(rename_connection("edge", "core", &data).is_err());
        assert_eq!(get_group("lab")?.unwrap().hosts, ["edge"]);
        db::run_sync(async {
            sqlx::query(r#"UPDATE orchestration_templates SET content='{"stages":[{"jobs":[{"action":{"workflow_vars":{"targets":["edge"]}}}]}]}'"#)
                .execute(db::pool()).await?;
            Ok(())
        })?;
        rename_connection("edge", "core", &data)?;
        Ok(())
    }

    #[cfg(feature = "server")]
    #[test]
    fn inventory_rename_ignores_detached_collection_only_after_work_finishes() -> Result<()> {
        use db::connection_store::{RenameError, rename_connection};
        let _guard = db::isolated_test_db();
        db::init_sync()?;
        let data = sample_connection("192.0.2.1", vec![], json!({}));
        save_connection("edge", &data)?;
        db::run_sync(async {
            sqlx::raw_sql(r#"
                INSERT INTO netfact_sinks(id,config_json,enabled,registration_id) VALUES('s','{}',1,'r');
                INSERT INTO netfact_bindings VALUES('s','edge','running','{}',1);
                INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms,owner_key)
                VALUES('job','job','0 0 * * *','UTC','netfact_collect','{"target":{"connection_name":"edge"}}',1,1,json_array('device','s','edge','running'));
                INSERT INTO schedule_runs(id,schedule_id,trigger_type,scheduled_for_ms,status,created_at_ms)
                VALUES('run','job','cron',1,'running',1);
            "#).execute(db::pool()).await?;
            Ok(())
        })?;
        let blocked = || {
            matches!(
                rename_connection("edge", "core", &data)
                    .unwrap_err()
                    .downcast_ref::<RenameError>(),
                Some(RenameError::Referenced)
            )
        };
        assert!(blocked());
        assert!(db::run_sync(db::netfact_rule_store::inherit(
            "s", "edge", "running"
        ))?);
        assert!(blocked());
        db::run_sync(async {
            sqlx::query("UPDATE schedule_runs SET status='success'")
                .execute(db::pool())
                .await?;
            Ok(())
        })?;
        rename_connection("edge", "core", &data)?;
        Ok(())
    }

    #[cfg(feature = "server")]
    #[test]
    fn inventory_rename_is_atomic_and_serializes_competing_writers() -> Result<()> {
        use db::connection_store::{delete_connection, load_connection_raw, rename_connection};
        let _guard = db::isolated_test_db();
        db::init_sync()?;
        let data = sample_connection("192.0.2.1", vec!["lab"], json!({}));
        save_connection("edge", &data)?;
        save_connection("occupied", &data)?;
        let identity = |name: &str| {
            db::run_sync(async {
                Ok(sqlx::query_as::<_, (String,i64,i64)>(
                "SELECT connection_id, revision, catalog_revision FROM connections CROSS JOIN inventory_catalog WHERE name=?",
            ).bind(name).fetch_one(db::pool()).await?)
            })
        };
        let initial = identity("edge")?;
        assert_ne!(identity("occupied")?.0, initial.0);
        assert!(rename_connection("edge", "occupied", &data).is_err());
        let mut invalid = data.clone();
        invalid.credential_id = Some("missing".into());
        assert!(rename_connection("edge", "new", &invalid).is_err());
        assert_eq!(identity("edge")?, initial);
        assert_eq!(load_connection_raw("edge")?.groups, ["lab"]);
        assert!(load_connection_raw("new").is_err());
        let barrier = std::sync::Barrier::new(2);
        let path = db::db_path();
        let results = std::thread::scope(|scope| {
            let writers = ["east", "west"].map(|target| {
                let path = path.clone();
                let data = &data;
                let barrier = &barrier;
                scope.spawn(move || {
                    let _guard = db::override_test_db_path(path);
                    barrier.wait();
                    rename_connection("edge", target, data).ok().map(|_| target)
                })
            });
            writers.map(|writer| writer.join().unwrap())
        });
        let winners: Vec<_> = results.into_iter().flatten().collect();
        assert_eq!(winners.len(), 1);
        let winner = winners[0];
        assert_eq!(identity(winner)?, (initial.0.clone(), 2, 3));
        assert_eq!(load_connection_raw(winner)?.groups, ["lab"]);
        delete_connection(winner)?;
        save_connection(winner, &data)?;
        let recreated = identity(winner)?;
        assert_ne!(recreated.0, initial.0);
        assert_eq!((recreated.1, recreated.2), (1, 5));
        Ok(())
    }

    #[test]
    fn inventory_group_json_ignores_legacy_vars() -> Result<()> {
        let group: InventoryGroup = serde_json::from_value(json!({
            "name": "access",
            "description": "access layer",
            "vars": {"role": "access"},
            "hosts": ["edge-01"]
        }))?;
        let value = serde_json::to_value(group)?;

        assert!(value.get("vars").is_none());
        Ok(())
    }

    #[test]
    fn inventory_group_crud_roundtrip() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;
        save_connection(
            "edge-01",
            &sample_connection("10.0.0.1", vec![], json!({"site":"a"})),
        )?;
        save_connection(
            "edge-02",
            &sample_connection("10.0.0.2", vec![], json!({"site":"b"})),
        )?;

        super::upsert_group(
            "access",
            &InventoryGroup {
                name: "access".into(),
                description: Some("access layer".into()),
                hosts: vec!["edge-02".into(), "edge-01".into()],
            },
        )?;

        let all = list_groups()?;
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "access");
        assert_eq!(all[0].hosts, vec!["edge-01", "edge-02"]);

        let one = get_group("access")?.expect("group should exist");
        assert_eq!(one.description.as_deref(), Some("access layer"));
        assert_eq!(one.hosts, vec!["edge-01", "edge-02"]);

        assert!(super::delete_group("access")?);
        assert!(get_group("access")?.is_none());
        Ok(())
    }

    #[test]
    fn upsert_group_rejects_unknown_saved_connection() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init_sync()?;

        let err = super::upsert_group(
            "core",
            &InventoryGroup {
                name: "core".into(),
                description: None,
                hosts: vec!["missing-conn".into()],
            },
        )
        .expect_err("should reject missing saved connection");
        assert!(
            err.to_string()
                .contains("saved connection 'missing-conn' not found")
        );

        Ok(())
    }
}
