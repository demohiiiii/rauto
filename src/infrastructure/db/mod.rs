use anyhow::{Context, Result};
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
#[cfg(test)]
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
#[cfg(test)]
use std::sync::Mutex as StdMutex;
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;

pub mod autodetect_cache;
pub(crate) mod backup;
pub mod command_blacklist;
pub mod config_command_store;
pub mod connection_store;
pub mod content_store;
pub mod custom_show_object_store;
pub mod custom_textfsm_store;
pub mod device_config_store;
pub mod device_credential_store;
pub mod device_discovery_store;
pub mod history_store;
pub mod inventory_catalog;
pub mod inventory_store;
pub mod keyring_store;
pub mod netfact_normalizer_store;
pub mod netfact_rule_store;
pub mod netfact_store;
mod profile;
pub mod schedule_store;
pub mod task_store;
pub mod timer_store;

#[cfg(test)]
mod initial_schema;

#[cfg(test)]
thread_local! {
    static TEST_DB_PATH_OVERRIDE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub struct TestDbPathGuard {
    previous: Option<PathBuf>,
    _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(all(test, feature = "server"))]
pub fn set_test_db_path_for_current_thread(path: PathBuf) {
    TEST_DB_PATH_OVERRIDE.with(|value| *value.borrow_mut() = Some(path));
}

#[cfg(test)]
pub(crate) fn isolated_test_db() -> impl Drop {
    struct IsolatedDb {
        root: PathBuf,
        _guard: TestDbPathGuard,
    }

    impl Drop for IsolatedDb {
        fn drop(&mut self) {
            let _ = run_sync(async {
                close_test_db(&self.root.join("rauto.db")).await;
                Ok(())
            });
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    let root = std::env::temp_dir().join(format!(
        "rauto-test-{}",
        crate::infrastructure::runtime::new_id()
    ));
    std::fs::create_dir(&root).expect("create isolated database directory");
    IsolatedDb {
        _guard: override_test_db_path(root.join("rauto.db")),
        root,
    }
}

#[cfg(test)]
pub fn override_test_db_path(path: PathBuf) -> TestDbPathGuard {
    let previous = TEST_DB_PATH_OVERRIDE.with(|value| value.replace(Some(path)));
    TestDbPathGuard {
        previous,
        _not_send: std::marker::PhantomData,
    }
}

#[cfg(test)]
impl Drop for TestDbPathGuard {
    fn drop(&mut self) {
        TEST_DB_PATH_OVERRIDE.with(|value| *value.borrow_mut() = self.previous.take());
    }
}

#[cfg(not(test))]
static DB_POOL: OnceLock<DatabasePools> = OnceLock::new();
#[cfg(not(test))]
static DB_PATH: OnceLock<PathBuf> = OnceLock::new();
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
const _: &str = include_str!("../../../migrations/202609220001_initial.sql");
const _: &str =
    include_str!("../../../migrations/202609231900_add_discovery_linux_shell_flavor.sql");
const _: &str =
    include_str!("../../../migrations/202612180001_runtime_and_workflow_integrations.sql");
const _: &str = include_str!("../../../migrations/202612250001_add_serial_number.sql");
const _: &str = include_str!("../../../migrations/202612300001_remove_workflow_publication.sql");
#[cfg(test)]
const V0_5_3_SCHEMA: i64 = 202609231900;
#[cfg(not(test))]
static DB_MIGRATED: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_DB_POOLS: OnceLock<StdMutex<HashMap<PathBuf, &'static DatabasePools>>> =
    OnceLock::new();
#[cfg(test)]
static TEST_DB_MIGRATED: OnceLock<StdMutex<HashSet<PathBuf>>> = OnceLock::new();
static DB_MIGRATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn pool_initialized() -> bool {
    #[cfg(not(test))]
    return DB_POOL.get().is_some();
    #[cfg(test)]
    TEST_DB_POOLS.get().is_some_and(|pools| {
        pools
            .lock()
            .expect("test db pool lock poisoned")
            .contains_key(&db_path())
    })
}

fn connect_options(path: &PathBuf) -> SqliteConnectOptions {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(30))
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
}

struct DatabasePools {
    shared: SqlitePool,
    catalog_writer: SqlitePool,
}

impl DatabasePools {
    fn new(path: &PathBuf) -> Self {
        let options = connect_options(path);
        Self {
            shared: SqlitePoolOptions::new()
                .max_connections(5)
                .connect_lazy_with(options.clone()),
            catalog_writer: SqlitePoolOptions::new()
                .max_connections(1)
                .connect_lazy_with(options),
        }
    }
}

pub fn pool() -> &'static SqlitePool {
    &pools().shared
}

async fn begin_catalog_write() -> Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
    Ok(pools().catalog_writer.begin_with("BEGIN IMMEDIATE").await?)
}

