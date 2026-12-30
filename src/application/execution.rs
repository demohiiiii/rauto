pub(crate) use crate::application::error::ApiError;
pub(crate) use crate::application::state::current_agent_name;
pub(crate) use crate::application::state::{
    AppState, ResolvedConnection, apply_session_retry_options, resolve_autodetect_connection,
};
pub(crate) use crate::application::storage;
pub(crate) use crate::config::interactive_template::{
    InteractiveTemplate, build_interactive_runtime, parse_interactive_template,
    resolve_interactive_runtime_default_mode,
};
pub(crate) use crate::config::interactive_vars::{
    ConnectionParamContext, ResolvedRuntimeVars, resolve_interactive_runtime_vars,
    resolve_runtime_var_aliases,
};
pub(crate) use crate::config::template_connection_refs::{
    enrich_context_with_connection_refs_from_template,
    enrich_context_with_connection_refs_from_value,
};
pub(crate) use crate::config::template_loader;
pub(crate) use crate::config::{command_blacklist, custom_textfsm_store, show_catalog};
pub(crate) use crate::config::{connection_store, content_store, task_store};
pub(crate) use crate::config::{history_store, history_store::HistoryBinding};
pub(crate) use crate::device::DeviceClient;
pub(crate) use crate::domain::template::redaction::Redactor;
pub(crate) use crate::interfaces::api::models::{
    ApiResponse, CommandResult, ConfigBatchFetchRequest, ConfigBatchFetchResponse,
    ConfigFetchRequest, ConfigFetchResponse, ConfigFetchTargetResponse, ConnectionRequest,
    ExecBatchExecuteRequest, ExecBatchExecuteResponse, ExecBatchTargetResponse, ExecRequest,
    ExecResponse, ExecuteInteractiveRequest, ExecuteInteractiveResponse,
    ExecuteOrchestrationRequest, ExecuteOrchestrationResponse, ExecuteTemplateRequest,
    ExecuteTemplateResponse, ExecuteTxWorkflowRequest, ExecuteTxWorkflowResponse,
    ExecuteUploadRequest, ExecuteUploadResponse, InteractiveBatchExecuteRequest,
    InteractiveBatchExecuteResponse, InteractiveBatchTargetResponse, RecordLevel,
    SessionRetryOptions, ShowBatchExecuteRequest, ShowBatchExecuteResponse,
    ShowBatchTargetResponse, ShowExecuteRequest, ShowExecuteResponse, TaskEvent,
};
#[cfg(feature = "server")]
pub(crate) use crate::interfaces::api::models::{RenderRequest, RenderResponse};
#[cfg(any(feature = "server", test))]
pub(crate) use crate::interfaces::api::models::{ShowObjectEntry, ShowObjectsResponse};
pub(crate) use crate::manager_connection_request;
pub(crate) use crate::orchestrator;
pub(crate) use crate::task::{
    TaskCallback, TaskEventLevel, TaskEventType, TaskOperation, TaskResultOutcome, TaskStatus,
    build_error_result_summary, build_result_summary, extract_result_summary, result_counts,
    result_counts_with_skipped, task_result_with_counts, task_result_with_details,
    task_result_with_recording,
};
pub(crate) use crate::template::renderer::Renderer;
pub(crate) use chrono::Utc;
pub(crate) use rneter::session::{
    Command, CommandDynamicParams, CommandInteraction, MultilineMode, SessionRecordLevel,
    SessionRecorder,
};
#[cfg(feature = "agent")]
pub(crate) use rneter::session::{SessionEvent, SessionRecordEntry};
pub(crate) use serde::Serialize;
pub(crate) use serde_json::{Value, json};
pub(crate) use std::collections::BTreeSet;
#[cfg(feature = "agent")]
pub(crate) use std::collections::HashMap;
pub(crate) use std::path::PathBuf;
pub(crate) use std::sync::Arc;
pub(crate) use std::time::Instant;
#[cfg(feature = "agent")]
pub(crate) use tokio::sync::oneshot;
#[cfg(feature = "agent")]
pub(crate) use tokio::task::JoinHandle;
pub(crate) use tracing::warn;

pub(crate) use crate::application::async_tasks::*;
pub(crate) use crate::application::runtime::*;
pub(crate) use crate::application::task_events::*;

pub(crate) use crate::application::state::RunningTaskGuard;
pub(crate) use rneter::session::{ConnectionRequest as ManagerConnectionRequest, ExecutionContext};

