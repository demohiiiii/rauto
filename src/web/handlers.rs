use crate::config::{connection_store, connection_store::SavedConnection};
use crate::web::error::ApiError;
use crate::web::models::{
    ApiResponse, ConfigBatchFetchRequest, ConfigBatchFetchResponse, ConfigFetchRequest,
    ConfigFetchResponse, ConnectionRequest, ExecBatchExecuteRequest, ExecBatchExecuteResponse,
    ExecRequest, ExecResponse, ExecuteInteractiveRequest, ExecuteInteractiveResponse,
    ExecuteOrchestrationRequest, ExecuteOrchestrationResponse, ExecuteTemplateRequest,
    ExecuteTemplateResponse, ExecuteTxWorkflowRequest, ExecuteTxWorkflowResponse,
    ExecuteUploadRequest, ExecuteUploadResponse, InteractiveBatchExecuteRequest,
    InteractiveBatchExecuteResponse, RenderRequest, RenderResponse, SavedConnectionDetail,
    ShowBatchExecuteRequest, ShowBatchExecuteResponse, ShowExecuteRequest, ShowExecuteResponse,
    ShowObjectsResponse,
};
use crate::web::state::AppState;
#[cfg(feature = "agent")]
use axum::http::StatusCode;
use axum::{
    Json,
    extract::{Query, State},
};
use std::sync::Arc;

#[cfg(feature = "agent")]
mod async_tasks;
mod command_templates;
mod config_catalog;
mod connections;
mod credentials;
mod device_config_history;
mod device_discovery;
mod execute;
pub(crate) mod integrations;
pub(crate) mod interactive_templates;
mod json_templates;
mod maintenance;
mod netfact;
mod profiles;
mod replay;
mod schedules;
mod show_objects_custom;
mod textfsm_custom;
mod textfsm_exports;
#[cfg(feature = "agent")]
use crate::application::execution::{queue_exec_async_task, queue_template_async_task};
#[cfg(feature = "agent")]
use crate::interfaces::api::models::AsyncTaskAcceptedResponse;
#[cfg(feature = "agent")]
pub(crate) use async_tasks::{queue_orchestration_async_task, queue_tx_workflow_async_task};
pub use command_templates::{
    create_template, delete_template, get_template, inspect_command_template, list_templates,
    update_template,
};
#[cfg(feature = "agent")]
pub use config_catalog::{
    ConfigCatalogQuery, DeleteConfigCommandRequest, UpsertConfigCommandRequest,
    VolatilePatternRequest,
};
pub use config_catalog::{
    add_config_volatile_pattern, delete_config_command, list_config_commands,
    list_config_volatile_patterns, remove_config_volatile_pattern, upsert_config_command,
};
pub use connections::{
    connect_connection, delete_connection, delete_connection_history, delete_inventory_group,
    delete_inventory_label, delete_session_history, detect_connection_facts, disconnect_connection,
    get_connection, get_connection_history, get_connection_history_detail, get_inventory_group,
    get_inventory_label, get_session_history_detail, import_connections, list_connections,
    list_inventory_groups, list_inventory_labels, list_session_history,
    list_session_history_devices, test_connection, upsert_connection, upsert_inventory_group,
    upsert_inventory_label,
};
pub use credentials::{
    create_credential, delete_credential, get_credential, import_credentials, list_credentials,
    update_credential,
};
pub use device_config_history::{
    delete_device_config_snapshot, get_device_config_snapshot, list_device_config_history,
    list_device_config_history_devices,
};
pub use device_discovery::{
    cancel_device_discovery_run, create_device_discovery_run, get_device_discovery_run,
    import_device_discovery_results, list_device_discovery_runs,
};
#[cfg(feature = "agent")]
pub use execute::{
    ShowObjectsQuery, exec_command_async, execute_orchestration_async, execute_template_async,
    execute_tx_workflow_async,
};
pub use execute::{
    exec_command, execute_exec_batch, execute_interactive, execute_interactive_batch,
    execute_orchestration, execute_show, execute_show_batch, execute_template, execute_tx_workflow,
    execute_upload, fetch_config, fetch_config_batch, list_show_objects, render_template,
};
pub use interactive_templates::{
    create_interactive_template, delete_interactive_template, get_builtin_interactive_template,
    get_interactive_template, inspect_interactive_template, list_builtin_interactive_templates,
    list_interactive_templates, update_interactive_template,
};
pub use json_templates::{
    create_orchestration_template, create_tx_block_template, create_tx_workflow_template,
    delete_orchestration_template, delete_tx_block_template, delete_tx_workflow_template,
    get_orchestration_template, get_tx_block_template, get_tx_workflow_template,
    list_orchestration_templates, list_tx_block_templates, list_tx_workflow_templates,
    preview_tx_workflow_template, update_orchestration_template, update_tx_block_template,
    update_tx_workflow_template,
};
pub use maintenance::{
    add_blacklist_pattern, check_blacklist_command, create_backup, delete_blacklist_pattern,
    download_backup, download_connection_import_template, download_credential_import_template,
    get_task_run_detail, health, list_backups, list_blacklist_patterns, list_task_runs,
    restore_backup,
};
pub use netfact::{bind_normalizer, get_normalizer, list_normalizers, register_normalizer};
pub use netfact::{
    collect_binding, delete_binding, discard_delivery, inherit_binding, list_bindings,
    list_deliveries, list_sinks, retry_delivery, status, upsert_binding,
};
pub use netfact::{
    delete_binding_rule, list_binding_rules, preview_binding_rule, upsert_binding_rule,
};
pub use profiles::{
    create_or_update_custom_profile, delete_custom_profile, diagnose_profile,
    get_builtin_profile_detail, get_builtin_profile_form, get_custom_profile,
    get_custom_profile_form, get_profile_modes, list_profiles, profiles_overview,
    upsert_custom_profile_form,
};
pub use replay::replay_session;
pub use schedules::{
    create_schedule, delete_schedule, disable_schedule, enable_schedule, get_schedule,
    list_schedule_runs, list_schedules, preview_schedule, run_schedule_now, update_schedule,
};
#[cfg(feature = "agent")]
pub use show_objects_custom::{
    CustomShowObjectQuery, DeleteCustomShowObjectRequest, UpsertCustomShowObjectRequest,
};
pub use show_objects_custom::{
    delete_custom_show_object, list_custom_show_objects, upsert_custom_show_object,
};
#[cfg(feature = "agent")]
pub use textfsm_custom::{
    CreateTextfsmTemplateRequest, DeleteTextfsmMappingRequest, TextfsmMappingQuery,
    UpdateTextfsmTemplateRequest, UpsertTextfsmMappingRequest,
};
pub use textfsm_custom::{
    create_textfsm_template, delete_textfsm_mapping, delete_textfsm_template, get_textfsm_template,
    list_textfsm_mappings, list_textfsm_templates, update_textfsm_template, upsert_textfsm_mapping,
};
pub use textfsm_exports::export_textfsm_excel;

