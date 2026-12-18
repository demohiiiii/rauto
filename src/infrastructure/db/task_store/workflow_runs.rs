use super::{Result, Utc, db};
use crate::domain::task::workflow::{
    BlockProgress, WorkflowEvent, WorkflowStatus, WorkflowTask, summary_reason,
};
use crate::domain::task::{TaskEventType, TaskResultSummary, TaskStatus};
use anyhow::{Context, ensure};
use serde::{Deserialize, de::value::StrDeserializer};
use sqlx::{Row, SqliteConnection};

pub async fn save_preview(
    plan_id: &str,
    principal: &str,
    session: &[u8],
    expires_at: i64,
    snapshot: &str,
) -> Result<()> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM workflow_plans WHERE state = 'preview' AND expires_at <= ?")
        .bind(Utc::now().timestamp())
        .execute(&mut *transaction)
        .await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM workflow_plans WHERE state = 'preview'")
            .fetch_one(&mut *transaction)
            .await?;
    ensure!(count < 1024, "too many pending previews");
    sqlx::query(
        "INSERT INTO workflow_plans(plan_id, principal, session_digest, expires_at, snapshot)
                 VALUES (?, ?, ?, ?, ?)",
    )
    .bind(plan_id)
    .bind(principal)
    .bind(session)
    .bind(expires_at)
    .bind(snapshot)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub async fn receipt(
    connection: &mut SqliteConnection,
    principal: &str,
    key: &str,
) -> Result<Option<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT plan_id, task_id FROM workflow_plans WHERE principal = ? AND request_id = ?",
    )
    .bind(principal)
    .bind(key)
    .fetch_optional(connection)
    .await?)
}

pub async fn preview(
    connection: &mut SqliteConnection,
    principal: &str,
    session: &[u8],
    plan_id: &str,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT snapshot FROM workflow_plans WHERE principal = ? AND session_digest = ?
                           AND plan_id = ? AND state = 'preview' AND expires_at > ?",
    )
    .bind(principal)
    .bind(session)
    .bind(plan_id)
    .bind(Utc::now().timestamp())
    .fetch_optional(connection)
    .await?)
}

async fn event(
    connection: &mut SqliteConnection,
    task_id: &str,
    kind: TaskEventType,
    stage: WorkflowStatus,
    progress: Option<&BlockProgress>,
    now: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO task_events(task_id, seq, operation, event_type, level, stage, message, details_json, occurred_at)
        SELECT task_id, (SELECT COALESCE(MAX(seq), 0) + 1 FROM task_events WHERE task_id = ?),
               operation, ?, CASE WHEN has_error THEN 'error' ELSE 'info' END, ?, summary, ?, ?
        FROM task_runs WHERE task_id = ?")
        .bind(task_id).bind(kind.as_str()).bind(serde_json::to_value(stage)?.as_str())
        .bind(progress.map(serde_json::to_string).transpose()?).bind(now).bind(task_id).execute(connection).await?;
    Ok(())
}

