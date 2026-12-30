use crate::domain::connection::InventoryItem;
use crate::domain::credential::{CredentialInventoryItem, DeviceAuthType};
use crate::domain::task::workflow::{BlockCounts, WorkflowEvent, WorkflowReason, WorkflowStatus};
use crate::domain::task::{TaskOperation, TaskResultOutcome};
use crate::domain::template::workflow_publication::{Parameter, PlanBlocker, Risk};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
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
    Workflows,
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

#[derive(Serialize)]
pub(crate) struct WorkflowSummary {
    pub allow_submit: bool,
    pub workflow_id: String,
    pub workflow_revision: i64,
    pub name: String,
    pub description: String,
    pub risk: Risk,
}

#[derive(Serialize)]
pub(crate) struct WorkflowDetail {
    #[serde(flatten)]
    pub summary: WorkflowSummary,
    pub parameters: BTreeMap<String, Parameter>,
    pub min_targets: u8,
    pub max_targets: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlanTarget {
    pub connection_id: String,
    pub revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SubmitRequest {
    pub plan_id: String,
    pub shared_session_id: Option<String>,
    pub shared_session_policy: Option<super::SharedSessionPolicy>,
    pub pre_exec_policy: Option<super::PreExecPolicy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskQuery {
    #[serde(default)]
    pub after_seq: u64,
}

#[derive(Serialize)]
pub(crate) struct TargetResult {
    pub connection_id: String,
    pub counts: BlockCounts,
    pub reason: Option<WorkflowReason>,
}

#[derive(Serialize)]
pub(crate) struct WorkflowTaskView {
    pub task_id: String,
    pub operation: TaskOperation,
    pub status: WorkflowStatus,
    pub outcome: Option<TaskResultOutcome>,
    pub targets: [TargetResult; 1],
    pub events: Vec<WorkflowEvent>,
    pub next_seq: u64,
    pub has_more: bool,
}

#[derive(Serialize)]
pub(crate) struct Cancellation {
    pub task_id: String,
    pub status: WorkflowStatus,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlanRequest {
    pub workflow_id: String,
    pub workflow_revision: i64,
    pub targets: Vec<PlanTarget>,
    #[serde(default)]
    pub parameters: BTreeMap<String, Value>,
}

#[derive(Serialize)]
pub(crate) struct PlannedTarget {
    #[serde(flatten)]
    pub target: PlanTarget,
    pub name: String,
    pub host: Option<String>,
    pub port: Option<u16>,
}

#[derive(Serialize)]
pub(crate) struct PlanBlock {
    pub block: usize,
    pub step_count: usize,
    pub fail_fast: bool,
    pub rollback_policy: &'static str,
}

#[derive(Serialize)]
pub(crate) struct WorkflowPlan {
    pub plan_id: Option<String>,
    pub expires_at: Option<String>,
    pub workflow_id: String,
    pub workflow_revision: i64,
    pub targets: [PlannedTarget; 1],
    pub steps: Vec<PlanBlock>,
    pub warnings: Vec<&'static str>,
    pub blockers: Vec<PlanBlocker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub can_submit: bool,
}
