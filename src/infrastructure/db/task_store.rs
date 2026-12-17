#[cfg(feature = "server")]
pub use crate::domain::task::{TaskArtifactRecord, TaskEventRecord, TaskRunRecord};
use crate::domain::task::{TaskCallback, TaskEvent, TaskOperation};
use crate::infrastructure::db;
use anyhow::Result;
use chrono::Utc;
use sqlx::Row;

mod artifacts;
mod helpers;
#[cfg(feature = "server")]
pub(crate) mod workflow_runs;
use self::artifacts::replace_task_artifacts;
use self::helpers::{event_status_name, infer_target_label_from_details};
#[cfg(feature = "server")]
use self::helpers::{
    row_to_task_artifact_record, row_to_task_event_record, row_to_task_run_record,
};

pub fn save_task_accepted(task_id: &str, operation: TaskOperation) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let summary_json = serde_json::to_string(&serde_json::json!({
        "operation": operation,
        "outcome": null,
        "success": false,
        "summary": "Task accepted and queued"
    }))?;
    let task_id = task_id.to_string();
    let operation = operation.to_string();
    db::run_sync(async move {
        sqlx::query(
            r#"
            INSERT INTO task_runs (
                task_id, operation, status, outcome, summary, success, agent_name, source,
                target_label, started_at, completed_at, execution_time_ms, has_recording,
                has_error, result_summary_json, result_json, error_json, created_at, updated_at
            ) VALUES (?, ?, 'queued', NULL, 'Task accepted and queued', 0, NULL, 'agent_async',
                      NULL, ?, NULL, NULL, 0, 0, ?, NULL, NULL, ?, ?)
            ON CONFLICT(task_id) DO UPDATE SET
                operation = excluded.operation,
                status = excluded.status,
                summary = excluded.summary,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(task_id)
        .bind(operation)
        .bind(&now)
        .bind(summary_json)
        .bind(&now)
        .bind(&now)
        .execute(db::pool())
        .await?;
        Ok(())
    })
}

#[cfg(feature = "server")]
pub fn set_task_source(task_id: &str, source: &str) -> Result<()> {
    let task_id = task_id.trim().to_string();
    let source = source.trim().to_string();
    db::run_sync(async move {
        sqlx::query("UPDATE task_runs SET source = ? WHERE task_id = ?")
            .bind(source)
            .bind(task_id)
            .execute(db::pool())
            .await?;
        Ok(())
    })
}

pub fn append_task_event(task_id: &str, operation: TaskOperation, event: &TaskEvent) -> Result<()> {
    let task_id = task_id.to_string();
    let operation = operation.to_string();
    let event = event.clone();
    db::run_sync(async move {
        let event_type = event.event_type.to_string();
        let level = event.level.to_string();
        let stage = event.stage.clone();
        let message = event.message.clone();
        let progress = event.progress.map(i64::from);
        let occurred_at = event.occurred_at.clone();
        let next_seq = sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(&task_id)
        .fetch_one(db::pool())
        .await?;

        let details_json = event
            .details
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                task_id, seq, operation, event_type, level, stage, message, progress,
                details_json, occurred_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&task_id)
        .bind(next_seq)
        .bind(&operation)
        .bind(event_type)
        .bind(level)
        .bind(stage)
        .bind(&message)
        .bind(progress)
        .bind(details_json)
        .bind(occurred_at)
        .execute(db::pool())
        .await?;

        let status = event_status_name(&event);
        let target_label = infer_target_label_from_details(event.details.as_ref());
        let updated_at = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            UPDATE task_runs
            SET
                status = ?,
                summary = ?,
                agent_name = COALESCE(agent_name, ?),
                target_label = COALESCE(target_label, ?),
                updated_at = ?
            WHERE task_id = ?
            "#,
        )
        .bind(status)
        .bind(message)
        .bind(&event.agent_name)
        .bind(target_label)
        .bind(updated_at)
        .bind(&task_id)
        .execute(db::pool())
        .await?;
        Ok(())
    })
}

pub fn save_task_callback(callback: &TaskCallback, operation: TaskOperation) -> Result<()> {
    let callback = callback.clone();
    let operation = operation.to_string();
    db::run_sync(async move {
        let outcome = callback
            .result_summary
            .as_ref()
            .map(|summary| summary.outcome.to_string());
        let summary_text = callback
            .result_summary
            .as_ref()
            .map(|summary| summary.summary.clone())
            .unwrap_or_else(|| {
                callback
                    .error
                    .clone()
                    .unwrap_or_else(|| "Task finished".to_string())
            });
        let success = matches!(callback.status, crate::domain::task::TaskStatus::Success);
        let has_recording = callback
            .result_summary
            .as_ref()
            .and_then(|summary| summary.recording_available)
            .unwrap_or(false);
        let has_error = callback.error.is_some();
        let target_label = callback
            .result_summary
            .as_ref()
            .and_then(|summary| infer_target_label_from_details(summary.details.as_ref()));
        let result_summary_json = callback
            .result_summary
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let result_json = callback
            .result
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let error_json = callback
            .error
            .as_ref()
            .map(|error| serde_json::to_string(&serde_json::json!({ "message": error })))
            .transpose()?;
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"
            INSERT INTO task_runs (
                task_id, operation, status, outcome, summary, success, agent_name, source,
                target_label, started_at, completed_at, execution_time_ms, has_recording,
                has_error, result_summary_json, result_json, error_json, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'agent_task', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(task_id) DO UPDATE SET
                operation = excluded.operation,
                status = excluded.status,
                outcome = excluded.outcome,
                summary = excluded.summary,
                success = excluded.success,
                agent_name = excluded.agent_name,
                target_label = COALESCE(task_runs.target_label, excluded.target_label),
                completed_at = excluded.completed_at,
                execution_time_ms = excluded.execution_time_ms,
                has_recording = excluded.has_recording,
                has_error = excluded.has_error,
                result_summary_json = excluded.result_summary_json,
                result_json = excluded.result_json,
                error_json = excluded.error_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&callback.task_id)
        .bind(&operation)
        .bind(callback.status.to_string())
        .bind(outcome)
        .bind(summary_text)
        .bind(if success { 1 } else { 0 })
        .bind(&callback.agent_name)
        .bind(target_label)
        .bind(&callback.started_at)
        .bind(&callback.completed_at)
        .bind(callback.execution_time_ms as i64)
        .bind(if has_recording { 1 } else { 0 })
        .bind(if has_error { 1 } else { 0 })
        .bind(result_summary_json)
        .bind(result_json)
        .bind(error_json)
        .bind(&callback.started_at)
        .bind(&now)
        .execute(db::pool())
        .await?;

        replace_task_artifacts(
            &callback.task_id,
            &callback.completed_at,
            callback.result.as_ref(),
        )
        .await?;
        Ok(())
    })
}