#[cfg(not(test))]
fn pools() -> &'static DatabasePools {
    DB_POOL.get_or_init(|| DatabasePools::new(&db_path()))
}

#[cfg(test)]
pub async fn close_test_db(path: &std::path::Path) {
    keyring_store::forget_test_cache(path);
    let pool = TEST_DB_POOLS.get().and_then(|pools| {
        pools
            .lock()
            .expect("test db pool lock poisoned")
            .remove(path)
    });
    if let Some(pools) = pool {
        pools.catalog_writer.close().await;
        pools.shared.close().await;
    }
    if let Some(migrated) = TEST_DB_MIGRATED.get() {
        migrated
            .lock()
            .expect("test db migrated lock poisoned")
            .remove(path);
    }
}

#[cfg(test)]
fn pools() -> &'static DatabasePools {
    let path = db_path();
    let pools = TEST_DB_POOLS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = pools.lock().expect("test db pool lock poisoned");
    if let Some(pool) = guard.get(&path) {
        return pool;
    }
    let pool = Box::leak(Box::new(DatabasePools::new(&path)));
    guard.insert(path, pool);
    pool
}

#[cfg(not(test))]
pub fn db_path() -> std::path::PathBuf {
    DB_PATH.get_or_init(default_db_path).clone()
}

#[cfg(test)]
pub fn db_path() -> std::path::PathBuf {
    TEST_DB_PATH_OVERRIDE.with(|value| value.borrow().clone().unwrap_or_else(default_db_path))
}

#[cfg(any(feature = "cli", test))]
pub fn init_sync() -> Result<()> {
    #[cfg(test)]
    TEST_DB_PATH_OVERRIDE.with(|value| {
        if value.borrow().is_none() {
            *value.borrow_mut() = Some(default_db_path());
        }
    });
    run_sync(async {
        init().await?;
        Ok(())
    })
}

#[cfg(not(test))]
pub async fn init() -> Result<()> {
    if DB_MIGRATED.load(Ordering::Acquire) {
        return Ok(());
    }
    let _guard = DB_MIGRATE_LOCK.get_or_init(|| Mutex::new(())).lock().await;
    if DB_MIGRATED.load(Ordering::Acquire) {
        return Ok(());
    }
    let pool = pool();
    MIGRATOR.run(pool).await?;
    DB_MIGRATED.store(true, Ordering::Release);
    Ok(())
}

#[cfg(test)]
pub async fn init() -> Result<()> {
    let path = db_path();
    if TEST_DB_MIGRATED
        .get_or_init(|| StdMutex::new(HashSet::new()))
        .lock()
        .expect("test db migrated lock poisoned")
        .contains(&path)
    {
        return Ok(());
    }
    let _guard = DB_MIGRATE_LOCK.get_or_init(|| Mutex::new(())).lock().await;
    if TEST_DB_MIGRATED
        .get_or_init(|| StdMutex::new(HashSet::new()))
        .lock()
        .expect("test db migrated lock poisoned")
        .contains(&path)
    {
        return Ok(());
    }
    let pool = pool();
    MIGRATOR.run(pool).await?;
    TEST_DB_MIGRATED
        .get_or_init(|| StdMutex::new(HashSet::new()))
        .lock()
        .expect("test db migrated lock poisoned")
        .insert(path);
    Ok(())
}

