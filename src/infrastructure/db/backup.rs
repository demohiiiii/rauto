use super::{MIGRATOR, run_sync};
use anyhow::{Context, Result, ensure};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;

pub(crate) async fn snapshot(database: &Path, destination: &Path) -> Result<()> {
    ensure!(
        database.is_file() && !database.is_symlink(),
        "expected a regular SQLite database"
    );
    let options = SqliteConnectOptions::new()
        .filename(database)
        .read_only(true);
    let mut connection = SqliteConnection::connect_with(&options).await?;
    sqlx::query("VACUUM INTO ?")
        .bind(
            destination
                .to_str()
                .context("invalid SQLite snapshot path")?,
        )
        .execute(&mut connection)
        .await
        .context("create SQLite backup snapshot")?;
    connection.close().await?;
    Ok(())
}

pub(crate) async fn validate_snapshot_key(destination: &Path) -> Result<()> {
    let options = SqliteConnectOptions::new()
        .filename(destination)
        .read_only(true);
    let mut staged = SqliteConnection::connect_with(&options).await?;
    super::keyring_store::validate_restored_key(&mut staged, destination).await?;
    staged.close().await?;
    Ok(())
}

pub(crate) fn prepare_restore(database: &Path) -> Result<()> {
    run_sync(async {
        let options = SqliteConnectOptions::new().filename(database);
        let mut connection = SqliteConnection::connect_with(&options).await?;
        let check: String = sqlx::query_scalar("PRAGMA quick_check(1)")
            .fetch_one(&mut connection)
            .await?;
        ensure!(check == "ok", "backup database failed integrity check");
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name IN ('connections', 'device_credentials')",
        ).fetch_one(&mut connection).await?;
        ensure!(tables == 2, "backup does not contain a rauto database");
        MIGRATOR
            .run(&mut connection)
            .await
            .context("validate backup migrations")?;
        super::keyring_store::validate_restored_key(&mut connection, database).await?;
        super::inventory_catalog::rotate_identity(
            &mut connection,
            super::inventory_catalog::CatalogRotation::EpochOnly,
        )
        .await?;
        checkpoint_and_close(connection)
            .await
            .context("consolidate restored database")
    })
}

async fn checkpoint_and_close(mut connection: SqliteConnection) -> Result<()> {
    let busy: i64 = sqlx::query_scalar("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut connection)
        .await?;
    ensure!(
        busy == 0,
        "database is busy, stop other rauto processes before restoring"
    );
    connection.close().await?;
    Ok(())
}

#[test]
fn staged_restore_upgrades_previous_schema_and_rejects_migration_drift() -> Result<()> {
    let stage = tempfile::tempdir()?;
    let path = stage.path().join("rauto.db");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    run_sync(async {
        let mut connection = SqliteConnection::connect_with(&options).await?;
        MIGRATOR
            .run_to(super::V0_5_3_SCHEMA, &mut connection)
            .await?;
        sqlx::query(
            "INSERT INTO connections(name,created_at_ms,updated_at_ms) VALUES ('legacy',1,1)",
        )
        .execute(&mut connection)
        .await?;
        connection.close().await?;
        Ok(())
    })?;
    prepare_restore(&path)?;
    run_sync(async {
        let mut connection = SqliteConnection::connect_with(&options).await?;
        let id: String =
            sqlx::query_scalar("SELECT connection_id FROM connections WHERE name='legacy'")
                .fetch_one(&mut connection)
                .await?;
        assert!(id.starts_with("conn_"));
        sqlx::query("UPDATE _sqlx_migrations SET checksum = X'00' WHERE version = ?")
            .bind(super::V0_5_3_SCHEMA)
            .execute(&mut connection)
            .await?;
        connection.close().await?;
        Ok(())
    })?;
    assert!(
        prepare_restore(&path)
            .unwrap_err()
            .is::<sqlx::migrate::MigrateError>()
    );
    Ok(())
}

pub(crate) fn checkpoint_before_restore(path: &Path) -> Result<()> {
    ensure!(
        !path.is_symlink(),
        "backup restore target contains a symbolic link"
    );
    if !path.try_exists()? {
        return Ok(());
    }
    run_sync(async {
        let options = SqliteConnectOptions::new().filename(path);
        let connection = SqliteConnection::connect_with(&options).await?;
        checkpoint_and_close(connection).await
    })
}
