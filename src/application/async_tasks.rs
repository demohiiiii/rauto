use crate::application::execution::*;
#[cfg(feature = "agent")]
mod managed;
#[cfg(feature = "agent")]
pub(crate) use managed::*;

fn build_task_callback<T: Serialize>(
    state: &Arc<AppState>,
    task_ctx: &TaskReportContext,
    result: &Result<T, ApiError>,
) -> TaskCallback {
    match result {
        Ok(value) => {
            let result_json = serde_json::to_value(value).ok();
            let result_summary = extract_result_summary(value).unwrap_or_else(|| {
                build_error_result_summary(
                    task_ctx.operation,
                    "missing result_summary in successful task response",
                )
            });
            let succeeded = result_summary.success;
            let error = (!succeeded).then(|| result_summary.summary.clone());
            callback_from_result_envelope(
                state,
                TaskResultEnvelope {
                    task_id: task_ctx.task_id.clone(),
                    operation: task_ctx.operation,
                    status: if succeeded {
                        TaskStatus::Success
                    } else {
                        TaskStatus::Failed
                    },
                    started_at: task_ctx.started_at.to_rfc3339(),
                    completed_at: Utc::now().to_rfc3339(),
                    execution_time_ms: task_ctx.started_instant.elapsed().as_millis() as u64,
                    result_summary,
                    result: result_json,
                    error,
                },
            )
        }
        Err(err) => callback_from_result_envelope(
            state,
            TaskResultEnvelope {
                task_id: task_ctx.task_id.clone(),
                operation: task_ctx.operation,
                status: TaskStatus::Failed,
                started_at: task_ctx.started_at.to_rfc3339(),
                completed_at: Utc::now().to_rfc3339(),
                execution_time_ms: task_ctx.started_instant.elapsed().as_millis() as u64,
                result_summary: build_error_result_summary(task_ctx.operation, err.message.clone()),
                result: None,
                error: Some(err.message.clone()),
            },
        ),
    }
}

fn callback_from_result_envelope(
    state: &Arc<AppState>,
    envelope: TaskResultEnvelope,
) -> TaskCallback {
    TaskCallback {
        task_id: envelope.task_id,
        agent_name: current_agent_name(state),
        status: envelope.status,
        started_at: envelope.started_at,
        completed_at: envelope.completed_at,
        execution_time_ms: envelope.execution_time_ms,
        result_summary: Some(envelope.result_summary),
        result: envelope.result,
        error: envelope.error,
    }
}

pub(crate) fn build_failed_task_callback<T: Serialize>(
    state: &Arc<AppState>,
    task_ctx: &TaskReportContext,
    message: impl Into<String>,
    result: Option<&T>,
) -> TaskCallback {
    let error_message = message.into();
    callback_from_result_envelope(
        state,
        TaskResultEnvelope {
            task_id: task_ctx.task_id.clone(),
            operation: task_ctx.operation,
            status: TaskStatus::Failed,
            started_at: task_ctx.started_at.to_rfc3339(),
            completed_at: Utc::now().to_rfc3339(),
            execution_time_ms: task_ctx.started_instant.elapsed().as_millis() as u64,
            result_summary: result.and_then(extract_result_summary).unwrap_or_else(|| {
                build_error_result_summary(task_ctx.operation, error_message.clone())
            }),
            result: result.and_then(|value| serde_json::to_value(value).ok()),
            error: Some(error_message),
        },
    )
}

pub(crate) fn spawn_prepared_task_callback(
    _state: Arc<AppState>,
    task_ctx: Option<TaskReportContext>,
    callback: TaskCallback,
) {
    let Some(task_ctx) = task_ctx else {
        return;
    };

    let persist = move |callback: &TaskCallback| {
        if let Err(err) = task_store::save_task_callback(callback, task_ctx.operation) {
            warn!(
                "failed to persist task callback {}: {}",
                callback.task_id, err
            );
        }
    };
    #[cfg(feature = "agent")]
    if let Some(registrar) = _state.registrar() {
        tokio::spawn(async move {
            persist(&callback);
            if let Err(err) = registrar.send_task_callback(&callback).await {
                warn!("task callback failed: {}", err);
                let target_url = registrar.task_callback_report_target();
                let transport_method = registrar.report_transport_method_name().to_string();
                registrar
                    .report_async_error_best_effort(
                        AsyncErrorReportInput::new("task_callback_failed", err.to_string())
                            .with_task_id(Some(task_ctx.task_id.clone()))
                            .with_operation(Some(task_ctx.operation.to_string()))
                            .with_target_url(Some(target_url))
                            .with_http_method(Some(transport_method))
                            .with_details(Some(json!({
                                "task_status": callback.status,
                                "started_at": callback.started_at,
                                "completed_at": callback.completed_at,
                                "execution_time_ms": callback.execution_time_ms
                            }))),
                    )
                    .await;
            }
        });
        return;
    }
    persist(&callback);
}

pub(crate) fn spawn_task_callback<T: Serialize>(
    state: Arc<AppState>,
    task_ctx: Option<TaskReportContext>,
    result: &Result<T, ApiError>,
) {
    let Some(task_ctx_ref) = task_ctx.as_ref() else {
        return;
    };
    let callback = build_task_callback(&state, task_ctx_ref, result);
    spawn_prepared_task_callback(state, task_ctx, callback);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::options::ConnectionDefaults;

    fn test_state() -> Arc<AppState> {
        AppState::new(ConnectionDefaults::default())
    }

    #[test]
    fn task_callback_persists_failed_business_envelope_as_failed() {
        let state = test_state();
        let task_ctx = TaskReportContext::from_request(
            TaskOperation::Exec,
            Some("task-failed".to_string()),
            true,
        )
        .expect("managed task context");
        let summary = build_result_summary(
            TaskOperation::Exec,
            TaskResultOutcome::Failed,
            "Device command failed",
        );
        let response = ApiResponse::completed(json!({ "output": "partial" }), summary);

        let callback = build_task_callback(&state, &task_ctx, &Ok::<_, ApiError>(response));

        assert_eq!(callback.status, TaskStatus::Failed);
        assert_eq!(callback.error.as_deref(), Some("Device command failed"));
        assert_eq!(
            callback.result_summary.as_ref().map(|value| value.success),
            Some(false)
        );
        let result = callback.result.expect("stored response envelope");
        assert_eq!(result["success"], json!(false));
        assert_eq!(result["data"]["output"], json!("partial"));
        assert!(result["data"].get("result_summary").is_none());
    }
}
