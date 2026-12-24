use crate::application::execution::*;
#[cfg(feature = "agent")]
mod managed;
#[cfg(feature = "agent")]
pub(crate) use managed::*;

pub(crate) fn build_task_callback<T: Serialize>(
    state: &Arc<AppState>,
    task_ctx: &TaskReportContext,
    result: &Result<ApiResponse<T>, ApiError>,
    failure: Option<&str>,
) -> TaskCallback {
    let summary = match result {
        Ok(response) => response.result_summary.clone().unwrap_or_else(|| {
            build_error_result_summary(
                task_ctx.operation,
                "missing result_summary in task response",
            )
        }),
        Err(error) => build_error_result_summary(task_ctx.operation, &error.message),
    };
    let error = failure
        .map(str::to_owned)
        .or_else(|| (!summary.success).then(|| summary.summary.clone()));
    TaskCallback {
        task_id: task_ctx.task_id.clone(),
        agent_name: current_agent_name(state),
        status: if error.is_some() {
            TaskStatus::Failed
        } else {
            TaskStatus::Success
        },
        started_at: task_ctx.started_at.to_rfc3339(),
        completed_at: Utc::now().to_rfc3339(),
        execution_time_ms: task_ctx.started_instant.elapsed().as_millis() as u64,
        result_summary: Some(summary),
        result: result
            .as_ref()
            .ok()
            .and_then(|response| serde_json::to_value(response).ok()),
        error,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersistenceOutcome {
    Complete,
    SummaryOnly,
    Unavailable,
}

async fn persist_task_result(
    callback: &mut TaskCallback,
    operation: TaskOperation,
) -> PersistenceOutcome {
    if task_store::save_task_callback(callback, operation)
        .await
        .is_ok()
    {
        return PersistenceOutcome::Complete;
    }
    let result = callback.result.take();
    let recording = callback
        .result_summary
        .as_mut()
        .and_then(|summary| summary.recording_available.replace(false));
    let mut saved = task_store::save_task_callback(callback, operation)
        .await
        .is_ok();
    if !saved {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        saved = task_store::save_task_callback(callback, operation)
            .await
            .is_ok();
    }
    if let Some(summary) = &mut callback.result_summary {
        summary.recording_available = recording;
    }
    callback.result = result;
    if saved {
        PersistenceOutcome::SummaryOnly
    } else {
        PersistenceOutcome::Unavailable
    }
}

pub(crate) async fn finish_task_callback(
    task_ctx: &TaskReportContext,
    mut callback: TaskCallback,
) -> Result<(), ApiError> {
    let outcome = persist_task_result(&mut callback, task_ctx.operation).await;
    if outcome != PersistenceOutcome::Complete {
        warn!(operation = %task_ctx.operation, ?outcome, "task result persistence degraded");
    }
    #[cfg(feature = "agent")]
    if let Some(reporter) = &task_ctx.reporter {
        reporter.finish(callback, outcome);
    }
    if outcome == PersistenceOutcome::Unavailable {
        return Err(ApiError::service_unavailable(
            "Cannot save task result; verify device state before retrying",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::options::ConnectionDefaults;

    fn test_state() -> Arc<AppState> {
        AppState::new(ConnectionDefaults::default())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cron_fallback_preserves_partial_results_and_only_finishes_pending_tasks()
    -> anyhow::Result<()> {
        let _guard = crate::db::isolated_test_db();
        crate::db::init().await?;
        let operation = TaskOperation::Exec;
        let context =
            TaskReportContext::from_request(operation, Some("cron-a".into()), true).unwrap();
        task_store::save_scheduled_task_accepted("cron-a", operation).await?;
        let summary = task_result_with_counts(
            build_result_summary(operation, TaskResultOutcome::PartialSuccess, "partial"),
            result_counts(2, 1, 1),
        );
        let response = ApiResponse::completed(
            json!({"recording_jsonl":"fixture", "results":[1,2]}),
            summary,
        );
        let callback = build_task_callback(&test_state(), &context, &Ok(response), None);
        task_store::save_task_callback(&callback, operation).await?;
        let mut fallback = build_task_callback::<()>(
            &test_state(),
            &context,
            &Err(ApiError::internal("timeout")),
            None,
        );
        task_store::finish_scheduled_if_pending(&fallback, operation).await?;
        assert!(
            task_store::save_task_callback(&fallback, operation)
                .await
                .is_err()
        );
        assert!(
            task_store::save_scheduled_task_accepted("cron-a", operation)
                .await
                .is_err()
        );
        let detail = task_store::task_detail("cron-a").await?.unwrap();
        assert_eq!(detail.run.outcome.as_deref(), Some("partial_success"));
        assert_eq!(detail.run.result_summary.unwrap()["counts"]["succeeded"], 1);
        assert_eq!(detail.run.result, callback.result);
        assert_eq!(detail.artifacts.len(), 2);
        assert_eq!(detail.artifacts[0].artifact_type, "recording_jsonl");
        assert_eq!(
            serde_json::from_str::<Value>(detail.artifacts[1].content_text.as_deref().unwrap())?,
            callback.result.unwrap()
        );
        fallback.task_id = "cron-b".into();
        task_store::save_scheduled_task_accepted("cron-b", operation).await?;
        for _ in 0..2 {
            task_store::finish_scheduled_if_pending(&fallback, operation).await?;
        }
        let detail = task_store::task_detail("cron-b").await?.unwrap();
        assert_eq!(detail.run.status, "failed");
        assert_eq!(detail.events.len(), 1);
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn task_result_fallback_tracks_actual_recording_availability() -> anyhow::Result<()> {
        let _guard = crate::db::isolated_test_db();
        crate::db::init().await?;
        let operation = TaskOperation::Exec;
        let context =
            TaskReportContext::from_request(operation, Some("summary".into()), true).unwrap();
        let mut summary = build_result_summary(operation, TaskResultOutcome::Success, "ok");
        summary.recording_available = Some(true);
        let response = ApiResponse::completed(json!({"recording_jsonl":"fixture"}), summary);
        let mut callback = build_task_callback(&test_state(), &context, &Ok(response), None);
        task_store::save_task_accepted("summary", operation).await?;
        sqlx::query("CREATE TRIGGER fail_artifacts BEFORE INSERT ON task_artifacts BEGIN SELECT RAISE(ABORT,'fixture'); END").execute(crate::db::pool()).await?;
        assert_eq!(
            persist_task_result(&mut callback, operation).await,
            PersistenceOutcome::SummaryOnly
        );
        let detail = task_store::task_detail("summary").await?.unwrap();
        assert!(!detail.run.has_recording);
        assert_eq!(
            detail.run.result_summary.unwrap()["recording_available"],
            false
        );
        assert!(detail.run.result.is_none());
        assert!(callback.result.is_some());
        assert_eq!(
            callback
                .result_summary
                .as_ref()
                .unwrap()
                .recording_available,
            Some(true)
        );
        task_store::save_task_accepted("failed", operation).await?;
        let context =
            TaskReportContext::from_request(operation, Some("failed".into()), true).unwrap();
        callback.task_id = "failed".into();
        sqlx::query("CREATE TRIGGER fail_result BEFORE UPDATE ON task_runs BEGIN SELECT RAISE(ABORT,'fixture'); END").execute(crate::db::pool()).await?;
        let error = finish_task_callback(&context, callback).await.unwrap_err();
        assert!(matches!(
            error.kind,
            crate::application::error::ErrorKind::Unavailable
        ));
        assert!(
            task_store::task_detail("failed")
                .await?
                .unwrap()
                .run
                .completed_at
                .is_none()
        );
        Ok(())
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

        let callback = build_task_callback(&state, &task_ctx, &Ok(response), None);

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