pub async fn enqueue(
    connection: &mut SqliteConnection,
    plan_id: &str,
    key: &str,
    task_id: &str,
    target: &str,
    connection_id: &str,
    total_blocks: usize,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO task_runs(task_id, operation, status, summary, success, source, target_label, started_at, created_at, updated_at)
        VALUES (?, 'tx_workflow', 'queued', 'Workflow accepted and queued', 0, 'integration_workflow', ?, ?, ?, ?)")
        .bind(task_id).bind(target).bind(&now).bind(&now).bind(&now).execute(&mut *connection).await?;
    let update = sqlx::query("UPDATE workflow_plans SET request_id = ?, task_id = ?, state = 'queued', session_digest = NULL,
                              connection_id = ?, total_blocks = ?
                              WHERE plan_id = ? AND state = 'preview'")
        .bind(key).bind(task_id).bind(connection_id).bind(i64::try_from(total_blocks)?).bind(plan_id).execute(&mut *connection).await?;
    ensure!(update.rows_affected() == 1, "plan already consumed");
    event(
        connection,
        task_id,
        TaskEventType::Log,
        WorkflowStatus::Queued,
        None,
        &now,
    )
    .await
}

pub async fn next() -> Result<Option<(String, String, String)>> {
    Ok(sqlx::query_as("SELECT plan_id, task_id, snapshot FROM workflow_plans
        WHERE state = 'queued' ORDER BY (SELECT created_at FROM task_runs WHERE task_id = workflow_plans.task_id), rowid LIMIT 1")
        .fetch_optional(db::pool()).await?)
}

pub async fn running(connection: &mut SqliteConnection) -> Result<Vec<(String, u64)>> {
    Ok(sqlx::query_as(
        "SELECT task_id, succeeded_blocks FROM workflow_plans WHERE state = 'running'",
    )
    .fetch_all(connection)
    .await?)
}

pub async fn request_cancel(connection: &mut SqliteConnection, task_id: &str) -> Result<()> {
    let update = sqlx::query(
        "UPDATE workflow_plans SET cancel_requested = 1
         WHERE task_id = ? AND state = 'running' AND cancel_requested = 0",
    )
    .bind(task_id)
    .execute(&mut *connection)
    .await?;
    ensure!(update.rows_affected() == 1, "workflow no longer running");
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "UPDATE task_runs SET summary = 'Workflow cancellation requested', updated_at = ?
         WHERE task_id = ?",
    )
    .bind(&now)
    .bind(task_id)
    .execute(&mut *connection)
    .await?;
    event(
        connection,
        task_id,
        TaskEventType::Progress,
        WorkflowStatus::Cancelling,
        None,
        &now,
    )
    .await
}

pub async fn queued(task_id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM workflow_plans WHERE task_id = ? AND state = 'queued')",
    )
    .bind(task_id)
    .fetch_one(db::pool())
    .await?)
}

pub async fn cancellation_requested(task_id: &str) -> Result<bool> {
    let mut connection = db::pool().acquire().await?;
    cancellation_requested_on(&mut connection, task_id).await
}

pub async fn cancellation_requested_on(
    connection: &mut SqliteConnection,
    task_id: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT cancel_requested FROM workflow_plans WHERE task_id = ? AND state = 'running'",
    )
    .bind(task_id)
    .fetch_one(connection)
    .await?)
}

pub async fn record_blocks(
    connection: &mut SqliteConnection,
    task_id: &str,
    blocks: &[BlockProgress],
) -> Result<bool> {
    let succeeded = blocks.iter().filter(|block| block.committed).count();
    let cancelling: bool = sqlx::query_scalar(
        "UPDATE workflow_plans SET succeeded_blocks = succeeded_blocks + ?, failed_blocks = failed_blocks + ?
         WHERE task_id = ? AND state = 'running' RETURNING cancel_requested",
    )
    .bind(i64::try_from(succeeded)?)
    .bind(i64::try_from(blocks.len() - succeeded)?)
    .bind(task_id)
    .fetch_one(&mut *connection)
    .await?;
    let stage = WorkflowStatus::from_task(TaskStatus::Running, cancelling, None);
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "UPDATE task_runs SET updated_at = ?, summary = 'Workflow block completed' WHERE task_id = ?",
    )
    .bind(&now)
    .bind(task_id)
    .execute(&mut *connection)
    .await?;
    for block in blocks {
        event(
            connection,
            task_id,
            TaskEventType::StepCompleted,
            stage,
            Some(block),
            &now,
        )
        .await?;
    }
    Ok(cancelling)
}

