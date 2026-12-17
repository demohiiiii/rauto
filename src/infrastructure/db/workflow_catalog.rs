use super::pool;
use crate::domain::template::workflow_publication::Publication;
use anyhow::Result;
use sqlx::Row;

#[cfg(any(feature = "cli", test))]
pub async fn set_publication(
    name: &str,
    publication: Option<&Publication>,
) -> Result<(String, i64)> {
    use crate::workflow_template::validation::validate_source;
    use anyhow::Context;
    let mut transaction = pool().begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT workflow_id, workflow_revision, content, publication_json
         FROM tx_workflow_templates WHERE name = ?",
    )
    .bind(name)
    .fetch_optional(&mut *transaction)
    .await?
    .context("workflow template not found")?;
    let workflow_id: String = row.try_get("workflow_id")?;
    let mut revision: i64 = row.try_get("workflow_revision")?;
    if let Some(publication) = publication {
        publication.validate()?;
        let source =
            serde_json::from_str(row.try_get("content")?).context("invalid saved workflow JSON")?;
        validate_source(source)?;
    }
    let encoded = publication.map(serde_json::to_string).transpose()?;
    if encoded != row.try_get::<Option<String>, _>("publication_json")? {
        revision = sqlx::query_scalar(
            "UPDATE tx_workflow_templates SET publication_json = ?, workflow_revision = workflow_revision + 1
             WHERE workflow_id = ? RETURNING workflow_revision",
        )
        .bind(encoded)
        .bind(&workflow_id)
        .fetch_one(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok((workflow_id, revision))
}

#[cfg(feature = "server")]
pub(crate) mod read {
    use super::{Publication, Result, Row, pool};
    use sqlx::{SqliteConnection, sqlite::SqliteRow};

    pub struct PublishedWorkflow {
        pub workflow_id: String,
        pub revision: i64,
        pub name: String,
        pub publication: Publication,
    }

    fn decode(row: &SqliteRow) -> Result<PublishedWorkflow> {
        let publication: Publication = serde_json::from_str(row.try_get("publication_json")?)?;
        publication.validate()?;
        Ok(PublishedWorkflow {
            workflow_id: row.try_get("workflow_id")?,
            revision: row.try_get("workflow_revision")?,
            name: row.try_get("name")?,
            publication,
        })
    }

    pub async fn list() -> Result<Vec<PublishedWorkflow>> {
        sqlx::query(
            "SELECT workflow_id, workflow_revision, name, publication_json
             FROM tx_workflow_templates WHERE publication_json IS NOT NULL ORDER BY name",
        )
        .fetch_all(pool())
        .await?
        .iter()
        .map(decode)
        .collect()
    }

    pub async fn metadata(id: &str) -> Result<Option<PublishedWorkflow>> {
        let row = sqlx::query(
            "SELECT workflow_id, workflow_revision, name, publication_json
             FROM tx_workflow_templates WHERE workflow_id = ? AND publication_json IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(pool())
        .await?;
        row.as_ref().map(decode).transpose()
    }

    pub async fn with_source(
        connection: &mut SqliteConnection,
        id: &str,
    ) -> Result<Option<(PublishedWorkflow, String)>> {
        let row = sqlx::query(
            "SELECT workflow_id, workflow_revision, name, publication_json, content
             FROM tx_workflow_templates WHERE workflow_id = ? AND publication_json IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(connection)
        .await?;
        row.map(|row| Ok((decode(&row)?, row.try_get("content")?)))
            .transpose()
    }

    #[derive(serde::Serialize)]
    pub struct Target {
        pub name: String,
        pub revision: i64,
        pub host: Option<String>,
        pub port: Option<u16>,
        pub device_profile: Option<String>,
        pub enabled: bool,
        pub credential_ready: bool,
        pub credential_id: Option<String>,
        pub credential_revision: Option<i64>,
        pub ssh_security: Option<crate::domain::connection::SshSecurityProfile>,
        pub linux_shell_flavor: Option<crate::domain::device::LinuxShellFlavor>,
        pub output_encoding: crate::domain::device::DeviceEncoding,
        pub connect_timeout_secs: Option<u64>,
    }

    pub async fn target(connection: &mut SqliteConnection, id: &str) -> Result<Option<Target>> {
        let Some(row) = sqlx::query(
            "SELECT c.name, c.revision, c.host, c.port, c.device_profile, c.enabled, c.credential_id,
                    c.ssh_security, c.linux_shell_flavor, c.output_encoding, c.connect_timeout_secs,
                    d.revision AS credential_revision, d.auth_type, trim(d.username) != '' AS has_user,
                    length(d.password_ref) > 0 AS has_secret, d.auth_metadata_json
             FROM connections c LEFT JOIN device_credentials d ON d.id = c.credential_id
             WHERE c.connection_id = ?",
        )
        .bind(id)
        .fetch_optional(connection)
        .await? else {
            return Ok(None);
        };
        let connect_timeout_secs = row
            .try_get::<Option<i64>, _>("connect_timeout_secs")?
            .map(u64::try_from)
            .transpose()?;
        crate::domain::connection::validate_persisted_connect_timeout(connect_timeout_secs)?;
        Ok(Some(Target {
            name: row.try_get("name")?,
            revision: row.try_get("revision")?,
            host: crate::domain::connection::normalize_optional_text(row.try_get("host")?),
            port: row
                .try_get::<Option<i64>, _>("port")?
                .map(u16::try_from)
                .transpose()?,
            device_profile: row.try_get("device_profile")?,
            enabled: row.try_get::<i64, _>("enabled")? == 1,
            credential_ready:
                crate::infrastructure::db::device_credential_store::configured_for_plan(&row)?,
            credential_id: row.try_get("credential_id")?,
            credential_revision: row.try_get("credential_revision")?,
            ssh_security: row.try_get::<Option<&str>, _>("ssh_security")?
                .map(crate::infrastructure::db::connection_store::helpers::parse_ssh_security_profile).transpose()?,
            linux_shell_flavor: row.try_get::<Option<&str>, _>("linux_shell_flavor")?.map(str::parse).transpose()?,
            output_encoding: row.try_get::<&str, _>("output_encoding")?.parse()?,
            connect_timeout_secs,
        }))
    }
}