#[derive(Debug, serde::Deserialize)]
pub struct HistoryQuery {
    pub limit: Option<usize>,
}

#[derive(Debug, serde::Deserialize)]
pub struct SessionHistoryQuery {
    pub limit: Option<usize>,
    pub connection_name: Option<String>,
    pub temporary_host: Option<String>,
    pub temporary_port: Option<u16>,
}

fn saved_connection_detail_response(
    name: &str,
    path: &std::path::Path,
    data: &SavedConnection,
) -> SavedConnectionDetail {
    SavedConnectionDetail {
        name: name.to_string(),
        path: path.to_string_lossy().to_string(),
        has_password: connection_store::has_saved_password(data),
        has_enable_password: connection_store::has_saved_enable_password(data),
        credential_name: data
            .credential_id
            .as_deref()
            .and_then(|id| crate::config::device_credential_store::get_credential(id).ok())
            .map(|credential| credential.name),
        credential_required: data
            .credential_id
            .as_deref()
            .and_then(|id| crate::config::device_credential_store::get_credential(id).ok())
            .is_none(),
        connection: ConnectionRequest {
            keep_alive: None,
            connection_name: Some(name.to_string()),
            host: data.host.clone(),
            credential_id: data.credential_id.clone(),
            port: data.port,
            connect_timeout_secs: data.connect_timeout_secs,
            device_model: data.device_model.clone(),
            software_version: data.software_version.clone(),
            ssh_security: data.ssh_security,
            linux_shell_flavor: data.linux_shell_flavor,
            output_encoding: Some(data.output_encoding),
            device_profile: data.device_profile.clone(),
            enabled: data.enabled,
            labels: data.labels.clone(),
            groups: data.groups.clone(),
            vars: data.vars.clone(),
        },
    }
}

#[cfg(test)]
mod tests;

mod timers;
pub use timers::{
    create_timer, delete_timer, disable_timer, enable_timer, get_timer, list_timers, update_timer,
};