mod config_fetch;
mod interactive_upload;
mod orchestration;
mod standard;
mod tx_workflow;

use crate::interfaces::api::models::{CommandErrorPolicy, JsonInputMode};

pub(crate) use orchestration::execute_orchestration_with_input_mode;
pub(crate) use standard::execute_template_with_error_policy;
pub(crate) use tx_workflow::execute_tx_workflow_with_input_mode;

use crate::application::netfact::collect::CollectionPlan;
#[cfg(feature = "server")]
use crate::application::shared_sessions::{Selection, SharedBatch, SharedRun};
pub(crate) use config_fetch::execute_config_fetch_request;
#[cfg(feature = "server")]
pub(crate) use config_fetch::execute_scheduled_config_batch;
pub use config_fetch::{fetch_config, fetch_config_batch};
#[cfg(feature = "server")]
pub(crate) use interactive_upload::execute_interactive_batch_bound;
pub use interactive_upload::{execute_interactive, execute_interactive_batch, execute_upload};
#[cfg(feature = "agent")]
pub use orchestration::execute_orchestration;
#[cfg(feature = "server")]
pub(crate) use orchestration::execute_orchestration_bound;
#[cfg(feature = "server")]
pub(crate) use orchestration::execute_scheduled_orchestration;
pub(crate) use standard::execute_show_with_plan;
#[cfg(feature = "server")]
pub use standard::{ShowObjectsQuery, execute_template, list_show_objects, render_template};
pub use standard::{exec_command, execute_exec_batch, execute_show, execute_show_batch};
#[cfg(feature = "server")]
pub(crate) use standard::{execute_exec_batch_bound, resolve_batch_target_names};
#[cfg(feature = "server")]
pub(crate) use tx_workflow::execute_scheduled_tx_workflow;
#[cfg(feature = "agent")]
pub use tx_workflow::execute_tx_workflow;
#[cfg(feature = "server")]
pub(crate) use tx_workflow::execute_tx_workflow_bound;
#[cfg(feature = "server")]
pub(crate) use tx_workflow::validated_workflow;

/// Stage and message prefix used for the terminal "failed" task event.
struct TaskFailureEvent {
    stage: &'static str,
    message_prefix: &'static str,
}

/// History metadata recorded alongside a captured session recording.
struct RecordedHistory<'a> {
    kind: &'a str,
    name: &'a str,
    mode: Option<&'a str>,
    redactor: &'a Redactor,
}

#[cfg(feature = "server")]
async fn execute_shared_flow(
    mut run: SharedRun,
    conn: &ResolvedConnection,
    flow: rneter::session::CommandFlow,
    level: Option<RecordLevel>,
    history: RecordedHistory<'_>,
) -> Result<rneter::session::CommandFlowOutput, ApiError> {
    let recorder = crate::config::session_recording::redacting_recorder(
        session_record_level(level.unwrap_or(RecordLevel::KeyEventsOnly)),
        &conn.auth,
        conn.enable_password.as_deref(),
    );
    let recorder =
        crate::config::session_recording::with_template_redaction(recorder, history.redactor);
    run.record_with(recorder.clone());
    let sensitive = crate::application::shared_sessions::needs_private_output(
        &flow,
        history.redactor,
        &conn.auth,
        conn.enable_password.as_deref(),
    );
    let output = run.execute(conn, flow, sensitive).await;
    if let Ok(jsonl) = recorder.to_jsonl() {
        let mut name = history.name.to_owned();
        rneter::session::AuthenticationRedactor::new(&conn.auth, conn.enable_password.as_deref())
            .redact(&mut name);
        persist_history_jsonl(conn, history.kind, &name, history.mode, level, &jsonl).await;
    }
    output
}

fn redact_command_result(result: &mut CommandResult, redactor: &Redactor) {
    redactor.redact(&mut result.command);
    for text in [
        &mut result.output,
        &mut result.all,
        &mut result.error,
        &mut result.parse_error,
    ]
    .into_iter()
    .flatten()
    {
        redactor.redact(text);
    }
    if let Some(value) = &mut result.parsed_output {
        redactor.redact_data(value);
    }
}

/// Creates the task report context and running-task guard, then emits the
/// "started" event. Shared prologue for the synchronous execute handlers.
async fn begin_reported_task(
    state: &Arc<AppState>,
    operation: TaskOperation,
    task_id: Option<String>,
    started: TaskEventInput,
) -> Result<(Option<TaskReportContext>, Option<RunningTaskGuard>), ApiError> {
    begin_reported_task_with_tracking(state, operation, task_id, started, false).await
}

