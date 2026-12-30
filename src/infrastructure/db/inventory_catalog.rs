#[cfg(feature = "server")]
use crate::domain::credential::{
    CredentialInventoryItem, normalize_credential_name, normalize_username,
};
use anyhow::{Result, ensure};
use sqlx::SqliteConnection;
#[cfg(feature = "server")]
use sqlx::{Row, sqlite::SqliteRow};

#[cfg(feature = "agent")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AgentDevice {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub device_profile: String,
}

#[cfg(feature = "agent")]
pub(crate) async fn agent_devices(default_profile: &str) -> Result<Vec<AgentDevice>> {
    read_agent_devices(default_profile, None).await
}

#[cfg(feature = "agent")]
pub(crate) async fn read_agent_devices(
    default_profile: &str,
    names: Option<&[String]>,
) -> Result<Vec<AgentDevice>> {
    use crate::domain::connection::{normalize_optional_text, safe_connection_name};
    use futures_util::TryStreamExt;

    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT name, host, port, device_profile FROM connections",
    );
    if let Some(names) = names {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        query
            .push(" WHERE name IN (SELECT value FROM json_each(")
            .push_bind(serde_json::to_string(names)?)
            .push("))");
    } else {
        query.push(" WHERE host IS NOT NULL");
    }
    let mut rows = query.push(" ORDER BY name").build().fetch(super::pool());
    let mut devices = Vec::new();
    while let Some(row) = rows.try_next().await? {
        let host = normalize_optional_text(row.try_get("host")?);
        if names.is_none() && host.is_none() {
            continue;
        }
        let name: String = row.try_get("name")?;
        ensure!(
            safe_connection_name(&name)? == name,
            InventoryReadIssue::Identity
        );
        let port = match inventory_port(&row) {
            Ok(port) => port.unwrap_or(22),
            Err(_) if names.is_some() => continue,
            Err(error) => return Err(error),
        };
        devices.push(AgentDevice {
            name,
            host: host.unwrap_or_default(),
            port,
            device_profile: normalize_optional_text(row.try_get("device_profile")?)
                .unwrap_or_else(|| default_profile.to_owned()),
        });
    }
    Ok(devices)
}

#[cfg(feature = "agent")]
pub(crate) async fn agent_counts() -> Result<(u32, u32, u32)> {
    let (connections, templates, profiles): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM connections), (SELECT COUNT(*) FROM command_templates),
                (SELECT COUNT(*) FROM custom_profiles)",
    )
    .fetch_one(super::pool())
    .await?;
    Ok((
        connections.try_into()?,
        templates.try_into()?,
        profiles.try_into()?,
    ))
}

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
    #[error("credential_binding")]
    Binding,
    #[error("credential_metadata")]
    Credential,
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
    pub credential_catalog_revision: i64,
    pub cursor_key: Vec<u8>,
}

#[cfg(feature = "server")]
pub async fn read(connection: &mut SqliteConnection) -> Result<Catalog> {
    let row = sqlx::query(
        "SELECT instance_id, catalog_epoch, catalog_revision, credential_catalog_revision, cursor_key
         FROM inventory_catalog WHERE singleton = 1",
    ).fetch_one(connection).await?;
    Ok(Catalog {
        instance_id: row.try_get("instance_id")?,
        catalog_epoch: row.try_get("catalog_epoch")?,
        catalog_revision: row.try_get("catalog_revision")?,
        credential_catalog_revision: row.try_get("credential_catalog_revision")?,
        cursor_key: row.try_get("cursor_key")?,
    })
}

#[cfg(feature = "server")]
fn inventory_port(row: &SqliteRow) -> Result<Option<u16>> {
    use anyhow::Context;
    let port = row
        .try_get::<Option<i64>, _>("port")?
        .map(u16::try_from)
        .transpose()
        .context(InventoryReadIssue::Port)?;
    crate::domain::connection::validate_persisted_port(port).context(InventoryReadIssue::Port)?;
    Ok(port)
}

#[cfg(feature = "server")]
fn endpoint(row: &SqliteRow) -> Result<(Option<String>, Option<u16>, bool)> {
    let host = crate::domain::connection::normalize_optional_text(row.try_get("host")?);
    let port = inventory_port(row)?;
    let enabled: i64 = row.try_get("enabled")?;
    ensure!(matches!(enabled, 0 | 1), InventoryReadIssue::Enabled);
    Ok((host, port, enabled == 1))
}

