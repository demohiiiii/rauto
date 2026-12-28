use crate::config::connection_store::{self, SavedConnection};
use crate::config::device_credential_store::CredentialError;
use anyhow::{Result, anyhow};
use std::ops::Deref;

#[derive(Debug, Clone)]
pub struct ResolvedConnection {
    pub saved: SavedConnection,
    pub username: Option<String>,
    pub password: Option<String>,
    pub enable_password: Option<String>,
}

impl Deref for ResolvedConnection {
    type Target = SavedConnection;

    fn deref(&self) -> &Self::Target {
        &self.saved
    }
}

pub(crate) async fn named_connection(name: &str) -> Result<Option<ResolvedConnection>> {
    if connection_store::safe_connection_name(name).is_err() {
        return Ok(None);
    }
    let Some(saved) = connection_store::find_connection_raw(name)
        .await
        .map_err(|_| anyhow!("Unable to load saved connection"))?
    else {
        return Ok(None);
    };
    resolve_connection(saved).await.map(Some)
}

pub(crate) async fn resolve_authentication(
    id: Option<&str>,
    selector: Option<&str>,
    saved: Option<&SavedConnection>,
) -> Result<crate::config::device_credential_store::ResolvedDeviceCredential> {
    use crate::config::device_credential_store::{resolve_credential, select_id};
    if let Some(id) = id {
        return resolve_credential(id).await;
    }
    if let Some(selector) = selector {
        return resolve_credential(&select_id(selector).await?).await;
    }
    let id = saved
        .and_then(|connection| connection.credential_id.as_deref())
        .ok_or_else(|| CredentialError::Invalid("device credential is required".into()))?;
    resolve_credential(id).await
}

async fn resolve_connection(saved: SavedConnection) -> Result<ResolvedConnection> {
    let credential_id = saved.credential_id.as_deref().ok_or_else(|| {
        CredentialError::Invalid("connection requires a device credential".into())
    })?;
    let credential =
        crate::config::device_credential_store::resolve_credential(credential_id).await?;
    let enable_password = credential.runtime_enable_password();
    Ok(ResolvedConnection {
        saved,
        username: Some(credential.username),
        password: Some(credential.password),
        enable_password,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::connection_store::SavedConnection;
    use crate::config::device_credential_store::{DeviceCredentialInput, create_credential};
    use crate::db;
    use anyhow::Result;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolves_saved_connection_authentication_from_credential_reference() -> Result<()> {
        let _guard = db::isolated_test_db();
        db::init_sync()?;
        let credential = create_credential(&DeviceCredentialInput {
            name: format!("resolver-test-{}", rand::random::<u64>()),
            username: "operator".to_string(),
            password: Some("login-secret".to_string()),
            enable_password: Some("enable-secret".to_string()),
            enable_enabled: true,
            ..Default::default()
        })?;
        let saved = SavedConnection {
            host: Some("192.0.2.10".to_string()),
            credential_id: Some(credential.id),
            port: Some(22),
            connect_timeout_secs: None,
            device_model: None,
            software_version: None,
            serial_number: None,
            ssh_security: None,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: Some("cisco_ios".to_string()),
            enabled: true,
            labels: vec![],
            vars: serde_json::json!({}),
            groups: vec![],
        };

        let resolved = resolve_connection(saved).await?;

        assert_eq!(resolved.username.as_deref(), Some("operator"));
        assert_eq!(resolved.password.as_deref(), Some("login-secret"));
        assert_eq!(resolved.enable_password.as_deref(), Some("enable-secret"));
        assert_eq!(resolved.host.as_deref(), Some("192.0.2.10"));
        Ok(())
    }

    #[tokio::test]
    async fn rejects_runtime_resolution_without_a_credential() {
        let saved = SavedConnection {
            host: Some("192.0.2.11".to_string()),
            credential_id: None,
            port: Some(22),
            connect_timeout_secs: None,
            device_model: None,
            software_version: None,
            serial_number: None,
            ssh_security: None,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: None,
            enabled: true,
            labels: vec![],
            vars: serde_json::json!({}),
            groups: vec![],
        };

        let error = resolve_connection(saved)
            .await
            .expect_err("credential is required");
        assert!(error.to_string().contains("credential"));
    }
}