async fn begin_reported_task_with_tracking(
    state: &Arc<AppState>,
    operation: TaskOperation,
    task_id: Option<String>,
    started: TaskEventInput,
    scheduled: bool,
) -> Result<(Option<TaskReportContext>, Option<RunningTaskGuard>), ApiError> {
    #[cfg(not(feature = "agent"))]
    let task_ctx =
        TaskReportContext::from_request(operation, task_id, scheduled || state.is_managed());
    #[cfg(feature = "agent")]
    let task_ctx = if let Some(accepted) = &state.accepted_task {
        Some(accepted.clone())
    } else if let Some(mut context) =
        TaskReportContext::from_request(operation, task_id, scheduled || state.is_managed())
    {
        if !scheduled {
            let guard = start_inline_task(state, &mut context).await?;
            let task_ctx = Some(context);
            emit_task_event(state, &task_ctx, started).await;
            return Ok((task_ctx, guard));
        }
        if state.is_managed() {
            context.reporter = state.agent_tasks().start_reporting(state, operation).ok();
        }
        Some(context)
    } else {
        None
    };
    let task_guard = state.acquire_task_guard(task_ctx.is_some());
    emit_task_event(state, &task_ctx, started).await;
    Ok((task_ctx, task_guard))
}

/// Emits the terminal task events, reports the task callback, and converts
/// the execution result into the HTTP response. Shared epilogue for the
/// synchronous execute handlers.
///
/// `on_ok` builds the handler-specific success events; `response_failure`
/// returns a failure message when a structurally-Ok response should still be
/// reported as a failed task callback (e.g. an uncommitted tx block).
async fn finish_reported_task<T: Serialize>(
    state: Arc<AppState>,
    task_ctx: Option<TaskReportContext>,
    task_guard: Option<RunningTaskGuard>,
    result: Result<T, ApiError>,
    failure: TaskFailureEvent,
    on_ok: impl FnOnce(&T) -> Vec<TaskEventInput>,
    response_failure: impl FnOnce(&T) -> Option<&'static str>,
) -> Result<ApiResponse<T>, ApiError> {
    let events = match (&task_ctx, &result) {
        (None, _) => Vec::new(),
        (Some(_), Ok(response)) => on_ok(response),
        (Some(_), Err(err)) => vec![
            TaskEventInput::new(
                "failed",
                format!("{}: {}", failure.message_prefix, err.message),
            )
            .with_stage(failure.stage)
            .with_level("error"),
        ],
    };
    let response_failure_message = result.as_ref().ok().and_then(response_failure);
    let envelope_result = result.and_then(|response| {
        let summary = extract_result_summary(&response)
            .ok_or_else(|| ApiError::internal("execution response is missing result_summary"))?;
        Ok(ApiResponse::completed(response, summary))
    });
    let Some(context) = task_ctx.as_ref() else {
        return envelope_result;
    };
    let callback = build_task_callback(&state, context, &envelope_result, response_failure_message);
    #[cfg(feature = "agent")]
    let inline = task_guard
        .as_ref()
        .is_some_and(|guard| guard.interrupted.is_some());
    let owner = state.clone();
    let finish = async move {
        let _guard = task_guard;
        for event in events {
            emit_task_event(&owner, &task_ctx, event).await;
        }
        if let Some(context) = task_ctx {
            finish_task_callback(&context, callback).await?;
        }
        Ok::<(), ApiError>(())
    };
    #[cfg(feature = "agent")]
    if inline {
        let (reply, receipt) = oneshot::channel();
        state.agent_tasks().finalize(async move {
            let _ = reply.send(finish.await);
        });
        receipt
            .await
            .map_err(|_| ApiError::internal("Unable to finish task"))??;
        return envelope_result;
    }
    finish.await?;
    envelope_result
}

