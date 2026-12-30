use crate::domain::connection::InventoryItem;
use crate::domain::credential::{CredentialInventoryItem, DeviceAuthType};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

#[derive(Serialize)]
pub struct Capabilities {
    pub api_version: u8,
    pub instance_id: String,
    pub catalog_epoch: String,
    pub capabilities: &'static [&'static str],
    pub limits: Limits,
}

#[derive(Serialize)]
pub struct Limits {
    pub max_page_size: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_proxy_sessions: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_idle_timeout_secs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_max_lifetime_secs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_session_detach_grace_secs: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityInclude {
    Bastion,
    Credentials,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityQuery {
    pub include: Option<CapabilityInclude>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionInclude {
    Credentials,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionQuery {
    pub include: Option<ConnectionInclude>,
    pub limit: Option<u16>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    pub limit: Option<u16>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CredentialExportRequest {
    pub expected_credential_catalog_revision: Option<u64>,
    pub credential_ids: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct CredentialExportResponse {
    pub instance_id: String,
    pub catalog_epoch: String,
    pub credential_catalog_revision: i64,
    pub items: Vec<CredentialSecretItem>,
}

#[derive(Serialize)]
pub(crate) struct CredentialSecretItem {
    pub credential_id: String,
    pub revision: i64,
    pub name: String,
    pub username: String,
    pub auth_type: DeviceAuthType,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_path: Option<String>,
    pub passphrase: Option<String>,
    pub enable_enabled: bool,
    pub enable_password: Option<String>,
}

impl Drop for CredentialSecretItem {
    fn drop(&mut self) {
        self.password.zeroize();
        self.private_key.zeroize();
        self.private_key_path.zeroize();
        self.passphrase.zeroize();
        self.enable_password.zeroize();
    }
}

#[derive(Serialize)]
pub struct BoundConnection {
    #[serde(flatten)]
    pub connection: InventoryItem,
    pub credential_id: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum InventoryItems {
    Connections(Vec<InventoryItem>),
    BoundConnections(Vec<BoundConnection>),
    Credentials(Vec<CredentialInventoryItem>),
}

#[derive(Serialize)]
pub struct InventoryPage {
    pub instance_id: String,
    pub catalog_epoch: String,
    pub catalog_revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_catalog_revision: Option<i64>,
    pub scope_id: &'static str,
    pub items: InventoryItems,
    pub next_cursor: Option<String>,
    pub complete: bool,
}

#[derive(Serialize)]
pub struct IntegrationError {
    pub code: &'static str,
    pub message: String,
    pub trace_id: String,
}