pub async fn claim(connection: &mut SqliteConnection, task_id: &str) -> Result<bool> {
    let update = sqlx::query(
        "UPDATE workflow_plans SET state = 'running', snapshot = NULL
                              WHERE task_id = ? AND state = 'queued'",
    )
    .bind(task_id)
    .execute(&mut *connection)
    .await?;
    if update.rows_affected() == 0 {
        return Ok(false);
    }
    let now = Utc::now().to_rfc3339();
    let updated = sqlx::query("UPDATE task_runs SET status = 'running', summary = 'Workflow started', started_at = ?, updated_at = ?
                 WHERE task_id = ? AND status = 'queued' AND source = 'integration_workflow'")
        .bind(&now).bind(&now).bind(task_id).execute(&mut *connection).await?;
    ensure!(updated.rows_affected() == 1, "inconsistent workflow task");
    event(
        connection,
        task_id,
        TaskEventType::Started,
        WorkflowStatus::Running,
        None,
        &now,
    )
    .await?;
    Ok(true)
}

pub async fn finish(
    connection: &mut SqliteConnection,
    task_id: &str,
    summary: &TaskResultSummary,
    started: bool,
) -> Result<()> {
    let update = sqlx::query("UPDATE workflow_plans SET state = 'finished', snapshot = NULL WHERE task_id = ? AND state = ?")
        .bind(task_id).bind(if started { "running" } else { "queued" }).execute(&mut *connection).await?;
    if update.rows_affected() == 0 {
        return Ok(());
    }
    let now = Utc::now().to_rfc3339();
    let (status, kind) = if summary.success {
        ("success", TaskEventType::Completed)
    } else {
        ("failed", TaskEventType::Failed)
    };
    sqlx::query("UPDATE task_runs SET status = ?, outcome = ?, summary = ?, success = ?, has_error = ?,
                 result_summary_json = ?, completed_at = ?, updated_at = ?,
                 execution_time_ms = MAX(0, CAST((julianday(?) - julianday(started_at)) * 86400000 AS INTEGER))
                 WHERE task_id = ? RETURNING task_id")
        .bind(status).bind(summary.outcome.as_str()).bind(&summary.summary).bind(summary.success).bind(!summary.success)
        .bind(serde_json::to_string(summary)?).bind(&now).bind(&now).bind(&now).bind(task_id)
        .fetch_one(&mut *connection).await.context("missing workflow task")?;
    let stage = WorkflowStatus::from_task(
        if summary.success {
            TaskStatus::Success
        } else {
            TaskStatus::Failed
        },
        false,
        summary_reason(summary),
    );
    event(connection, task_id, kind, stage, None, &now).await
}

pub async fn task(
    connection: &mut SqliteConnection,
    principal: &str,
    task_id: &str,
) -> Result<Option<WorkflowTask>> {
    let Some(row) = sqlx::query("SELECT p.connection_id, p.total_blocks, p.succeeded_blocks, p.failed_blocks,
        p.cancel_requested, r.status, r.result_summary_json FROM workflow_plans p JOIN task_runs r USING(task_id)
        WHERE p.task_id = ? AND p.principal = ? AND r.source = 'integration_workflow' AND r.operation = 'tx_workflow'
        AND (p.state = r.status OR (p.state = 'finished' AND r.status IN ('success','failed')))")
        .bind(task_id).bind(principal).fetch_optional(connection).await? else {
        return Ok(None);
    };
    let summary = row
        .try_get::<Option<&str>, _>("result_summary_json")?
        .map(serde_json::from_str::<TaskResultSummary>)
        .transpose()?;
    let reason = summary.as_ref().and_then(summary_reason);
    let status = TaskStatus::deserialize(StrDeserializer::<serde::de::value::Error>::new(
        row.try_get("status")?,
    ))?;
    Ok(Some(WorkflowTask {
        connection_id: row.try_get("connection_id")?,
        status: WorkflowStatus::from_task(status, row.try_get("cancel_requested")?, reason),
        outcome: summary.map(|summary| summary.outcome),
        reason,
        total: row.try_get::<i64, _>("total_blocks")?.try_into()?,
        succeeded: row.try_get::<i64, _>("succeeded_blocks")?.try_into()?,
        failed: row.try_get::<i64, _>("failed_blocks")?.try_into()?,
    }))
}

pub async fn events(
    connection: &mut SqliteConnection,
    task_id: &str,
    after: i64,
    limit: i64,
) -> Result<Vec<WorkflowEvent>> {
    let rows = sqlx::query(
        "SELECT seq, event_type, stage, occurred_at, details_json FROM task_events
        WHERE task_id = ? AND operation = 'tx_workflow' AND seq > ? ORDER BY seq LIMIT ?",
    )
    .bind(task_id)
    .bind(after)
    .bind(limit)
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let event_type = TaskEventType::parse(row.try_get("event_type")?)
                .context("invalid workflow event")?;
            Ok(WorkflowEvent {
                seq: row.try_get::<i64, _>("seq")?.try_into()?,
                event_type,
                stage: WorkflowStatus::deserialize(
                    StrDeserializer::<serde::de::value::Error>::new(row.try_get("stage")?),
                )?,
                occurred_at: row.try_get("occurred_at")?,
                progress: if event_type == TaskEventType::StepCompleted {
                    Some(serde_json::from_str(row.try_get("details_json")?)?)
                } else {
                    None
                },
            })
        })
        .collect()
}