/// Runs a pooled execution, optionally with live session recording,
/// and returns the execution result plus the recording JSONL when the caller
/// requested a record level. Shared by the tx block and tx workflow handlers.
async fn run_recorded_manager_execution<R, F>(
    state: &Arc<AppState>,
    task_ctx: &Option<TaskReportContext>,
    conn: &ResolvedConnection,
    record_level: Option<RecordLevel>,
    #[cfg(feature = "agent")] recording_plan: RecordingEventPlan,
    history: RecordedHistory<'_>,
    execute: F,
) -> Result<(R, Option<String>), ApiError>
where
    F: AsyncFnOnce(
        ManagerConnectionRequest,
        ExecutionContext,
        Option<SessionRecorder>,
    ) -> Result<R, ApiError>,
{
    let requested_record_level = to_record_level(record_level);
    let live_record_level = if task_ctx.is_some() {
        requested_record_level.or(Some(SessionRecordLevel::KeyEventsOnly))
    } else {
        requested_record_level
    };
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let result = if let Some(level) = live_record_level {
        let request = manager_connection_request(
            conn.username.clone(),
            conn.host.clone(),
            conn.port,
            conn.auth.clone(),
            conn.enable_password.clone(),
            handler,
            conn.output_encoding,
        );
        let recorder = crate::config::session_recording::redacting_recorder(
            level,
            &conn.auth,
            conn.enable_password.as_deref(),
        );
        let recorder =
            crate::config::session_recording::with_template_redaction(recorder, history.redactor);
        #[cfg(feature = "agent")]
        let forwarder = spawn_recording_event_forwarder(state, task_ctx, &recorder, recording_plan);
        let execution_result = execute(
            request,
            // Per-run recorder pools must still expire after this execution.
            conn.execution_context().with_keep_alive(false),
            Some(recorder.clone()),
        )
        .await;
        #[cfg(feature = "agent")]
        if let Some(forwarder) = forwarder {
            let expected_entries = recorder.position().map_err(ApiError::from)?;
            forwarder.finish(expected_entries).await;
        }
        let result = execution_result?;
        let recording_jsonl = if requested_record_level.is_some() {
            let jsonl_raw = recorder.to_jsonl().map_err(ApiError::from)?;
            let jsonl = normalize_recording_jsonl_for_web_level(record_level, &jsonl_raw);
            if history_store::save_recording(
                HistoryBinding {
                    connection_name: conn.connection_name.as_deref(),
                    host: &conn.host,
                    port: conn.port,
                    username: &conn.username,
                    device_profile: &conn.device_profile,
                },
                history.kind,
                history.name,
                history.mode,
                record_level_name(record_level),
                &jsonl,
            )
            .await
            .is_err()
            {
                warn!("failed to persist execution history");
            }
            Some(jsonl)
        } else {
            None
        };
        (result, recording_jsonl)
    } else {
        let request = manager_connection_request(
            conn.username.clone(),
            conn.host.clone(),
            conn.port,
            conn.auth.clone(),
            conn.enable_password.clone(),
            handler,
            conn.output_encoding,
        );
        let result = execute(request, conn.execution_context(), None).await?;
        (result, None)
    };
    remember_connection(state, conn).await?;
    Ok(result)
}

