use super::ConnectionRequest;
use crate::domain::task::TaskResultSummary;
use rneter::session::MultilineMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "server")]
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedSessionPolicy {
    Isolated,
    AttachIfActive,
    RequireShared,
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreExecPolicy {
    RejectDirtyLine,
    ClearLine,
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
pub struct SharedExecutionOptions {
    pub shared_session_id: Option<String>,
    pub shared_session_policy: Option<SharedSessionPolicy>,
    pub pre_exec_policy: Option<PreExecPolicy>,
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
pub struct SharedExecutionRequest<T> {
    #[serde(flatten)]
    pub options: SharedExecutionOptions,
    #[serde(flatten)]
    pub request: T,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct UpsertConnectionRequest {
    #[serde(default)]
    pub connection: ConnectionRequest,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ExecutionTargetOptions {
    #[serde(default)]
    pub connection: Option<ConnectionRequest>,
    pub record_level: Option<RecordLevel>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ManagedTaskOptions {
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DryRunOptions {
    pub dry_run: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SessionRetryOptions {
    #[serde(default)]
    pub max_retries: Option<usize>,
    #[serde(default)]
    pub initial_backoff_ms: Option<u64>,
    #[serde(default)]
    pub max_backoff_ms: Option<u64>,
    #[serde(default)]
    pub retry_authentication_errors: Option<bool>,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecRequest {
    pub command: String,
    #[serde(default)]
    pub multiline_mode: MultilineMode,
    pub mode: Option<String>,
    pub textfsm_template: Option<String>,
    #[serde(default)]
    pub parse_textfsm: bool,
    #[serde(default)]
    pub textfsm_vendor: Option<String>,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecResponse {
    pub output: String,
    pub exit_code: Option<i32>,
    pub outputs: Vec<CommandResult>,
    pub parsed_output: Option<Value>,
    pub parse_error: Option<String>,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ShowObjectEntry {
    pub object: String,
    pub command: String,
    pub mode: Option<String>,
    pub textfsm_mapping_command: Option<String>,
    pub source: String,
    pub textfsm_template_name: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ShowObjectsResponse {
    pub platform: Option<String>,
    pub objects: Vec<ShowObjectEntry>,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ShowExecuteRequest {
    pub object: String,
    pub mode: Option<String>,
    #[serde(default)]
    pub no_parse: bool,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ShowExecuteResponse {
    #[serde(default)]
    pub netfact_deliveries: Vec<crate::domain::netfact::QueuedDelivery>,
    pub object: String,
    pub platform: String,
    pub command: String,
    pub mode: String,
    pub source: String,
    pub textfsm_mapping_command: Option<String>,
    pub textfsm_template_name: Option<String>,
    pub output: String,
    pub all: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub parsed_output: Option<Value>,
    pub parse_error: Option<String>,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ShowBatchExecuteRequest {
    pub object: String,
    #[serde(default)]
    pub objects: Vec<String>,
    pub mode: Option<String>,
    #[serde(default)]
    pub no_parse: bool,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default, alias = "tags")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    pub record_level: Option<RecordLevel>,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ShowBatchTargetResponse {
    #[serde(default)]
    pub netfact_deliveries: Vec<crate::domain::netfact::QueuedDelivery>,
    pub target: String,
    pub host: String,
    pub profile: String,
    pub object: String,
    pub platform: String,
    pub command: String,
    pub mode: String,
    pub source: String,
    pub textfsm_mapping_command: Option<String>,
    pub textfsm_template_name: Option<String>,
    pub output: Option<String>,
    pub all: Option<String>,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub parsed_output: Option<Value>,
    pub parse_error: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ShowBatchExecuteResponse {
    pub object: String,
    pub targets: Vec<String>,
    pub results: Vec<ShowBatchTargetResponse>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecBatchExecuteRequest {
    #[serde(default)]
    pub command: String,
    pub template_content: Option<String>,
    #[serde(default)]
    pub vars: Value,
    #[serde(default)]
    pub multiline_mode: MultilineMode,
    pub mode: Option<String>,
    pub textfsm_template: Option<String>,
    #[serde(default)]
    pub parse_textfsm: bool,
    #[serde(default)]
    pub textfsm_vendor: Option<String>,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default, alias = "tags")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    pub record_level: Option<RecordLevel>,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecBatchTargetResponse {
    pub outputs: Vec<CommandResult>,
    pub target: String,
    pub host: String,
    pub profile: String,
    pub command: String,
    pub mode: String,
    pub output: Option<String>,
    pub exit_code: Option<i32>,
    pub parsed_output: Option<Value>,
    pub parse_error: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecBatchExecuteResponse {
    pub command: String,
    pub targets: Vec<String>,
    pub results: Vec<ExecBatchTargetResponse>,
    pub result_summary: TaskResultSummary,
}

fn default_config_kind() -> String {
    "running".to_string()
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ConfigFetchRequest {
    #[serde(default = "default_config_kind")]
    pub kind: String,
    #[serde(default)]
    pub include_normalized: bool,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ConfigBatchFetchRequest {
    #[serde(default = "default_config_kind")]
    pub kind: String,
    #[serde(default)]
    pub include_normalized: bool,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default, alias = "tags")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    pub record_level: Option<RecordLevel>,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ConfigFetchTargetResponse {
    pub target: String,
    pub host: String,
    pub profile: String,
    pub kind: String,
    pub command: String,
    pub fetched_at: String,
    pub content: Option<String>,
    pub all: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized_content: Option<String>,
    pub sha256: Option<String>,
    pub normalized_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub netfact_deliveries: Vec<crate::domain::netfact::QueuedDelivery>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ConfigFetchResponse {
    #[serde(flatten)]
    pub target: ConfigFetchTargetResponse,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ConfigBatchFetchResponse {
    pub kind: String,
    pub targets: Vec<String>,
    pub results: Vec<ConfigFetchTargetResponse>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecuteTemplateRequest {
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub template_content: Option<String>,
    #[serde(default)]
    pub vars: Value,
    pub mode: Option<String>,
    #[serde(default)]
    pub multiline_mode: MultilineMode,
    pub textfsm_template: Option<String>,
    #[serde(default)]
    pub parse_textfsm: bool,
    #[serde(default)]
    pub textfsm_vendor: Option<String>,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    #[serde(flatten)]
    pub run: DryRunOptions,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct CommandResult {
    pub command: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub output: Option<String>,
    pub all: Option<String>,
    pub error: Option<String>,
    pub parsed_output: Option<Value>,
    pub parse_error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecuteTemplateResponse {
    pub rendered_commands: String,
    pub executed: Vec<CommandResult>,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderInteractiveRequest {
    pub template_name: Option<String>,
    pub builtin_template_name: Option<String>,
    pub content: Option<String>,
    pub default_mode: Option<String>,
    #[serde(default)]
    pub vars: Value,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecuteInteractiveRequest {
    #[serde(default)]
    pub template_name: Option<String>,
    #[serde(default)]
    pub builtin_template_name: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub vars: Value,
    pub textfsm_template: Option<String>,
    #[serde(default)]
    pub parse_textfsm: bool,
    #[serde(default)]
    pub textfsm_vendor: Option<String>,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecuteInteractiveResponse {
    pub success: bool,
    pub template_name: String,
    pub outputs: Vec<CommandResult>,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct InteractiveBatchExecuteRequest {
    #[serde(default)]
    pub template_name: Option<String>,
    #[serde(default)]
    pub builtin_template_name: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub vars: Value,
    pub textfsm_template: Option<String>,
    #[serde(default)]
    pub parse_textfsm: bool,
    #[serde(default)]
    pub textfsm_vendor: Option<String>,
    #[serde(default)]
    pub textfsm_strict_errors: bool,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default, alias = "tags")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub retry: Option<SessionRetryOptions>,
    pub record_level: Option<RecordLevel>,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct InteractiveBatchTargetResponse {
    pub target: String,
    pub host: String,
    pub profile: String,
    pub success: Option<bool>,
    pub outputs: Vec<CommandResult>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct InteractiveBatchExecuteResponse {
    pub template_name: String,
    pub targets: Vec<String>,
    pub results: Vec<InteractiveBatchTargetResponse>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecuteUploadRequest {
    pub local_path: String,
    pub remote_path: String,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub buffer_size: Option<usize>,
    #[serde(default)]
    pub show_progress: bool,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecuteUploadResponse {
    pub ok: bool,
    pub local_path: String,
    pub remote_path: String,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecuteTxWorkflowRequest {
    #[serde(default)]
    pub preview_commands: bool,
    #[serde(default)]
    pub workflow_template_name: Option<String>,
    #[serde(default)]
    pub workflow_template_content: Option<String>,
    #[serde(default)]
    pub workflow_vars: Value,
    #[serde(default)]
    pub workflow: Value,
    #[serde(flatten)]
    pub run: DryRunOptions,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecuteTxWorkflowResponse {
    pub workflow: Value,
    pub tx_workflow_result: Option<Value>,
    pub recording_jsonl: Option<String>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub struct ExecuteOrchestrationRequest {
    #[serde(default)]
    pub preview_commands: bool,
    #[serde(default)]
    pub plan_template_name: Option<String>,
    #[serde(default)]
    pub plan_template_content: Option<String>,
    #[serde(default)]
    pub plan_vars: Value,
    pub plan: Value,
    pub base_dir: Option<String>,
    #[serde(flatten)]
    pub run: DryRunOptions,
    #[serde(flatten)]
    pub target: ExecutionTargetOptions,
    #[serde(flatten)]
    pub task: ManagedTaskOptions,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct ExecuteOrchestrationResponse {
    pub plan: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_workflows:
        Option<Vec<crate::domain::orchestration::RenderedOrchestrationWorkflow>>,
    pub orchestration_result: Option<Value>,
    pub result_summary: TaskResultSummary,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecordLevel {
    KeyEventsOnly,
    Full,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn orchestration_command_preview_is_opt_in() {
        let ordinary: ExecuteOrchestrationRequest =
            serde_json::from_value(json!({"plan": {}, "dry_run": true})).unwrap();
        assert!(!ordinary.preview_commands);
        let preview: ExecuteOrchestrationRequest =
            serde_json::from_value(json!({"plan": {}, "dry_run": true, "preview_commands": true}))
                .unwrap();
        assert!(preview.preview_commands);
        assert_eq!(preview.run.dry_run, Some(true));
        let ordinary: ExecuteTxWorkflowRequest =
            serde_json::from_value(json!({"workflow": {}, "dry_run": true})).unwrap();
        assert!(!ordinary.preview_commands);
    }

    #[test]
    fn config_fetch_request_accepts_current_connection() {
        let request: ConfigFetchRequest = serde_json::from_value(json!({
            "kind": "startup",
            "include_normalized": true,
            "connection": {
                "host": "192.0.2.10",
                "port": 2222,
                "credential_id": "lab-credential",
                "device_profile": "cisco_ios"
            },
            "record_level": "full"
        }))
        .expect("config fetch request should deserialize");

        assert_eq!(request.kind, "startup");
        assert!(request.include_normalized);
        let connection = request
            .target
            .connection
            .expect("current connection should be present");
        assert_eq!(connection.host.as_deref(), Some("192.0.2.10"));
        assert_eq!(connection.port, Some(2222));
        assert_eq!(connection.credential_id.as_deref(), Some("lab-credential"));
        assert_eq!(connection.device_profile.as_deref(), Some("cisco_ios"));
        assert!(matches!(
            request.target.record_level,
            Some(RecordLevel::Full)
        ));
    }
}
