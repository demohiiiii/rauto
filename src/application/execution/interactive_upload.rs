use super::*;

use super::standard::{batch_show_concurrency, resolve_batch_target_names};
use std::collections::VecDeque;
use tokio::task::JoinSet;

pub async fn execute_interactive(
    state: Arc<AppState>,
    req: ExecuteInteractiveRequest,
) -> Result<ApiResponse<ExecuteInteractiveResponse>, ApiError> {
    let record_level = req.target.record_level;
    let conn = resolve_autodetect_connection(apply_session_retry_options(
        state.resolve_connection(req.target.connection).await?,
        req.retry.as_ref(),
    )?)
    .await?;
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let profile_default_mode =
        template_loader::default_profile_mode_for_connection(&conn.device_profile, &conn.username)?;

    let template = load_interactive_template_from_input(
        req.template_name.as_deref(),
        req.builtin_template_name.as_deref(),
        req.content.as_deref(),
        "inline_interactive",
    )
    .await?;
    let ResolvedRuntimeVars {
        values: runtime_vars,
        mut redactor,
    } = resolve_interactive_connection_vars(&template, req.vars, &conn).await?;
    redactor.include(&runtime_vars);

    let runtime_default_mode = resolve_interactive_runtime_default_mode(
        None,
        template.operation.mode.as_deref(),
        &profile_default_mode,
    );
    let effective_interactive_mode = runtime_default_mode
        .clone()
        .or_else(|| {
            template
                .operation
                .mode
                .as_deref()
                .map(str::trim)
                .filter(|mode| !mode.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| profile_default_mode.clone());

    let interactive = template
        .to_execution_sequence(&build_interactive_runtime(
            runtime_default_mode,
            runtime_vars,
        ))
        .map_err(ApiError::from)?;

    let interactive = checked_interactive_flow(interactive, "interactive command").await?;

    let interactive_commands = interactive
        .steps
        .iter()
        .map(|step| step.command.clone())
        .collect::<Vec<_>>();

    let client = DeviceClient::connect(
        &conn,
        handler,
        profile_default_mode,
        to_record_level(record_level),
    )
    .await?
    .with_redactor(&redactor);

    remember_connection(&state, &conn).await?;
    let result = client.execute_sequence(interactive).await?;
    persist_history_if_recorded(
        &conn,
        &client,
        "interactive",
        &format!("template: {}", template.name),
        Some(effective_interactive_mode.as_str()),
        record_level,
    )
    .await;

    let mut outputs: Vec<CommandResult> = result
        .outputs
        .into_iter()
        .enumerate()
        .map(|(index, output)| {
            let command = interactive_commands
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("step {}", index + 1));
            let (parsed_output, parse_error) = parse_textfsm_output_optional(
                &output.content,
                &command,
                WebTextfsmParseOptions {
                    template_file: req.textfsm_template.as_deref(),
                    enabled: req.parse_textfsm,
                    device_profile: Some(conn.device_profile.as_str()),
                    vendor: req.textfsm_vendor.as_deref(),
                    filter_error_rules: !req.textfsm_strict_errors,
                    ..Default::default()
                },
            );
            CommandResult {
                command,
                success: output.success && output.exit_code.unwrap_or(0) == 0,
                exit_code: output.exit_code,
                output: Some(output.content),
                all: Some(output.all),
                error: None,
                parsed_output,
                parse_error,
            }
        })
        .collect();

    for output in &mut outputs {
        redact_command_result(output, &redactor);
    }
    let succeeded = outputs.iter().filter(|item| item.success).count() as u64;
    let failed = outputs.len() as u64 - succeeded;
    let recording_jsonl = client.recording_jsonl()?;

    let response = ExecuteInteractiveResponse {
        success: result.success,
        template_name: template.name.clone(),
        result_summary: task_result_with_details(
            task_result_with_recording(
                task_result_with_counts(
                    build_result_summary(
                        TaskOperation::Interactive,
                        if result.success {
                            TaskResultOutcome::Success
                        } else if succeeded > 0 {
                            TaskResultOutcome::PartialSuccess
                        } else {
                            TaskResultOutcome::Failed
                        },
                        if result.success {
                            "Interactive command completed successfully"
                        } else if succeeded > 0 {
                            "Interactive command finished with failed steps"
                        } else {
                            "Interactive command failed"
                        },
                    ),
                    result_counts(outputs.len() as u64, succeeded, failed),
                ),
                &recording_jsonl,
            ),
            json!({
                "template_name": template.name,
                "mode": effective_interactive_mode
            }),
        ),
        outputs,
        recording_jsonl,
    };
    let summary = response.result_summary.clone();
    Ok(ApiResponse::completed(response, summary))
}

struct ResolvedBatchInteractiveTarget {
    #[cfg(feature = "server")]
    shared: Option<SharedRun>,
    name: String,
    redactor: Redactor,
    conn: ResolvedConnection,
    interactive: rneter::session::CommandFlow,
    interactive_commands: Vec<String>,
    profile_default_mode: String,
    effective_interactive_mode: String,
}

/// Cloneable subset of [`InteractiveBatchExecuteRequest`] needed by each
/// concurrently executing interactive target.
#[derive(Clone)]
struct BatchInteractiveOptions {
    template_name: String,
    textfsm_template: Option<String>,
    parse_textfsm: bool,
    textfsm_vendor: Option<String>,
    textfsm_strict_errors: bool,
    record_level: Option<RecordLevel>,
}

pub async fn execute_interactive_batch(
    state: Arc<AppState>,
    req: InteractiveBatchExecuteRequest,
) -> Result<ApiResponse<InteractiveBatchExecuteResponse>, ApiError> {
    execute_interactive_batch_bound(
        state,
        req,
        #[cfg(feature = "server")]
        SharedBatch::new(),
    )
    .await
}

pub(crate) async fn execute_interactive_batch_bound(
    state: Arc<AppState>,
    req: InteractiveBatchExecuteRequest,
    #[cfg(feature = "server")] mut shared: SharedBatch,
) -> Result<ApiResponse<InteractiveBatchExecuteResponse>, ApiError> {
    let (task_ctx, task_guard) = begin_reported_task(
        &state,
        TaskOperation::Interactive,
        req.task.task_id.clone(),
        TaskEventInput::new("started", "Starting batch interactive command execution")
            .with_stage("precheck")
            .with_progress(Some(0))
            .with_details(Some(json!({
                "template_name": &req.template_name,
                "builtin_template_name": &req.builtin_template_name,
                "targets": &req.targets,
                "groups": &req.groups,
                "labels": &req.labels
            }))),
    )
    .await?;

    let result: Result<InteractiveBatchExecuteResponse, ApiError> = state
        .run_until_shutdown(async {
            let template = load_interactive_template_from_input(
                req.template_name.as_deref(),
                req.builtin_template_name.as_deref(),
                req.content.as_deref(),
                "inline_interactive",
            )
            .await?;
            let target_names =
                resolve_batch_target_names(&req.targets, &req.groups, &req.labels).await?;
            if target_names.is_empty() {
                return Err(ApiError::bad_request(
                    "batch interactive resolved no saved connections",
                ));
            }

            let mut resolved_targets = Vec::with_capacity(target_names.len());
            let mut precheck_errors = Vec::new();
            for name in &target_names {
                match resolve_batch_interactive_target(
                    &state,
                    name,
                    &template,
                    &req.vars,
                    req.retry.as_ref(),
                    #[cfg(feature = "server")]
                    shared.remove(name),
                )
                .await
                {
                    Ok(target) => resolved_targets.push(target),
                    Err(err) => precheck_errors.push(format!("{name}: {}", err.message)),
                }
            }
            if !precheck_errors.is_empty() {
                return Err(ApiError::bad_request(format!(
                    "interactive precheck failed for {} target(s):\n{}",
                    precheck_errors.len(),
                    precheck_errors.join("\n")
                )));
            }

            emit_task_event(
                &state,
                &task_ctx,
                TaskEventInput::new("progress", "Executing batch interactive command")
                    .with_stage("command")
                    .with_progress(Some(40))
                    .with_details(Some(json!({
                        "template_name": template.name,
                        "target_count": resolved_targets.len()
                    }))),
            )
            .await;

            let options = BatchInteractiveOptions {
                template_name: template.name.clone(),
                textfsm_template: req.textfsm_template.clone(),
                parse_textfsm: req.parse_textfsm,
                textfsm_vendor: req.textfsm_vendor.clone(),
                textfsm_strict_errors: req.textfsm_strict_errors,
                record_level: req.record_level,
            };
            let total_targets = resolved_targets.len();
            let concurrency = batch_show_concurrency(req.max_parallel, total_targets);
            let mut pending: VecDeque<(usize, ResolvedBatchInteractiveTarget)> =
                resolved_targets.into_iter().enumerate().collect();
            let mut join_set = JoinSet::new();
            let mut slots: Vec<Option<InteractiveBatchTargetResponse>> =
                std::iter::repeat_with(|| None)
                    .take(total_targets)
                    .collect();
            while !pending.is_empty() || !join_set.is_empty() {
                while join_set.len() < concurrency && !pending.is_empty() {
                    let (idx, mut target) = pending
                        .pop_front()
                        .expect("pending batch interactive target");
                    let options = options.clone();
                    join_set.spawn(async move {
                        let response =
                            execute_batch_interactive_target(&mut target, &options).await;
                        (idx, response)
                    });
                }
                let Some(joined) = join_set.join_next().await else {
                    break;
                };
                let (idx, response) = joined.map_err(|e| {
                    ApiError::internal(format!("batch interactive task failed: {}", e))
                })?;
                slots[idx] = Some(response);
            }
            let results: Vec<InteractiveBatchTargetResponse> =
                slots.into_iter().flatten().collect();

            let total = results.len() as u64;
            let failed = results
                .iter()
                .filter(|item| item.error.is_some() || item.success == Some(false))
                .count() as u64;
            let succeeded = total.saturating_sub(failed);
            let outcome = if failed == 0 {
                TaskResultOutcome::Success
            } else if succeeded > 0 {
                TaskResultOutcome::PartialSuccess
            } else {
                TaskResultOutcome::Failed
            };

            Ok(InteractiveBatchExecuteResponse {
                template_name: template.name.clone(),
                targets: target_names,
                result_summary: task_result_with_details(
                    task_result_with_counts(
                        build_result_summary(
                            TaskOperation::Interactive,
                            outcome,
                            format!(
                                "Batch interactive command completed: {} succeeded, {} failed",
                                succeeded, failed
                            ),
                        ),
                        result_counts(total, succeeded, failed),
                    ),
                    json!({
                        "template_name": template.name,
                        "total": total,
                        "succeeded": succeeded,
                        "failed": failed
                    }),
                ),
                results,
            })
        })
        .await;

    finish_reported_task(
        state,
        task_ctx,
        task_guard,
        result,
        TaskFailureEvent {
            stage: "precheck",
            message_prefix: "Batch interactive command failed",
        },
        |response| {
            vec![
                TaskEventInput::new("completed", "Batch interactive command completed")
                    .with_stage("command")
                    .with_level(if response.result_summary.success {
                        "success"
                    } else {
                        "warning"
                    })
                    .with_progress(Some(100))
                    .with_details(Some(json!({
                        "template_name": response.template_name,
                        "target_count": response.targets.len(),
                        "counts": response.result_summary.counts.as_ref()
                    }))),
            ]
        },
        |_| None,
    )
    .await
}

async fn resolve_batch_interactive_target(
    state: &Arc<AppState>,
    name: &str,
    template: &InteractiveTemplate,
    vars: &Value,
    retry: Option<&SessionRetryOptions>,
    #[cfg(feature = "server")] shared: Option<SharedRun>,
) -> Result<ResolvedBatchInteractiveTarget, ApiError> {
    let connection = ConnectionRequest {
        connection_name: Some(name.to_string()),
        ..Default::default()
    };
    let conn =
        apply_session_retry_options(state.resolve_connection(Some(connection)).await?, retry)?;
    #[cfg(feature = "server")]
    if shared.is_some() && template_loader::is_autodetect_profile_name(&conn.device_profile) {
        return Err(ApiError::conflict("Shared connection profile changed"));
    }
    let conn = resolve_autodetect_connection(conn).await?;
    let profile_default_mode =
        template_loader::default_profile_mode_for_connection(&conn.device_profile, &conn.username)?;
    let ResolvedRuntimeVars {
        values: runtime_vars,
        mut redactor,
    } = resolve_interactive_connection_vars(template, vars.clone(), &conn).await?;
    redactor.include(&runtime_vars);
    let runtime_default_mode = resolve_interactive_runtime_default_mode(
        None,
        template.operation.mode.as_deref(),
        &profile_default_mode,
    );
    let effective_interactive_mode = runtime_default_mode
        .clone()
        .or_else(|| {
            template
                .operation
                .mode
                .as_deref()
                .map(str::trim)
                .filter(|mode| !mode.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| profile_default_mode.clone());
    let interactive = template
        .to_execution_sequence(&build_interactive_runtime(
            runtime_default_mode,
            runtime_vars,
        ))
        .map_err(ApiError::from)?;
    let interactive = checked_interactive_flow(interactive, "batch interactive command").await?;
    let interactive_commands = interactive
        .steps
        .iter()
        .map(|step| step.command.clone())
        .collect::<Vec<_>>();
    Ok(ResolvedBatchInteractiveTarget {
        #[cfg(feature = "server")]
        shared,
        name: name.to_string(),
        redactor,
        conn,
        interactive,
        interactive_commands,
        profile_default_mode,
        effective_interactive_mode,
    })
}

async fn execute_batch_interactive_target(
    target: &mut ResolvedBatchInteractiveTarget,
    options: &BatchInteractiveOptions,
) -> InteractiveBatchTargetResponse {
    match execute_batch_interactive_target_inner(target, options).await {
        Ok(response) => response,
        Err(err) => InteractiveBatchTargetResponse {
            target: target.name.clone(),
            host: target.conn.host.clone(),
            profile: target.conn.device_profile.clone(),
            success: None,
            outputs: Vec::new(),
            error: Some(err.message),
        },
    }
}

async fn execute_batch_interactive_target_inner(
    target: &mut ResolvedBatchInteractiveTarget,
    options: &BatchInteractiveOptions,
) -> Result<InteractiveBatchTargetResponse, ApiError> {
    let handler = template_loader::load_device_profile_for_connection(
        &target.conn.device_profile,
        target.conn.linux_shell_flavor,
    )?;
    let pooled = async {
        let client = DeviceClient::connect(
            &target.conn,
            handler,
            target.profile_default_mode.clone(),
            to_record_level(options.record_level),
        )
        .await?
        .with_redactor(&target.redactor);

        let result = client.execute_sequence(target.interactive.clone()).await?;
        persist_history_if_recorded(
            &target.conn,
            &client,
            "interactive",
            &format!("template: {}", options.template_name),
            Some(target.effective_interactive_mode.as_str()),
            options.record_level,
        )
        .await;
        Ok::<_, ApiError>(result)
    };
    #[cfg(feature = "server")]
    let result = match target.shared.take() {
        Some(run) => {
            execute_shared_flow(
                run,
                &target.conn,
                target.interactive.clone(),
                options.record_level,
                RecordedHistory {
                    kind: "interactive",
                    name: &format!("template: {}", options.template_name),
                    mode: Some(&target.effective_interactive_mode),
                    redactor: &target.redactor,
                },
            )
            .await?
        }
        None => pooled.await?,
    };
    #[cfg(not(feature = "server"))]
    let result = pooled.await?;

    let mut outputs: Vec<CommandResult> = result
        .outputs
        .into_iter()
        .enumerate()
        .map(|(index, output)| {
            let command = target
                .interactive_commands
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("step {}", index + 1));
            let (parsed_output, parse_error) = parse_textfsm_output_optional(
                &output.content,
                &command,
                WebTextfsmParseOptions {
                    template_file: options.textfsm_template.as_deref(),
                    enabled: options.parse_textfsm,
                    device_profile: Some(target.conn.device_profile.as_str()),
                    vendor: options.textfsm_vendor.as_deref(),
                    filter_error_rules: !options.textfsm_strict_errors,
                    ..Default::default()
                },
            );
            CommandResult {
                command,
                success: output.success && output.exit_code.unwrap_or(0) == 0,
                exit_code: output.exit_code,
                output: Some(output.content),
                all: Some(output.all),
                error: None,
                parsed_output,
                parse_error,
            }
        })
        .collect();

    for output in &mut outputs {
        redact_command_result(output, &target.redactor);
    }
    Ok(InteractiveBatchTargetResponse {
        target: target.name.clone(),
        host: target.conn.host.clone(),
        profile: target.conn.device_profile.clone(),
        success: Some(result.success),
        outputs,
        error: None,
    })
}

pub async fn execute_upload(
    state: Arc<AppState>,
    req: ExecuteUploadRequest,
) -> Result<ApiResponse<ExecuteUploadResponse>, ApiError> {
    let record_level = req.target.record_level;
    let local_path = crate::infrastructure::path_policy::resolve_upload_file(&req.local_path)?;
    let local_path_display = crate::infrastructure::path_policy::upload_file_label(&local_path);
    let conn =
        resolve_autodetect_connection(state.resolve_connection(req.target.connection).await?)
            .await?;
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let mut upload = rneter::session::FileUploadRequest::new(
        local_path.to_string_lossy().to_string(),
        req.remote_path.trim().to_string(),
    )
    .with_timeout_secs(req.timeout_secs.unwrap_or(300))
    .with_progress_reporting(req.show_progress);
    if let Some(buffer_size) = req.buffer_size {
        if buffer_size == 0 {
            return Err(ApiError::bad_request(
                "buffer_size must be greater than 0 when provided",
            ));
        }
        upload = upload.with_buffer_size(buffer_size);
    }

    let request = manager_connection_request(
        conn.username.clone(),
        conn.host.clone(),
        conn.port,
        conn.auth.clone(),
        conn.enable_password.clone(),
        handler,
        conn.output_encoding,
    );
    let _lease = conn.engine.acquire(&conn.host, conn.port).await;
    let context = conn.execution_context();

    let recording_jsonl = if let Some(level) = to_record_level(record_level) {
        let recorder = crate::config::session_recording::redacting_recorder(
            level,
            &conn.auth,
            conn.enable_password.as_deref(),
        );
        conn.engine
            .manager
            .upload_file_with_recorder_and_context(
                request,
                upload,
                context.with_keep_alive(false),
                recorder.clone(),
            )
            .await?;
        let jsonl_raw = recorder.to_jsonl().map_err(ApiError::from)?;
        let jsonl = normalize_recording_jsonl_for_web_level(record_level, &jsonl_raw);
        persist_history_jsonl(
            &conn,
            "sftp_upload",
            &format!("{} -> {}", local_path_display, req.remote_path.trim()),
            None,
            record_level,
            &jsonl,
        )
        .await;
        Some(jsonl)
    } else {
        conn.engine
            .manager
            .upload_file_with_context(request, upload, context)
            .await?;
        None
    };
    remember_connection(&state, &conn).await?;

    let local_path_str = local_path_display;
    let remote_path = req.remote_path.trim().to_string();
    let response = ExecuteUploadResponse {
        ok: true,
        local_path: local_path_str.clone(),
        remote_path: remote_path.clone(),
        result_summary: task_result_with_details(
            task_result_with_recording(
                build_result_summary(
                    TaskOperation::Upload,
                    TaskResultOutcome::Success,
                    "File uploaded successfully",
                ),
                &recording_jsonl,
            ),
            json!({
                "local_path": local_path_str,
                "remote_path": remote_path
            }),
        ),
        recording_jsonl,
    };
    let summary = response.result_summary.clone();
    Ok(ApiResponse::completed(response, summary))
}
