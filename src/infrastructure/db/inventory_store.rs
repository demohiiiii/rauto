pub use crate::domain::connection::InventoryGroup;
use crate::domain::connection::{
    normalize_name_list, normalize_optional_text, normalize_simple_name,
};
use crate::infrastructure::db;
use anyhow::{Result, ensure};
use futures_util::TryStreamExt;
use sqlx::{QueryBuilder, Sqlite};
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error)]
#[error("saved connection '{0}' not found")]
pub(crate) struct UnknownMember(String);

#[cfg(feature = "server")]
mod labels;
#[cfg(feature = "server")]
pub(crate) use labels::{list_labels, replace_label_hosts};

pub async fn list_groups() -> Result<Vec<InventoryGroup>> {
    read_groups(None).await
}

pub async fn get_group(name: &str) -> Result<Option<InventoryGroup>> {
    let name = normalize_simple_name(name)?;
    Ok(read_groups(Some(&[name])).await?.pop())
}

pub(crate) async fn read_groups(names: Option<&[String]>) -> Result<Vec<InventoryGroup>> {
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT groups.name, groups.description, members.connection_name
         FROM inventory_groups AS groups
         LEFT JOIN inventory_group_members AS members ON members.group_name = groups.name",
    );
    if let Some(names) = names {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        query
            .push(" WHERE groups.name IN (SELECT value FROM json_each(")
            .push_bind(serde_json::to_string(names)?)
            .push("))");
    }
    let mut rows = query
        .push(" ORDER BY groups.name, members.connection_name")
        .build_query_as::<(String, Option<String>, Option<String>)>()
        .fetch(db::pool());
    let mut groups: Vec<InventoryGroup> = Vec::new();
    while let Some((name, description, host)) = rows.try_next().await? {
        if let Some(group) = groups.last_mut().filter(|group| group.name == name) {
            group.hosts.extend(host);
        } else {
            groups.push(InventoryGroup {
                name,
                description,
                hosts: host.into_iter().collect(),
            });
        }
    }
    Ok(groups)
}

pub async fn upsert_group(name: &str, group: &InventoryGroup) -> Result<InventoryGroup> {
    let safe_name = normalize_simple_name(name)?;
    let description = normalize_optional_text(group.description.clone());
    let hosts = BTreeSet::from_iter(normalize_name_list(&group.hosts)?);
    let now = chrono::Utc::now().timestamp_millis();

    let mut transaction = db::begin_catalog_write().await?;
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

    if previous != hosts {
        let requested = serde_json::to_string(&hosts)?;
        let missing: Option<String> = sqlx::query_scalar(
            "SELECT value FROM json_each(?) WHERE NOT EXISTS
                 (SELECT 1 FROM connections WHERE name = value) ORDER BY value LIMIT 1",
        )
        .bind(&requested)
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(name) = missing {
            return Err(UnknownMember(name).into());
        }
        sqlx::query(
            "DELETE FROM inventory_group_members WHERE group_name = ?
                         AND connection_name NOT IN (SELECT value FROM json_each(?))",
        )
        .bind(&safe_name)
        .bind(&requested)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO inventory_group_members (group_name, connection_name, created_at_ms)
                         SELECT ?, value, ? FROM json_each(?) WHERE true
                         ON CONFLICT(group_name, connection_name) DO NOTHING",
        )
        .bind(&safe_name)
        .bind(now)
        .bind(&requested)
        .execute(&mut *transaction)
        .await?;
        advance_members(&mut transaction, previous.symmetric_difference(&hosts)).await?;
    }
    transaction.commit().await?;
    Ok(InventoryGroup {
        name: safe_name,
        description,
        hosts: hosts.into_iter().collect(),
    })
}

