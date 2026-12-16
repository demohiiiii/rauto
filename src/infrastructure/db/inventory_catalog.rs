use anyhow::{Result, ensure};
use sqlx::SqliteConnection;

#[cfg(feature = "server")]
#[derive(Debug, thiserror::Error)]
pub enum InventoryReadIssue {
    #[error("connection_identity")]
    Identity,
    #[error("connection_port")]
    Port,
    #[error("connection_enabled")]
    Enabled,
    #[error("connection_labels")]
    Labels,
    #[error("connection_groups")]
    Groups,
    #[error("database_unavailable")]
    Unavailable,
    #[error("database_decode")]
    Decode,
    #[error("database_query")]
    Query,
    #[error("catalog_missing")]
    Missing,
    #[error("inventory_internal")]
    Internal,
}

#[cfg(feature = "server")]
impl InventoryReadIssue {
    pub fn classify(error: &anyhow::Error) -> &Self {
        if let Some(issue) = error.downcast_ref::<Self>() {
            return issue;
        }
        match error.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)) => {
                &Self::Unavailable
            }
            Some(sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_)) => &Self::Decode,
            Some(sqlx::Error::RowNotFound) => &Self::Missing,
            Some(_) => &Self::Query,
            None => &Self::Internal,
        }
    }
}

#[cfg(feature = "server")]
pub struct Catalog {
    pub instance_id: String,
    pub catalog_epoch: String,
    pub catalog_revision: i64,
    pub cursor_key: Vec<u8>,
}

#[cfg(feature = "server")]
pub async fn read(connection: &mut SqliteConnection) -> Result<Catalog> {
    use sqlx::Row;
    let row = sqlx::query(
        "SELECT instance_id, catalog_epoch, catalog_revision, cursor_key FROM inventory_catalog WHERE singleton = 1",
    ).fetch_one(connection).await?;
    Ok(Catalog {
        instance_id: row.try_get("instance_id")?,
        catalog_epoch: row.try_get("catalog_epoch")?,
        catalog_revision: row.try_get("catalog_revision")?,
        cursor_key: row.try_get("cursor_key")?,
    })
}

#[cfg(feature = "server")]
pub async fn items(
    connection: &mut SqliteConnection,
    after: Option<&str>,
    limit: u16,
) -> Result<Vec<crate::domain::connection::InventoryItem>> {
    use crate::domain::connection::{InventoryItem, normalize_optional_text, parse_labels_json};
    use anyhow::Context;
    use sqlx::{QueryBuilder, Row, Sqlite};
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT connection_id, revision, name, host, port, enabled, labels_json,
                device_profile, device_model, software_version,
                (SELECT json_group_array(group_name) FROM (
                    SELECT group_name FROM inventory_group_members
                    WHERE connection_name = connections.name ORDER BY group_name
                )) AS groups_json
         FROM connections",
    );
    if let Some(position) = after {
        query.push(" WHERE connection_id > ").push_bind(position);
    }
    query
        .push(" ORDER BY connection_id LIMIT ")
        .push_bind(i64::from(limit));
    let rows = query.build().fetch_all(connection).await?;
    rows.into_iter()
        .map(|row| {
            let connection_id = row
                .try_get::<Option<String>, _>("connection_id")?
                .context(InventoryReadIssue::Identity)?;
            ensure!(
                connection_id.strip_prefix("conn_").is_some_and(
                    |id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                ),
                InventoryReadIssue::Identity
            );
            let host = normalize_optional_text(row.try_get("host")?);
            let port = row
                .try_get::<Option<i64>, _>("port")?
                .map(u16::try_from)
                .transpose()
                .context(InventoryReadIssue::Port)?;
            ensure!(port != Some(0), InventoryReadIssue::Port);
            let enabled: i64 = row.try_get("enabled")?;
            ensure!(matches!(enabled, 0 | 1), InventoryReadIssue::Enabled);
            Ok(InventoryItem {
                connection_id,
                revision: row.try_get("revision")?,
                name: row.try_get("name")?,
                protocol: (host.is_some() && port.is_some()).then_some("ssh"),
                host,
                port,
                enabled: enabled == 1,
                groups: serde_json::from_str(row.try_get("groups_json")?)
                    .context(InventoryReadIssue::Groups)?,
                labels: parse_labels_json(row.try_get("labels_json")?)
                    .context(InventoryReadIssue::Labels)?,
                device_profile: row.try_get("device_profile")?,
                device_model: row.try_get("device_model")?,
                software_version: row.try_get("software_version")?,
            })
        })
        .collect()
}

