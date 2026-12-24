use super::error::ApiError;
use crate::infrastructure::db::task_store;
use crate::interfaces::api::models::{
    TaskArtifactDto, TaskEventDto, TaskRunDetailResponse, TaskRunListItem, TaskRunsQuery,
};

pub(crate) async fn list(query: TaskRunsQuery) -> Result<Vec<TaskRunListItem>, ApiError> {
    task_store::list_task_runs(
        query.limit.unwrap_or(50),
        query.operation.as_deref(),
        query.status.as_deref(),
    )
    .await
    .map_err(|_| ApiError::internal("Unable to load tasks"))
}

pub(crate) async fn detail(task_id: &str) -> Result<TaskRunDetailResponse, ApiError> {
    let task_store::TaskDetail {
        run,
        events,
        artifacts,
    } = task_store::task_detail(task_id)
        .await
        .map_err(|_| ApiError::internal("Unable to load task details"))?
        .ok_or_else(|| ApiError::bad_request("task not found"))?;
    Ok(TaskRunDetailResponse {
        task_id: run.task_id,
        operation: run.operation,
        status: run.status,
        outcome: run.outcome,
        summary: run.summary,
        success: run.success,
        agent_name: run.agent_name,
        source: run.source,
        target_label: run.target_label,
        started_at: run.started_at,
        completed_at: run.completed_at,
        execution_time_ms: run.execution_time_ms,
        has_recording: run.has_recording,
        has_error: run.has_error,
        result_summary: run.result_summary,
        result: run.result,
        error: run.error,
        created_at: run.created_at,
        updated_at: run.updated_at,
        events: events
            .into_iter()
            .map(|event| TaskEventDto {
                seq: event.seq,
                task_id: event.task_id,
                operation: event.operation,
                event_type: event.event_type,
                level: event.level,
                stage: event.stage,
                message: event.message,
                progress: event.progress,
                details: event.details,
                occurred_at: event.occurred_at,
            })
            .collect(),
        artifacts: artifacts
            .into_iter()
            .map(|artifact| TaskArtifactDto {
                id: artifact.id,
                artifact_type: artifact.artifact_type,
                name: artifact.name,
                storage_ref: artifact.storage_ref,
                content_type: artifact.content_type,
                size_bytes: artifact.size_bytes,
                content_text: artifact.content_text,
                created_at: artifact.created_at,
            })
            .collect(),
    })
}