#[cfg(feature = "server")]
fn connection_identity(row: &SqliteRow) -> Result<String> {
    use anyhow::Context;
    let connection_id = row
        .try_get::<Option<String>, _>("connection_id")?
        .context(InventoryReadIssue::Identity)?;
    ensure!(
        connection_id
            .strip_prefix("conn_")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())),
        InventoryReadIssue::Identity
    );
    Ok(connection_id)
}

#[cfg(feature = "server")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TerminalLogin {
    pub id: String,
    pub revision: i64,
    pub username: String,
}

#[cfg(feature = "server")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BastionTarget {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub timeout: Option<u64>,
    pub security: Option<crate::domain::connection::SshSecurityProfile>,
    pub device_profile: Option<String>,
    pub linux_shell_flavor: Option<crate::domain::device::LinuxShellFlavor>,
    pub output_encoding: crate::domain::device::DeviceEncoding,
    pub login: Option<TerminalLogin>,
}

#[cfg(feature = "server")]
pub(crate) async fn bastion_target(
    connection: &mut SqliteConnection,
    id: &str,
    include_login: bool,
) -> Result<Option<BastionTarget>> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT c.connection_id, c.revision, c.name, c.host, c.port, c.enabled, c.connect_timeout_secs, c.ssh_security,
                c.device_profile, c.linux_shell_flavor, c.output_encoding",
    );
    if include_login {
        query.push(
            ", d.id AS credential_id, d.revision AS credential_revision, d.username
                    FROM connections c LEFT JOIN device_credentials d ON d.id = c.credential_id",
        );
    } else {
        query.push(" FROM connections c");
    }
    let Some(row) = query
        .push(" WHERE c.enabled = 1 AND c.connection_id = ")
        .push_bind(id)
        .build()
        .fetch_optional(connection)
        .await?
    else {
        return Ok(None);
    };
    let (Some(host), Some(port), true) = endpoint(&row)? else {
        return Ok(None);
    };
    let timeout = row
        .try_get::<Option<i64>, _>("connect_timeout_secs")?
        .map(u64::try_from)
        .transpose()?;
    crate::domain::connection::validate_persisted_connect_timeout(timeout)?;
    Ok(Some(BastionTarget {
        id: connection_identity(&row)?,
        revision: row.try_get("revision")?,
        name: row.try_get("name")?,
        host,
        port,
        timeout,
        security: row
            .try_get::<Option<&str>, _>("ssh_security")?
            .map(super::connection_store::helpers::parse_ssh_security_profile)
            .transpose()?,
        device_profile: row.try_get("device_profile")?,
        linux_shell_flavor: row
            .try_get::<Option<&str>, _>("linux_shell_flavor")?
            .map(str::parse)
            .transpose()?,
        output_encoding: row.try_get::<&str, _>("output_encoding")?.parse()?,
        login: if include_login && let Some(id) = row.try_get("credential_id")? {
            Some(TerminalLogin {
                id,
                revision: row.try_get("credential_revision")?,
                username: row.try_get("username")?,
            })
        } else {
            None
        },
    }))
}

#[cfg(feature = "server")]
pub async fn items(
    connection: &mut SqliteConnection,
    after: Option<&str>,
    limit: u16,
    include_credentials: bool,
) -> Result<Vec<(crate::domain::connection::InventoryItem, Option<String>)>> {
    use crate::domain::connection::{InventoryItem, parse_labels_json};
    use anyhow::Context;
    use sqlx::{QueryBuilder, Sqlite};
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT connection_id, revision, name, host, port, enabled, labels_json,
                device_profile, device_model, software_version, serial_number,
                (SELECT json_group_array(group_name) FROM (
                    SELECT group_name FROM inventory_group_members
                    WHERE connection_name = connections.name ORDER BY group_name
                )) AS groups_json",
    );
    if include_credentials {
        query.push(", credential_id");
    }
    query.push(" FROM connections");
    if let Some(position) = after {
        query.push(" WHERE connection_id > ").push_bind(position);
    }
    query
        .push(" ORDER BY connection_id LIMIT ")
        .push_bind(i64::from(limit));
    let rows = query.build().fetch_all(connection).await?;
    rows.into_iter()
        .map(|row| {
            let connection_id = connection_identity(&row)?;
            let (host, port, enabled) = endpoint(&row)?;
            let credential_id = if include_credentials {
                row.try_get("credential_id")?
            } else {
                None
            };
            let item = InventoryItem {
                connection_id,
                revision: row.try_get("revision")?,
                name: row.try_get("name")?,
                protocol: (host.is_some() && port.is_some()).then_some("ssh"),
                host,
                port,
                enabled,
                groups: serde_json::from_str(row.try_get("groups_json")?)
                    .context(InventoryReadIssue::Groups)?,
                labels: parse_labels_json(row.try_get("labels_json")?)
                    .context(InventoryReadIssue::Labels)?,
                device_profile: row.try_get("device_profile")?,
                device_model: row.try_get("device_model")?,
                software_version: row.try_get("software_version")?,
                serial_number: row.try_get("serial_number")?,
            };
            Ok((item, credential_id))
        })
        .collect()
}