pub fn run_sync<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        anyhow::ensure!(
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread,
            "synchronous SQLite access requires a multi-thread Tokio runtime"
        );
        tokio::task::block_in_place(|| handle.block_on(future))
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("failed to build temporary runtime for sqlite access")?
            .block_on(future)
    }
}

fn default_db_path() -> PathBuf {
    crate::config::paths::rauto_home_dir().join("rauto.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sync_access_rejects_a_current_thread_runtime_without_panicking() {
        let error = run_sync(async { Ok(()) }).unwrap_err();
        assert!(error.to_string().contains("multi-thread Tokio runtime"));
    }

    #[tokio::test]
    async fn reopening_database_preserves_blocked_reports() -> Result<()> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run(&pool).await?;
        sqlx::query("INSERT INTO netfact_sinks(id,config_json,enabled,registration_id) VALUES('primary','{}',1,'registration')").execute(&pool).await?;
        sqlx::query("INSERT INTO netfact_outbox(sink_id,device_id,snapshot_id,report_bytes,source_session_id,status,accounted_bytes,created_at_ms,updated_at_ms) VALUES('primary','edge','snapshot',X'0102','session','blocked',2,1,1)").execute(&pool).await?;
        MIGRATOR.run(&pool).await?;
        let bytes: Vec<u8> = sqlx::query_scalar(
            "SELECT report_bytes FROM netfact_outbox WHERE status='blocked' AND accounted_bytes=2",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(bytes, [1, 2]);
        Ok(())
    }

    #[tokio::test]
    async fn consolidated_netfact_and_timer_migration_creates_final_schema() -> Result<()> {
        async fn insert_schedule(pool: &SqlitePool, id: &str, owner_key: &str) -> Result<()> {
            sqlx::query("INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms,timer_id,owner_key) VALUES(?,?,'0 0 * * *','UTC','netfact_collect','{}',1,1,'timer-1',?)")
                .bind(id)
                .bind(id)
                .bind(owner_key)
                .execute(pool)
                .await?;
            sqlx::query("INSERT INTO schedule_runs(id,schedule_id,trigger_type,scheduled_for_ms,status,created_at_ms) VALUES(?,?,'cron',1,'queued',1)")
                .bind(format!("{id}-run"))
                .bind(id)
                .execute(pool)
                .await?;
            Ok(())
        }

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run_to(V0_5_3_SCHEMA, &pool).await?;
        MIGRATOR.run(&pool).await?;
        MIGRATOR.run(&pool).await?;

        for table in [
            "netfact_sinks",
            "netfact_bindings",
            "netfact_sequences",
            "netfact_outbox",
            "netfact_scheduled_deliveries",
            "netfact_delivery_recoveries",
            "netfact_binding_rules",
            "netfact_normalizers",
            "netfact_normalizer_bindings",
            "timers",
        ] {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await?;
            assert_eq!(count, 1, "missing table {table}");
        }
        let schedule_columns: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('schedules') WHERE name IN ('timer_id','owner_key')",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(schedule_columns, 2);
        let trigger_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN ('detach_deleted_netfact_binding','detach_deleted_netfact_rule','detach_deleted_collection_device')",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(trigger_count, 3);

        sqlx::query("INSERT INTO netfact_sinks(id,config_json,enabled,registration_id) VALUES('primary','{}',1,'registration')")
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO timers(id,name,cron_expression,timezone,created_at_ms,updated_at_ms) VALUES('timer-1','daily','0 0 * * *','UTC',1,1)")
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO netfact_bindings VALUES('primary','edge-route','route','{\"device_id\":\"device-1\"}',1)")
            .execute(&pool)
            .await?;
        assert!(
            sqlx::query("INSERT INTO netfact_bindings VALUES('primary','other-route','route','{\"device_id\":\"device-1\"}',1)")
                .execute(&pool)
                .await
                .is_err()
        );
        sqlx::query("INSERT INTO netfact_bindings VALUES('primary','edge-running','running','{\"device_id\":\"device-1\"}',1)")
            .execute(&pool)
            .await?;

        sqlx::query("INSERT INTO netfact_bindings VALUES('primary','edge-unbind','route','{\"device_id\":\"device-unbind\",\"timer_id\":\"timer-1\"}',1)")
            .execute(&pool)
            .await?;
        insert_schedule(
            &pool,
            "unbind-schedule",
            r#"["device","primary","edge-unbind","route"]"#,
        )
        .await?;
        sqlx::query("DELETE FROM netfact_bindings WHERE connection_name='edge-unbind'")
            .execute(&pool)
            .await?;

        sqlx::query("INSERT INTO netfact_binding_rules VALUES('primary','east','route','{}',1)")
            .execute(&pool)
            .await?;
        insert_schedule(&pool, "rule-schedule", r#"["rule","primary","east"]"#).await?;
        sqlx::query("DELETE FROM netfact_binding_rules WHERE id='east'")
            .execute(&pool)
            .await?;

        sqlx::query(
            "INSERT INTO connections(name,created_at_ms,updated_at_ms) VALUES('edge-device',1,1)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO netfact_bindings VALUES('primary','edge-device','running','{\"device_id\":\"device-connection\",\"timer_id\":\"timer-1\"}',1)")
            .execute(&pool)
            .await?;
        insert_schedule(
            &pool,
            "connection-schedule",
            r#"["device","primary","edge-device","running"]"#,
        )
        .await?;
        sqlx::query("DELETE FROM connections WHERE name='edge-device'")
            .execute(&pool)
            .await?;

        for schedule_id in ["unbind-schedule", "rule-schedule", "connection-schedule"] {
            let run_status: String =
                sqlx::query_scalar("SELECT status FROM schedule_runs WHERE schedule_id=?")
                    .bind(schedule_id)
                    .fetch_one(&pool)
                    .await?;
            assert_eq!(run_status, "skipped");
            let (enabled, timer_id): (i64, Option<String>) =
                sqlx::query_as("SELECT enabled,timer_id FROM schedules WHERE id=?")
                    .bind(schedule_id)
                    .fetch_one(&pool)
                    .await?;
            assert_eq!(enabled, 0);
            assert_eq!(timer_id, None);
        }
        let binding_config: String = sqlx::query_scalar(
            "SELECT config_json FROM netfact_bindings WHERE connection_name='edge-device'",
        )
        .fetch_one(&pool)
        .await?;
        let binding_config: serde_json::Value = serde_json::from_str(&binding_config)?;
        assert_eq!(binding_config["enabled"], false);
        assert!(binding_config.get("timer_id").is_none());
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(&pool)
                .await?
                .is_empty()
        );
        pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn workflow_upgrade_preserves_templates_and_closes_only_retired_tasks() -> Result<()> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run_to(202612250001, &pool).await?;
        sqlx::raw_sql("INSERT INTO tx_workflow_templates(name,content,created_at_ms,updated_at_ms,publication_json)
            VALUES ('demo','original',1,2,'{}'), ('private','private',3,4,NULL);
            INSERT INTO task_runs(task_id,operation,status,summary,success,source,started_at,created_at,updated_at)
            VALUES ('first','tx_workflow','queued','waiting',0,'integration_workflow','1','1','1'),
                   ('second','tx_workflow','running','started',0,'integration_workflow','1','1','1'),
                   ('other','tx_workflow','queued','waiting',0,'cron','1','1','1');
            INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot,task_id,request_id,connection_id,total_blocks,state)
            VALUES ('p1','test',1,'fixture','first','one','device',1,'queued'),
                   ('p2','test',1,NULL,'second','two','device',1,'running');")
            .execute(&pool).await?;
        MIGRATOR.run(&pool).await?;
        MIGRATOR.run(&pool).await?;
        let after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='workflow_plans'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(after, 0);
        let templates: Vec<(String,String,i64,i64)> = sqlx::query_as(
            "SELECT name,content,created_at_ms,updated_at_ms FROM tx_workflow_templates ORDER BY name",
        ).fetch_all(&pool).await?;
        assert_eq!(
            templates,
            [
                ("demo".into(), "original".into(), 1, 2),
                ("private".into(), "private".into(), 3, 4)
            ]
        );
        sqlx::query("UPDATE tx_workflow_templates SET content='edited' WHERE name='demo'")
            .execute(&pool)
            .await?;
        let closed: Vec<String> = sqlx::query_scalar("SELECT task_id FROM task_runs JOIN task_events USING(task_id)
            WHERE status='failed' AND completed_at IS NOT NULL AND event_type='failed' ORDER BY task_id")
            .fetch_all(&pool).await?;
        assert_eq!(closed, ["first", "second"]);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM task_runs WHERE task_id='other'")
                .fetch_one(&pool)
                .await?,
            "queued"
        );
        Ok(())
    }

    #[tokio::test]
    async fn inventory_credential_upgrade_preserves_bindings_and_revisions_on_reopen() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let path = root.path().join("upgrade.db");
        let open = || {
            SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(connect_options(&path))
        };
        let pool = open().await?;
        MIGRATOR.run_to(V0_5_3_SCHEMA, &pool).await?;
        sqlx::raw_sql(
            "INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
             VALUES ('existing','ops','Admin','unreadable',1,1);
             INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms)
             VALUES ('edge','existing',1,1);
             INSERT INTO inventory_groups VALUES ('lab',NULL,1,1);
             INSERT INTO inventory_group_members VALUES ('lab','edge',1);",
        ).execute(&pool).await?;
        MIGRATOR.run(&pool).await?;
        sqlx::raw_sql(
            "UPDATE connections SET revision=7; UPDATE inventory_catalog SET catalog_revision=105;",
        )
        .execute(&pool)
        .await?;
        let identity = "SELECT instance_id,catalog_epoch,connection_id,c.revision,catalog_revision
                        FROM connections c CROSS JOIN inventory_catalog";
        let before: (String, String, String, i64, i64) =
            sqlx::query_as(identity).fetch_one(&pool).await?;
        assert_eq!((before.3, before.4), (7, 105));
        pool.close().await;
        for _ in 0..2 {
            let pool = open().await?;
            MIGRATOR.run(&pool).await?;
            assert_eq!(before, sqlx::query_as(identity).fetch_one(&pool).await?);
            let binding: (String, i64, String, i64) = sqlx::query_as(
                "SELECT d.id,d.revision,m.group_name,credential_catalog_revision
                 FROM connections c JOIN device_credentials d ON d.id=c.credential_id
                 JOIN inventory_group_members m ON m.connection_name=c.name CROSS JOIN inventory_catalog",
            ).fetch_one(&pool).await?;
            assert_eq!(binding, ("existing".into(), 1, "lab".into(), 0));
            assert!(
                sqlx::query("PRAGMA foreign_key_check")
                    .fetch_all(&pool)
                    .await?
                    .is_empty()
            );
            assert!(
                sqlx::query("DELETE FROM device_credentials WHERE id='existing'")
                    .execute(&pool)
                    .await
                    .is_err()
            );
            pool.close().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn inventory_catalog_upgrade_preserves_existing_assets() -> Result<()> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run_to(V0_5_3_SCHEMA, &pool).await?;
        sqlx::raw_sql(
            "INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
             VALUES ('credential','lab','test','opaque',1,1);
             INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms)
             VALUES ('edge','credential',1,1),('core','credential',1,1);
             INSERT INTO inventory_groups VALUES ('lab',NULL,1,1);
             INSERT INTO inventory_group_members VALUES ('lab','edge',1);"
        ).execute(&pool).await?;
        MIGRATOR.run(&pool).await?;
        let query = "SELECT instance_id,catalog_epoch,name,connection_id,revision,credential_id
                     FROM connections CROSS JOIN inventory_catalog ORDER BY name";
        let before: Vec<(String, String, String, String, i64, String)> =
            sqlx::query_as(query).fetch_all(&pool).await?;
        assert_eq!(before.len(), 2);
        assert_ne!(before[0].3, before[1].3);
        assert!(
            before
                .iter()
                .all(|row| row.3.starts_with("conn_") && row.4 == 1 && row.5 == "credential")
        );
        assert!(
            sqlx::query("UPDATE connections SET connection_id=NULL")
                .execute(&pool)
                .await
                .is_err()
        );
        MIGRATOR.run(&pool).await?;
        assert_eq!(before, sqlx::query_as(query).fetch_all(&pool).await?);
        let member: String = sqlx::query_scalar(
            "SELECT connection_name FROM inventory_group_members WHERE group_name='lab'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(member, "edge");
        Ok(())
    }

    #[tokio::test]
    async fn remove_template_directory_preserves_connections_and_inventory() -> anyhow::Result<()> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run_to(V0_5_3_SCHEMA, &pool).await?;
        sqlx::query(
            "INSERT INTO connections (name, host, template_dir, created_at_ms, updated_at_ms, vars_json)
             VALUES ('edge', '192.0.2.1', '/old/templates', 1, 2, '{\"site\":\"lab\"}')",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO inventory_groups (name, created_at_ms, updated_at_ms) VALUES ('lab', 1, 2)",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO inventory_group_members (group_name, connection_name, created_at_ms)
             VALUES ('lab', 'edge', 1)",
        )
        .execute(&pool)
        .await?;

        MIGRATOR.run(&pool).await?;
        MIGRATOR.run(&pool).await?;
        let removed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('connections') WHERE name = 'template_dir'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(removed, 0);
        let connection: (String, String, i64) = sqlx::query_as(
            "SELECT host, vars_json, updated_at_ms FROM connections WHERE name = 'edge'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            connection,
            ("192.0.2.1".into(), "{\"site\":\"lab\"}".into(), 2)
        );
        let members: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inventory_group_members WHERE group_name = 'lab' AND connection_name = 'edge'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(members, 1);
        let violations = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&pool)
            .await?;
        assert!(violations.is_empty());
        pool.close().await;
        Ok(())
    }

    #[test]
    fn test_db_path_override_is_scoped() {
        let original = db_path();
        let isolated = std::env::temp_dir().join("rauto-scoped-db-test.db");
        {
            let _guard = override_test_db_path(isolated.clone());
            assert_eq!(db_path(), isolated);
        }
        assert_eq!(db_path(), original);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sqlite_waits_for_a_transient_write_lock() {
        let path = std::env::temp_dir().join(format!(
            "rauto-sqlite-busy-timeout-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = override_test_db_path(path.clone());
        init().await.expect("initialize test database");
        sqlx::query("CREATE TABLE busy_timeout_test (value INTEGER NOT NULL)")
            .execute(pool())
            .await
            .expect("create lock test table");

        let mut holder = pool().acquire().await.expect("acquire lock connection");
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut *holder)
            .await
            .expect("hold sqlite write lock");

        let waiter_pool = pool().clone();
        let waiter = tokio::spawn(async move {
            sqlx::query("INSERT INTO busy_timeout_test (value) VALUES (1)")
                .execute(&waiter_pool)
                .await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiter.is_finished());
        sqlx::query("COMMIT")
            .execute(&mut *holder)
            .await
            .expect("release sqlite write lock");
        waiter
            .await
            .expect("join waiting sqlite writer")
            .expect("write after transient lock");

        drop(holder);
        close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }
}