#[cfg(all(test, feature = "server"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_corrupt_rows_are_classified_without_exposing_values() -> Result<()> {
    use crate::infrastructure::db;
    let _guard = db::isolated_test_db();
    db::init().await?;
    let mut connection = db::pool().acquire().await?;
    sqlx::query("INSERT INTO connections(name,created_at_ms,updated_at_ms) VALUES('edge',1,1)")
        .execute(&mut *connection)
        .await?;
    for (statement, expected) in [
        ("UPDATE connections SET port=-1", "connection_port"),
        (
            "UPDATE connections SET port=22,labels_json='[\"private value\"]'",
            "connection_labels",
        ),
        (
            "UPDATE connections SET labels_json='[]',enabled=2",
            "connection_enabled",
        ),
    ] {
        sqlx::query(statement).execute(&mut *connection).await?;
        let error = items(&mut connection, None, 1)
            .await
            .err()
            .expect("corrupt row");
        assert_eq!(InventoryReadIssue::classify(&error).to_string(), expected);
    }
    sqlx::raw_sql(
        "DROP TRIGGER assign_connection_identity;
        INSERT INTO connections(name,created_at_ms,updated_at_ms) VALUES('missing-id',1,1);",
    )
    .execute(&mut *connection)
    .await?;
    let error = items(&mut connection, None, 1)
        .await
        .err()
        .expect("missing identity");
    assert!(matches!(
        InventoryReadIssue::classify(&error),
        InventoryReadIssue::Identity
    ));
    Ok(())
}

pub fn prepare_restore(path: &std::path::Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    super::run_sync(async {
        use sqlx::{Connection, sqlite::SqliteConnectOptions};
        let options = SqliteConnectOptions::new().filename(path);
        let mut connection = SqliteConnection::connect_with(&options).await?;
        let has_catalog: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='inventory_catalog')",
        ).fetch_one(&mut connection).await?;
        if has_catalog {
            rotate_identity(&mut connection, CatalogRotation::EpochOnly).await?;
        }
        connection.close().await?;
        Ok(())
    })
}

pub(super) async fn advance(connection: &mut SqliteConnection) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE inventory_catalog SET catalog_revision = catalog_revision + 1 WHERE singleton = 1",
    )
    .execute(connection)
    .await?;
    ensure!(
        updated.rows_affected() == 1,
        "inventory catalog unavailable"
    );
    Ok(())
}

pub enum CatalogRotation {
    EpochOnly,
    #[cfg(feature = "cli")]
    NewInstance,
}

#[cfg(feature = "cli")]
pub async fn rotate(rotation: CatalogRotation) -> Result<()> {
    let mut connection = super::pool().acquire().await?;
    rotate_identity(&mut connection, rotation).await
}

async fn rotate_identity(
    connection: &mut SqliteConnection,
    rotation: CatalogRotation,
) -> Result<()> {
    let statement = match rotation {
        CatalogRotation::EpochOnly => {
            "UPDATE inventory_catalog SET
            catalog_epoch = 'epoch_' || lower(hex(randomblob(16))) WHERE singleton = 1"
        }
        #[cfg(feature = "cli")]
        CatalogRotation::NewInstance => {
            "UPDATE inventory_catalog SET
            instance_id = 'inst_' || lower(hex(randomblob(16))),
            catalog_epoch = 'epoch_' || lower(hex(randomblob(16))), cursor_key = randomblob(32)
            WHERE singleton = 1"
        }
    };
    let updated = sqlx::query(statement).execute(connection).await?;
    ensure!(
        updated.rows_affected() == 1,
        "inventory catalog unavailable"
    );
    Ok(())
}

#[cfg(all(test, feature = "cli"))]
#[test]
fn inventory_restore_rotates_epoch_and_clone_resets_instance() -> Result<()> {
    use crate::infrastructure::db;
    let _guard = db::isolated_test_db();
    db::init_sync()?;
    let identity = || {
        db::run_sync(async {
            Ok(sqlx::query_as::<_, (String, String)>(
                "SELECT instance_id,catalog_epoch FROM inventory_catalog",
            )
            .fetch_one(db::pool())
            .await?)
        })
    };
    let original = identity()?;
    let path = db::db_path();
    db::run_sync(async {
        db::close_test_db(&path).await;
        Ok(())
    })?;
    db::init_sync()?;
    assert_eq!(identity()?, original);
    db::run_sync(async {
        db::close_test_db(&path).await;
        Ok(())
    })?;
    prepare_restore(&path)?;
    db::init_sync()?;
    let restored = identity()?;
    assert_eq!(restored.0, original.0);
    assert_ne!(restored.1, original.1);
    db::run_sync(rotate(CatalogRotation::NewInstance))?;
    let cloned = identity()?;
    assert_ne!(cloned.0, restored.0);
    assert_ne!(cloned.1, restored.1);
    Ok(())
}