#[cfg(feature = "server")]
pub async fn check_bindings(connection: &mut SqliteConnection) -> Result<()> {
    let invalid: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM connections c LEFT JOIN device_credentials d ON d.id = c.credential_id
            WHERE c.credential_id IS NOT NULL AND (d.id IS NULL OR trim(d.id) = '')
        )",
    )
    .fetch_one(connection)
    .await?;
    ensure!(!invalid, InventoryReadIssue::Binding);
    Ok(())
}

#[cfg(feature = "server")]
pub async fn credentials(
    connection: &mut SqliteConnection,
    after: Option<&str>,
    limit: u16,
) -> Result<Vec<CredentialInventoryItem>> {
    let rows = sqlx::query(
        "SELECT d.id, d.revision, d.name, d.username, d.auth_type,
                d.password_ref <> '' AS has_auth_secret
         FROM device_credentials d
         WHERE d.id > ? AND EXISTS (SELECT 1 FROM connections c WHERE c.credential_id = d.id)
         ORDER BY d.id LIMIT ?",
    )
    .bind(after.unwrap_or_default())
    .bind(i64::from(limit))
    .fetch_all(connection)
    .await?;
    rows.iter().map(credential_from_row).collect()
}

#[cfg(feature = "server")]
pub async fn visit_ssh_credentials(
    mut visit: impl FnMut(CredentialInventoryItem) -> Result<()>,
) -> Result<()> {
    use futures_util::TryStreamExt;
    use sqlx::{QueryBuilder, Sqlite};
    const BATCH_SIZE: usize = 256;
    let mut transaction = super::pool().begin().await?;
    let mut ids = Vec::new();
    {
        let mut rows = sqlx::query(
            "SELECT connection_id, name AS connection_name, host, port, enabled, labels_json,
                    credential_id
             FROM connections WHERE enabled <> 0 ORDER BY credential_id",
        )
        .fetch(&mut *transaction);
        while let Some(row) = rows.try_next().await? {
            if visible_ssh_endpoint(&row)?.is_some()
                && let Some(id) = row.try_get::<Option<&str>, _>("credential_id")?
                && ids.last().map(String::as_str) != Some(id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    for batch in ids.chunks(BATCH_SIZE) {
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT id, revision, name, username, auth_type, password_ref <> '' AS has_auth_secret
             FROM device_credentials WHERE id IN (",
        );
        let mut separated = query.separated(", ");
        for id in batch {
            separated.push_bind(id);
        }
        query.push(") ORDER BY id");
        let mut rows = query.build().fetch(&mut *transaction);
        for expected in batch {
            let row = rows.try_next().await?.ok_or(InventoryReadIssue::Binding)?;
            let credential = credential_from_row(&row)?;
            ensure!(
                &credential.credential_id == expected,
                InventoryReadIssue::Binding
            );
            visit(credential)?;
        }
        ensure!(
            rows.try_next().await?.is_none(),
            InventoryReadIssue::Binding
        );
    }
    transaction.commit().await?;
    Ok(())
}

#[cfg(feature = "server")]
fn credential_binding(row: &SqliteRow) -> Result<CredentialBinding> {
    let credential_id: String = row.try_get("id")?;
    ensure!(
        !credential_id.trim().is_empty(),
        InventoryReadIssue::Binding
    );
    Ok(CredentialBinding {
        credential_id,
        name: normalize_credential_name(row.try_get("name")?)
            .map_err(|_| InventoryReadIssue::Credential)?,
    })
}

#[cfg(feature = "server")]
fn credential_from_row(row: &SqliteRow) -> Result<CredentialInventoryItem> {
    let CredentialBinding {
        credential_id,
        name,
    } = credential_binding(row)?;
    let revision: i64 = row.try_get("revision")?;
    ensure!(
        (1..=9007199254740991).contains(&revision),
        InventoryReadIssue::Credential
    );
    Ok(CredentialInventoryItem {
        credential_id,
        revision,
        name,
        username: normalize_username(row.try_get("username")?)
            .map_err(|_| InventoryReadIssue::Credential)?,
        auth_type: row
            .try_get::<&str, _>("auth_type")?
            .parse()
            .map_err(|_| InventoryReadIssue::Credential)?,
        has_auth_secret: row.try_get("has_auth_secret")?,
    })
}

#[cfg(feature = "server")]
pub struct SshPreview {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub device_profile: Option<String>,
    pub device_model: Option<String>,
    pub software_version: Option<String>,
    pub credential: Option<CredentialBinding>,
}

#[cfg(feature = "server")]
pub struct CredentialBinding {
    pub credential_id: String,
    pub name: String,
}

#[cfg(feature = "server")]
fn visible_ssh_endpoint(row: &SqliteRow) -> Result<Option<(String, u16)>> {
    use anyhow::Context;
    let (Some(host), Some(port), true) = endpoint(row)? else {
        return Ok(None);
    };
    connection_identity(row)?;
    crate::domain::connection::parse_labels_json(row.try_get("labels_json")?)
        .context(InventoryReadIssue::Labels)?;
    ensure!(
        !row.try_get::<&str, _>("connection_name")?.trim().is_empty(),
        InventoryReadIssue::Identity
    );
    Ok(Some((host, port)))
}

#[cfg(feature = "server")]
pub async fn visit_ssh_preview(
    include_credentials: bool,
    mut visit: impl FnMut(SshPreview) -> Result<()>,
) -> Result<()> {
    use futures_util::TryStreamExt;
    use sqlx::{QueryBuilder, Sqlite};
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT c.connection_id, c.name AS connection_name, c.host, c.port, c.enabled,
                c.device_profile, c.device_model, c.software_version, c.labels_json,
                c.credential_id IS NOT NULL AS bound, d.id IS NULL AS missing",
    );
    if include_credentials {
        query.push(", d.id, d.name");
    }
    query.push(
        " FROM connections c LEFT JOIN device_credentials d ON d.id = c.credential_id
                 WHERE c.enabled <> 0 ORDER BY c.name",
    );
    let mut rows = query.build().fetch(super::pool());
    while let Some(row) = rows.try_next().await? {
        let Some((host, port)) = visible_ssh_endpoint(&row)? else {
            continue;
        };
        let bound: bool = row.try_get("bound")?;
        ensure!(
            !bound || !row.try_get::<bool, _>("missing")?,
            InventoryReadIssue::Binding
        );
        let credential = if include_credentials && bound {
            Some(credential_binding(&row)?)
        } else {
            None
        };
        visit(SshPreview {
            name: row.try_get("connection_name")?,
            host,
            port,
            device_profile: row.try_get("device_profile")?,
            device_model: row.try_get("device_model")?,
            software_version: row.try_get("software_version")?,
            credential,
        })?;
    }
    Ok(())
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
        let error = items(&mut connection, None, 1, false)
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
    let error = items(&mut connection, None, 1, false)
        .await
        .err()
        .expect("missing identity");
    assert!(matches!(
        InventoryReadIssue::classify(&error),
        InventoryReadIssue::Identity
    ));
    Ok(())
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

pub(super) async fn advance_credentials(connection: &mut SqliteConnection) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE inventory_catalog SET credential_catalog_revision = credential_catalog_revision + 1
         WHERE singleton = 1 AND credential_catalog_revision < 9007199254740991",
    )
    .execute(connection)
    .await?;
    ensure!(
        updated.rows_affected() == 1,
        "credential catalog unavailable or exhausted"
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

pub(super) async fn rotate_identity(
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
    db::backup::prepare_restore(&path)?;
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
