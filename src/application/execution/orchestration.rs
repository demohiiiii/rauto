use super::*;

#[cfg(feature = "agent")]
pub async fn execute_orchestration(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
) -> Result<ApiResponse<ExecuteOrchestrationResponse>, ApiError> {
    execute_orchestration_with_input_mode(state, req, JsonInputMode::Template).await
}

#[cfg(feature = "server")]
pub(crate) async fn execute_orchestration_bound(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
    selection: Option<Selection>,
) -> Result<ApiResponse<ExecuteOrchestrationResponse>, ApiError> {
    Box::pin(execute_orchestration_request(
        state,
        req,
        false,
        JsonInputMode::Template,
        selection,
    ))
    .await
}

pub(crate) async fn execute_orchestration_with_input_mode(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
    input_mode: JsonInputMode,
) -> Result<ApiResponse<ExecuteOrchestrationResponse>, ApiError> {
    Box::pin(execute_orchestration_request(
        state,
        req,
        false,
        input_mode,
        #[cfg(feature = "server")]
        None,
    ))
    .await
}

#[cfg(feature = "server")]
pub(crate) async fn execute_scheduled_orchestration(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
) -> Result<ApiResponse<ExecuteOrchestrationResponse>, ApiError> {
    Box::pin(execute_orchestration_request(
        state,
        req,
        true,
        JsonInputMode::Template,
        None,
    ))
    .await
}