#[allow(dead_code)]
pub fn task_event_count(task_id: &str) -> Result<u64> {
    let task_id = task_id.to_string();
    db::run_sync(async move {
        let count = sqlx::query("SELECT COUNT(*) AS count FROM task_events WHERE task_id = ?")
            .bind(task_id)
            .fetch_one(db::pool())
            .await?
            .get::<i64, _>("count");
        Ok(count as u64)
    })
}

#[cfg(feature = "server")]
pub fn list_task_runs(
    limit: usize,
    operation: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<TaskRunRecord>> {
    let operation = operation
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let status = status
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    db::run_sync(async move {
        let rows = task_runs_query(limit, operation, status)
            .build()
            .fetch_all(db::pool())
            .await?;
        Ok(rows.into_iter().map(row_to_task_run_record).collect())
    })
}

#[cfg(any(feature = "server", test))]
fn task_runs_query(
    limit: usize,
    operation: Option<String>,
    status: Option<String>,
) -> sqlx::QueryBuilder<sqlx::Sqlite> {
    let mut query = sqlx::QueryBuilder::new("SELECT * FROM task_runs WHERE 1 = 1");
    if let Some(operation) = operation {
        query.push(" AND operation = ").push_bind(operation);
    }
    if let Some(status) = status {
        query.push(" AND status = ").push_bind(status);
    }
    query.push(" ORDER BY updated_at DESC, created_at DESC");
    if limit > 0 {
        query.push(" LIMIT ").push_bind(limit as i64);
    }
    query
}

#[cfg(feature = "server")]
pub fn load_task_run(task_id: &str) -> Result<Option<TaskRunRecord>> {
    let task_id = task_id.trim().to_string();
    if task_id.is_empty() {
        return Ok(None);
    }
    db::run_sync(async move {
        let row = sqlx::query("SELECT * FROM task_runs WHERE task_id = ?")
            .bind(task_id)
            .fetch_optional(db::pool())
            .await?;
        Ok(row.map(row_to_task_run_record))
    })
}

#[cfg(feature = "server")]
pub fn list_task_events(task_id: &str) -> Result<Vec<TaskEventRecord>> {
    let task_id = task_id.trim().to_string();
    if task_id.is_empty() {
        return Ok(Vec::new());
    }
    db::run_sync(async move {
        let rows = sqlx::query("SELECT * FROM task_events WHERE task_id = ? ORDER BY seq ASC")
            .bind(task_id)
            .fetch_all(db::pool())
            .await?;
        Ok(rows.into_iter().map(row_to_task_event_record).collect())
    })
}

#[cfg(feature = "server")]
pub fn list_task_artifacts(task_id: &str) -> Result<Vec<TaskArtifactRecord>> {
    let task_id = task_id.trim().to_string();
    if task_id.is_empty() {
        return Ok(Vec::new());
    }
    db::run_sync(async move {
        let rows = sqlx::query(
            "SELECT * FROM task_artifacts WHERE task_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(task_id)
        .fetch_all(db::pool())
        .await?;
        Ok(rows.into_iter().map(row_to_task_artifact_record).collect())
    })
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[tokio::test]
    async fn task_run_filters_bind_values_and_preserve_order_and_limits() {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE task_runs (
                id INTEGER, operation TEXT, status TEXT, updated_at INTEGER, created_at INTEGER
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        for (id, operation, status, updated, created) in [
            (1, "show", "completed", 1, 1),
            (2, "show", "failed", 3, 2),
            (3, "exec", "completed", 3, 3),
        ] {
            sqlx::query("INSERT INTO task_runs VALUES (?, ?, ?, ?, ?)")
                .bind(id)
                .bind(operation)
                .bind(status)
                .bind(updated)
                .bind(created)
                .execute(&pool)
                .await
                .unwrap();
        }
        for (limit, operation, status, expected) in [
            (0, None, None, vec![3, 2, 1]),
            (1, None, None, vec![3]),
            (0, Some("show"), None, vec![2, 1]),
            (0, None, Some("completed"), vec![3, 1]),
            (0, Some("show"), Some("completed"), vec![1]),
            (0, Some("show' OR 1=1 --"), None, vec![]),
            (0, None, Some("completed' OR 1=1 --"), vec![]),
        ] {
            let rows = task_runs_query(
                limit,
                operation.map(str::to_owned),
                status.map(str::to_owned),
            )
            .build()
            .fetch_all(&pool)
            .await
            .unwrap();
            let ids: Vec<i64> = rows.iter().map(|row| row.get("id")).collect();
            assert_eq!(ids, expected);
        }
        pool.close().await;
    }
}
