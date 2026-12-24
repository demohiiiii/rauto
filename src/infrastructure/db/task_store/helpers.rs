#[cfg(feature = "server")]
use super::*;
use serde_json::Value;

#[cfg(feature = "server")]
pub(super) fn row_to_task_list_item(row: &sqlx::sqlite::SqliteRow) -> Result<TaskRunListItem> {
    Ok(TaskRunListItem {
        task_id: row.try_get("task_id")?,
        operation: row.try_get("operation")?,
        status: row.try_get("status")?,
        outcome: row.try_get("outcome")?,
        summary: row.try_get("summary")?,
        success: row.try_get("success")?,
        agent_name: row.try_get("agent_name")?,
        source: row.try_get("source")?,
        target_label: row.try_get("target_label")?,
        started_at: row.try_get("started_at")?,
        completed_at: row.try_get("completed_at")?,
        execution_time_ms: row
            .try_get::<Option<i64>, _>("execution_time_ms")?
            .map(u64::try_from)
            .transpose()?,
        has_recording: row.try_get("has_recording")?,
        has_error: row.try_get("has_error")?,
    })
}

#[cfg(feature = "server")]
pub(super) fn row_to_task_run_record(row: sqlx::sqlite::SqliteRow) -> Result<TaskRunRecord> {
    let item = row_to_task_list_item(&row)?;
    Ok(TaskRunRecord {
        task_id: item.task_id,
        operation: item.operation,
        status: item.status,
        outcome: item.outcome,
        summary: item.summary,
        success: item.success,
        agent_name: item.agent_name,
        source: item.source,
        target_label: item.target_label,
        started_at: item.started_at,
        completed_at: item.completed_at,
        execution_time_ms: item.execution_time_ms,
        has_recording: item.has_recording,
        has_error: item.has_error,
        result_summary: parse_optional_json(row.try_get("result_summary_json")?),
        result: parse_optional_json(row.try_get("result_json")?),
        error: parse_optional_json(row.try_get("error_json")?),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

#[cfg(feature = "server")]
pub(super) fn row_to_task_event_record(row: sqlx::sqlite::SqliteRow) -> Result<TaskEventRecord> {
    Ok(TaskEventRecord {
        seq: row.try_get::<i64, _>("seq")?.try_into()?,
        task_id: row.try_get("task_id")?,
        operation: row.try_get("operation")?,
        event_type: row.try_get("event_type")?,
        level: row.try_get("level")?,
        stage: row.try_get("stage")?,
        message: row.try_get("message")?,
        progress: row
            .try_get::<Option<i64>, _>("progress")?
            .map(u8::try_from)
            .transpose()?,
        details: parse_optional_json(row.try_get("details_json")?),
        occurred_at: row.try_get("occurred_at")?,
    })
}

#[cfg(feature = "server")]
pub(super) fn row_to_task_artifact_record(
    row: sqlx::sqlite::SqliteRow,
) -> Result<TaskArtifactRecord> {
    Ok(TaskArtifactRecord {
        id: row.try_get::<i64, _>("id")?.try_into()?,
        task_id: row.try_get("task_id")?,
        artifact_type: row.try_get("artifact_type")?,
        name: row.try_get("name")?,
        storage_ref: row.try_get("storage_ref")?,
        content_type: row.try_get("content_type")?,
        size_bytes: row
            .try_get::<Option<i64>, _>("size_bytes")?
            .map(u64::try_from)
            .transpose()?,
        content_text: row.try_get("content_text")?,
        created_at: row.try_get("created_at")?,
    })
}

#[cfg(feature = "server")]
fn parse_optional_json(raw: Option<String>) -> Option<Value> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            serde_json::from_str(trimmed).ok()
        }
    })
}

pub(super) fn infer_target_label_from_details(details: Option<&Value>) -> Option<String> {
    let details = details?;
    details
        .get("connection_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            details
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            details
                .get("device_addr")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            details
                .get("workflow_name")
                .and_then(Value::as_str)
                .map(|value| format!("workflow:{value}"))
        })
        .or_else(|| {
            details
                .get("plan_name")
                .and_then(Value::as_str)
                .map(|value| format!("plan:{value}"))
        })
}