async fn remember_connection(state: &AppState, conn: &ResolvedConnection) -> Result<(), ApiError> {
    let Some(name) = &state.defaults.save_connection else {
        return Ok(());
    };
    connection_store::store_connection(
        name,
        connection_store::SavedConnection {
            credential_id: conn.credential_id.clone(),
            host: Some(conn.host.clone()),
            port: Some(conn.port),
            connect_timeout_secs: conn.connect_timeout_secs,
            device_model: None,
            software_version: None,
            serial_number: None,
            ssh_security: Some(conn.ssh_security),
            linux_shell_flavor: conn.linux_shell_flavor,
            output_encoding: conn.output_encoding,
            device_profile: Some(conn.device_profile.clone()),
            enabled: true,
            labels: vec![],
            groups: vec![],
            vars: conn.vars.clone(),
        },
    )
    .await
    .map_err(|_| ApiError::internal("Unable to persist saved connection"))?;
    state.inventory_changed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::application::options::ConnectionDefaults;

    fn unmanaged_state() -> Arc<AppState> {
        AppState::new(ConnectionDefaults::default())
    }

    #[cfg(feature = "agent")]
    #[tokio::test]
    async fn agent_tasks_finish_inline_results_after_caller_disconnects() -> anyhow::Result<()> {
        use crate::agent::{config::AgentConfig, registration::AgentRegistrar};
        use crate::infrastructure::db;

        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let sink = serde_json::from_value(json!({
            "id":"fixture", "endpoint":"http://127.0.0.1:1", "space_id":"fixture",
            "auth":{"mode":"none", "agent_id":"fixture"}
        }))?;
        let registrar = AgentRegistrar::new(AgentConfig::new(sink, 30, 0).unwrap());
        let state = AppState::managed(Default::default(), Arc::new(registrar), None);
        let (context, guard) = begin_reported_task(
            &state,
            TaskOperation::Exec,
            Some("inline".into()),
            TaskEventInput::new("started", "Starting"),
        )
        .await
        .unwrap();
        let lock = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        let summary = build_result_summary(TaskOperation::Exec, TaskResultOutcome::Success, "Done");
        let mut finishing = Box::pin(finish_reported_task(
            state.clone(),
            context,
            guard,
            Ok(json!({"result_summary":summary, "output":"fixture"})),
            TaskFailureEvent {
                stage: "command",
                message_prefix: "Command failed",
            },
            |_| vec![TaskEventInput::new("completed", "Done")],
            |_| None,
        ));
        assert!(futures_util::poll!(&mut finishing).is_pending());
        drop(finishing);
        state.begin_shutdown();
        lock.rollback().await?;
        state.agent_tasks().drain().await;
        assert_eq!(state.running_task_count(), 0);
        let detail = task_store::task_detail("inline").await?.unwrap();
        assert_eq!(detail.run.status, "success");
        assert_eq!(detail.run.result.unwrap()["data"]["output"], "fixture");
        assert_eq!(detail.events.len(), 2);
        assert_eq!(detail.events[1].event_type, "completed");
        drop(state);
        db::close_test_db(&path).await;
        Ok(())
    }

    #[tokio::test]
    async fn begin_reported_task_is_inert_without_managed_context() {
        let state = unmanaged_state();
        let (task_ctx, task_guard) = begin_reported_task(
            &state,
            TaskOperation::Exec,
            Some("task-1".to_string()),
            TaskEventInput::new("started", "Starting"),
        )
        .await
        .unwrap();
        assert!(task_ctx.is_none());
        assert!(task_guard.is_none());
    }

    #[tokio::test]
    async fn finish_reported_task_maps_success_without_building_untracked_events() {
        let state = unmanaged_state();
        let mut on_ok_called = false;
        let summary = build_result_summary(
            TaskOperation::Exec,
            TaskResultOutcome::Success,
            "Command completed",
        );
        let response = finish_reported_task(
            state,
            None,
            None,
            Ok::<_, ApiError>(json!({
                "ok": true,
                "result_summary": summary
            })),
            TaskFailureEvent {
                stage: "test",
                message_prefix: "Test failed",
            },
            |_| {
                on_ok_called = true;
                Vec::new()
            },
            |_| Some("unused without a task context"),
        )
        .await
        .expect("success result should map to Json");
        assert!(!on_ok_called);
        let response = serde_json::to_value(response).expect("serialize response");
        assert_eq!(response["success"], json!(true));
        assert!(response["error"].is_null());
        assert_eq!(response["data"]["ok"], json!(true));
        assert!(response.get("ok").is_none());
    }

    #[tokio::test]
    async fn finish_reported_task_preserves_failed_business_data() {
        let state = unmanaged_state();
        let summary = build_result_summary(
            TaskOperation::Exec,
            TaskResultOutcome::Failed,
            "Command failed",
        );
        let response = finish_reported_task(
            state,
            None,
            None,
            Ok::<_, ApiError>(json!({
                "output": "partial output",
                "result_summary": summary
            })),
            TaskFailureEvent {
                stage: "test",
                message_prefix: "Test failed",
            },
            |_| Vec::new(),
            |_| Some("Command failed"),
        )
        .await
        .expect("business failure should remain an HTTP response");
        let response = serde_json::to_value(response).expect("serialize response");
        assert_eq!(response["success"], json!(false));
        assert_eq!(response["error"]["code"], json!("execution_failed"));
        assert_eq!(response["data"]["output"], json!("partial output"));
    }

    #[tokio::test]
    async fn finish_reported_task_passes_through_errors_without_on_ok() {
        let state = unmanaged_state();
        let mut on_ok_called = false;
        let err = finish_reported_task::<Value>(
            state,
            None,
            None,
            Err(ApiError::bad_request("boom")),
            TaskFailureEvent {
                stage: "test",
                message_prefix: "Test failed",
            },
            |_| {
                on_ok_called = true;
                Vec::new()
            },
            |_| None,
        )
        .await
        .expect_err("error result should pass through");
        assert!(!on_ok_called);
        assert_eq!(err.message, "boom");
    }
}