async fn execute_orchestration_request(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
    force_tracking: bool,
    input_mode: JsonInputMode,
    #[cfg(feature = "server")] selection: Option<Selection>,
) -> Result<ApiResponse<ExecuteOrchestrationResponse>, ApiError> {
    let (task_ctx, task_guard) = begin_reported_task_with_tracking(
        &state,
        TaskOperation::Orchestrate,
        req.task.task_id.clone(),
        TaskEventInput::new("started", "Starting orchestration execution")
            .with_stage("orchestrate")
            .with_progress(Some(0)),
        force_tracking,
    )
    .await?;
    let result: Result<ExecuteOrchestrationResponse, ApiError> = state
        .run_until_shutdown(async {
            if req.preview_commands && !req.run.dry_run.unwrap_or(false) {
                return Err(ApiError::bad_request("preview_commands requires dry_run"));
            }
            let connection_for_context = state
                .resolve_connection(req.target.connection.clone())
                .await
                .ok();
            let plan_source = load_json_template_from_input(
                req.plan_template_name.as_deref(),
                req.plan_template_content.as_deref(),
                &req.plan,
                content_store::Content::Orchestration,
                "orchestration template not found",
            )
            .await?;
            let renderer = Renderer::new();
            let ResolvedRuntimeVars {
                values,
                mut redactor,
            } = resolve_runtime_vars_with_connection(
                req.plan_vars.clone(),
                connection_for_context.as_ref(),
            )
            .await?;
            let mut plan_context =
                build_json_template_context(values, connection_for_context.as_ref());
            if let Value::Object(map) = &mut plan_context {
                map.insert(
                    "defaults".to_string(),
                    json!({
                        "host": state.defaults.host.clone(),
                        "credential": state.defaults.credential.clone(),
                        "port": state.defaults.port,
                        "ssh_security": state.defaults.ssh_security,
                        "linux_shell_flavor": state.defaults.linux_shell_flavor,
                        "device_profile": state.defaults.device_profile.clone(),
                        "connection": state.defaults.connection.clone()
                    }),
                );
            }
            let plan = match input_mode {
                JsonInputMode::Template => {
                    enrich_context_with_connection_refs_from_value(
                        &mut plan_context,
                        &plan_source,
                        &mut redactor,
                    )
                    .await
                    .map_err(ApiError::from)?;
                    renderer
                        .render_orchestration_plan(&plan_source, &plan_context)
                        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?
                }
                JsonInputMode::Literal => {
                    serde_json::from_value(plan_source).map_err(ApiError::from)?
                }
            };
            let plan_root = req
                .base_dir
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let mut plan_value = serde_json::to_value(&plan).map_err(ApiError::from)?;
            if !req.run.dry_run.unwrap_or(false) {
                redactor.include(&plan_context["vars"]);
                redactor.include(&plan_value);
            }
            redactor.redact_json(&mut plan_value);
            let mut plan_name = plan.name.clone();
            redactor.redact(&mut plan_name);
            let stage_count = plan.stages.len();
            let plan = orchestrator::resolve_plan(plan)
                .await
                .map_err(ApiError::from)?;
            emit_task_event(
                &state,
                &task_ctx,
                TaskEventInput::new("progress", "Orchestration plan loaded")
                    .with_stage("orchestrate")
                    .with_progress(Some(15))
                    .with_details(Some(json!({
                        "plan_name": plan_name,
                        "stages": stage_count
                    }))),
            )
            .await;

            if req.run.dry_run.unwrap_or(false) {
                let rendered_workflows = if req.preview_commands {
                    crate::domain::template::redaction::redact_preview_json(
                        &mut plan_value,
                        &plan_context,
                    );
                    let mut workflows = orchestrator::preview_plan_commands(&plan, &state.defaults)
                        .await
                        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
                    for entry in &mut workflows {
                        let mut value =
                            serde_json::to_value(&entry.workflow).map_err(ApiError::from)?;
                        redactor.redact_json(&mut value);
                        crate::domain::template::redaction::redact_preview_json(
                            &mut value,
                            &plan_context,
                        );
                        entry.workflow = serde_json::from_value(value).map_err(ApiError::from)?;
                    }
                    Some(workflows)
                } else {
                    None
                };
                return Ok(ExecuteOrchestrationResponse {
                    plan: plan_value,
                    rendered_workflows,
                    orchestration_result: None,
                    result_summary: task_result_with_details(
                        task_result_with_counts(
                            build_result_summary(
                                TaskOperation::Orchestrate,
                                TaskResultOutcome::DryRun,
                                "Orchestration plan loaded successfully (dry run)",
                            ),
                            result_counts(stage_count as u64, 0, 0),
                        ),
                        json!({
                            "plan_name": plan_name,
                            "base_dir": plan_root
                        }),
                    ),
                });
            }

            let event_state = state.clone();
            let event_ctx = task_ctx.clone();
            let event_redactor = redactor.clone();
            let event_hook: orchestrator::OrchestrationEventHook = Arc::new(move |mut event| {
                event_redactor.redact(&mut event.message);
                if let Some(details) = &mut event.details {
                    event_redactor.redact_json(details);
                }
                let event_state = event_state.clone();
                let event_ctx = event_ctx.clone();
                Box::pin(async move {
                    emit_task_event(
                        &event_state,
                        &event_ctx,
                        TaskEventInput {
                            event_type: event.event_type,
                            message: event.message,
                            level: event.level,
                            stage: event.stage,
                            progress: event.progress,
                            details: event.details,
                        },
                    )
                    .await;
                })
            });

            let context = orchestrator::PlanContext::new(&state.defaults);
            #[cfg(feature = "server")]
            let context = if let Some(selection) = selection {
                let names = plan.target_names();
                context.bind(
                    selection
                        .acquire(&state.bastion.sessions, &names, "orchestrate")
                        .await?,
                )
            } else {
                context
            };
            let orchestration_result = orchestrator::execute_loaded_plan_with_events(
                &plan,
                &redactor,
                &context,
                req.target
                    .record_level
                    .unwrap_or(RecordLevel::KeyEventsOnly),
                Some(event_hook),
            )
            .await
            .map_err(ApiError::from)?;

            let mut result_value =
                serde_json::to_value(&orchestration_result).map_err(ApiError::from)?;
            redactor.redact_result(&mut result_value);
            Ok(ExecuteOrchestrationResponse {
                plan: plan_value,
                rendered_workflows: None,
                orchestration_result: Some(result_value),
                result_summary: task_result_with_details(
                    task_result_with_counts(
                        build_result_summary(
                            TaskOperation::Orchestrate,
                            if orchestration_result.success {
                                TaskResultOutcome::Success
                            } else {
                                TaskResultOutcome::Failed
                            },
                            if orchestration_result.success {
                                "Orchestration completed successfully"
                            } else {
                                "Orchestration finished with failure"
                            },
                        ),
                        result_counts_with_skipped(
                            orchestration_result.total_stages as u64,
                            orchestration_result
                                .stages
                                .iter()
                                .filter(|stage| {
                                    matches!(stage.status, orchestrator::StageStatus::Success)
                                })
                                .count() as u64,
                            orchestration_result
                                .stages
                                .iter()
                                .filter(|stage| {
                                    matches!(stage.status, orchestrator::StageStatus::Failed)
                                })
                                .count() as u64,
                            orchestration_result
                                .stages
                                .iter()
                                .filter(|stage| {
                                    matches!(stage.status, orchestrator::StageStatus::Skipped)
                                })
                                .count() as u64,
                        ),
                    ),
                    json!({
                        "plan_name": plan_name,
                        "fail_fast": orchestration_result.fail_fast,
                        "executed_stages": orchestration_result.executed_stages
                    }),
                ),
            })
        })
        .await;
    finish_reported_task(
        state,
        task_ctx,
        task_guard,
        result,
        TaskFailureEvent {
            stage: "orchestrate",
            message_prefix: "Orchestration failed",
        },
        |response| {
            let succeeded = response
                .orchestration_result
                .as_ref()
                .and_then(|value| value.get("success"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let event = if succeeded {
                TaskEventInput::new("completed", "Orchestration completed")
                    .with_stage("orchestrate")
                    .with_level("success")
                    .with_progress(Some(100))
                    .with_details(serde_json::to_value(response).ok())
            } else {
                TaskEventInput::new("failed", "Orchestration finished with failure")
                    .with_stage("orchestrate")
                    .with_level("error")
                    .with_progress(Some(100))
                    .with_details(serde_json::to_value(response).ok())
            };
            vec![event]
        },
        |response| {
            let succeeded = response
                .orchestration_result
                .as_ref()
                .and_then(|value| value.get("success"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            (!succeeded).then_some("Orchestration finished with failure")
        },
    )
    .await
}