pub async fn delete_group(name: &str) -> Result<bool> {
    let safe_name = normalize_simple_name(name)?;
    let mut transaction = db::begin_catalog_write().await?;
    let previous = members(&mut transaction, &safe_name).await?;
    let rows = sqlx::query("DELETE FROM inventory_groups WHERE name = ?")
        .bind(&safe_name)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    advance_members(&mut transaction, previous.iter()).await?;
    transaction.commit().await?;
    Ok(rows > 0)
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
    let names: Vec<_> = names.collect();
    if names.is_empty() {
        return Ok(());
    }
    let updated = sqlx::query(
        "UPDATE connections SET revision = revision + 1
                               WHERE name IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(&names)?)
    .execute(&mut *connection)
    .await?;
    ensure!(
        updated.rows_affected() == names.len() as u64,
        "inventory membership changed unexpectedly"
    );
    db::inventory_catalog::advance(connection).await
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
            serial_number: None,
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inventory_revisions_follow_membership_differences_and_rollback() -> Result<()> {
        let _guard = db::isolated_test_db();
        db::init().await?;
        let mut data = sample_connection("192.0.2.1", vec![], json!({}));
        for name in ["a", "b", "c"] {
            save_connection(name, &data)?;
        }
        let revisions = async || {
            sqlx::query_as::<_, (i64, i64, i64, i64)>(
                "SELECT catalog_revision,
                 (SELECT revision FROM connections WHERE name='a'),
                 (SELECT revision FROM connections WHERE name='b'),
                 (SELECT revision FROM connections WHERE name='c') FROM inventory_catalog",
            )
            .fetch_one(db::pool())
            .await
        };
        data.vars = json!({"private":"unpublished"});
        save_connection("a", &data)?;
        assert_eq!(revisions().await?, (3, 1, 1, 1));
        let edit = async |hosts: &[&str]| {
            super::upsert_group(
                "lab",
                &InventoryGroup {
                    name: "lab".into(),
                    description: None,
                    hosts: hosts.iter().map(|name| name.to_string()).collect(),
                },
            )
            .await
        };
        edit(&["b", "a"]).await?;
        edit(&["a", "b", "a"]).await?;
        assert_eq!(revisions().await?, (4, 2, 2, 1));
        assert!(edit(&["c", "missing"]).await.is_err());
        assert_eq!(get_group("lab").await?.unwrap().hosts, ["a", "b"]);
        assert_eq!(revisions().await?, (4, 2, 2, 1));
        sqlx::query("CREATE TRIGGER reject_revision BEFORE UPDATE OF revision ON connections BEGIN SELECT RAISE(ABORT, 'fixture'); END").execute(db::pool()).await?;
        assert!(edit(&["b", "c"]).await.is_err());
        assert_eq!(get_group("lab").await?.unwrap().hosts, ["a", "b"]);
        assert_eq!(revisions().await?, (4, 2, 2, 1));
        sqlx::query("DROP TRIGGER reject_revision")
            .execute(db::pool())
            .await?;
        edit(&["b", "c"]).await?;
        assert_eq!(revisions().await?, (5, 3, 2, 2));
        super::delete_group("lab").await?;
        assert_eq!(revisions().await?, (6, 3, 3, 3));
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inventory_rename_rejects_explicit_automation_targets() -> Result<()> {
        use db::connection_store::rename_connection;
        let _guard = db::isolated_test_db();
        db::init().await?;
        let data = sample_connection("192.0.2.1", vec!["lab"], json!({}));
        save_connection("edge", &data)?;
        sqlx::query(r#"INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms)
                VALUES('job','job','0 0 * * *','UTC','config_fetch','{"targets":["edge.toml"]}',1,1)"#).execute(db::pool()).await?;
        sqlx::query("UPDATE schedules SET enabled=0")
            .execute(db::pool())
            .await?;
        assert!(rename_connection("edge", "core", &data).is_err());
        sqlx::query("DELETE FROM schedules")
            .execute(db::pool())
            .await?;
        sqlx::query(r#"INSERT INTO orchestration_templates VALUES('job','{"stages":[{"jobs":[{"targets":[" core.toml "]}]}]}',1,1)"#).execute(db::pool()).await?;
        assert!(rename_connection("edge", "core", &data).is_err());
        assert_eq!(get_group("lab").await?.unwrap().hosts, ["edge"]);
        sqlx::query(r#"UPDATE orchestration_templates SET content='{"stages":[{"jobs":[{"action":{"workflow_vars":{"targets":["edge"]}}}]}]}'"#)
                .execute(db::pool()).await?;
        rename_connection("edge", "core", &data)?;
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inventory_rename_ignores_detached_collection_only_after_work_finishes() -> Result<()> {
        use db::connection_store::{RenameError, rename_connection};
        let _guard = db::isolated_test_db();
        db::init().await?;
        let data = sample_connection("192.0.2.1", vec![], json!({}));
        save_connection("edge", &data)?;
        sqlx::raw_sql(r#"
                INSERT INTO netfact_sinks(id,config_json,enabled,registration_id) VALUES('s','{}',1,'r');
                INSERT INTO netfact_bindings VALUES('s','edge','running','{}',1);
                INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms,owner_key)
                VALUES('job','job','0 0 * * *','UTC','netfact_collect','{"target":{"connection_name":"edge"}}',1,1,json_array('device','s','edge','running'));
                INSERT INTO schedule_runs(id,schedule_id,trigger_type,scheduled_for_ms,status,created_at_ms)
                VALUES('run','job','cron',1,'running',1);
            "#).execute(db::pool()).await?;
        let blocked = || {
            matches!(
                rename_connection("edge", "core", &data)
                    .unwrap_err()
                    .downcast_ref::<RenameError>(),
                Some(RenameError::Referenced)
            )
        };
        assert!(blocked());
        assert!(db::netfact_rule_store::inherit("s", "edge", "running").await?);
        assert!(blocked());
        sqlx::query("UPDATE schedule_runs SET status='success'")
            .execute(db::pool())
            .await?;
        rename_connection("edge", "core", &data)?;
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inventory_rename_is_atomic_and_serializes_competing_writers() -> Result<()> {
        use db::connection_store::{delete_connection, load_connection_raw, rename_connection};
        let _guard = db::isolated_test_db();
        db::init().await?;
        let data = sample_connection("192.0.2.1", vec!["lab"], json!({}));
        save_connection("edge", &data)?;
        save_connection("occupied", &data)?;
        let identity = async |name: &str| {
            sqlx::query_as::<_, (String,i64,i64)>(
                "SELECT connection_id, revision, catalog_revision FROM connections CROSS JOIN inventory_catalog WHERE name=?",
            ).bind(name).fetch_one(db::pool()).await
        };
        let initial = identity("edge").await?;
        assert_ne!(identity("occupied").await?.0, initial.0);
        assert!(rename_connection("edge", "occupied", &data).is_err());
        let mut invalid = data.clone();
        invalid.credential_id = Some("missing".into());
        assert!(rename_connection("edge", "new", &invalid).is_err());
        assert_eq!(identity("edge").await?, initial);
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
        assert_eq!(identity(winner).await?, (initial.0.clone(), 2, 3));
        assert_eq!(load_connection_raw(winner)?.groups, ["lab"]);
        delete_connection(winner).await?;
        save_connection(winner, &data)?;
        let recreated = identity(winner).await?;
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inventory_group_crud_roundtrip() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init().await?;
        save_connection(
            "edge-01",
            &sample_connection("10.0.0.1", vec![], json!({"site":"a"})),
        )?;
        save_connection(
            "edge-02",
            &sample_connection("10.0.0.2", vec![], json!({"site":"b"})),
        )?;

        let saved = super::upsert_group(
            " access ",
            &InventoryGroup {
                name: "ignored".into(),
                description: Some(" access layer ".into()),
                hosts: vec!["edge-02".into(), "edge-01".into(), "edge-02".into()],
            },
        )
        .await?;
        assert_eq!(saved.name, "access");
        assert_eq!(saved.description.as_deref(), Some("access layer"));
        assert_eq!(saved.hosts, ["edge-01", "edge-02"]);
        super::upsert_group(
            "empty",
            &InventoryGroup {
                name: "empty".into(),
                description: None,
                hosts: vec![],
            },
        )
        .await?;

        let all = list_groups().await?;
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].name, "empty");
        assert!(all[1].hosts.is_empty());
        assert_eq!(all[0].name, "access");
        assert_eq!(all[0].hosts, vec!["edge-01", "edge-02"]);

        let one = get_group("access").await?.expect("group should exist");
        assert_eq!(one.description.as_deref(), Some("access layer"));
        assert_eq!(one.hosts, vec!["edge-01", "edge-02"]);

        assert!(super::delete_group("access").await?);
        assert!(get_group("access").await?.is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upsert_group_rejects_unknown_saved_connection() -> Result<()> {
        let _env_guard = db::isolated_test_db();
        db::init().await?;

        let err = super::upsert_group(
            "core",
            &InventoryGroup {
                name: "core".into(),
                description: None,
                hosts: vec!["missing-conn".into()],
            },
        )
        .await
        .expect_err("should reject missing saved connection");
        assert!(
            err.to_string()
                .contains("saved connection 'missing-conn' not found")
        );

        Ok(())
    }
}
