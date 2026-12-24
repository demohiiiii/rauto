#[cfg(any(feature = "server", test))]
use crate::domain::scheduling::{ScheduleRunStatus, timestamp_ms_to_rfc3339};
#[cfg(feature = "server")]
use crate::domain::task::{TaskArtifactRecord, TaskEventRecord, TaskRunListItem, TaskRunRecord};
use crate::domain::task::{TaskCallback, TaskEvent, TaskOperation, extract_task_artifacts};
use crate::infrastructure::db;
use anyhow::Result;
use chrono::Utc;
#[cfg(any(feature = "server", test))]
use sqlx::Row;

mod artifacts;
mod helpers;
#[cfg(feature = "server")]
pub(crate) mod workflow_runs;
use self::artifacts::replace_task_artifacts;
use self::helpers::infer_target_label_from_details;
#[cfg(feature = "server")]
use self::helpers::{
    row_to_task_artifact_record, row_to_task_event_record, row_to_task_list_item,
    row_to_task_run_record,
};

#[cfg(any(feature = "server", test))]
pub(super) async fn recover_scheduled_task(
    connection: &mut sqlx::SqliteConnection,
    task_id: Option<&str>,
    now: i64,
) -> Result<(ScheduleRunStatus, Option<&'static str>)> {
    const INTERRUPTED: &str =
        "Scheduled execution interrupted; verify device state before retrying";
    let task = sqlx::query(
        "SELECT task_id, operation, status, success, completed_at FROM task_runs WHERE task_id = ? AND source = 'cron'",
    )
    .bind(task_id)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(task) = task else {
        return Ok((ScheduleRunStatus::Failed, Some(INTERRUPTED)));
    };
    if task.try_get::<Option<&str>, _>("completed_at")?.is_some() {
        if task.try_get::<&str, _>("status")? == "success" && task.try_get::<bool, _>("success")? {
            return Ok((ScheduleRunStatus::Success, None));
        }
        return Ok((
            ScheduleRunStatus::Failed,
            Some("Scheduled task failed; see task details"),
        ));
    }
    interrupt_task(
        connection,
        &task,
        &timestamp_ms_to_rfc3339(now),
        INTERRUPTED,
    )
    .await?;
    Ok((ScheduleRunStatus::Failed, Some(INTERRUPTED)))
}

#[cfg(feature = "agent")]
pub(crate) async fn recover_agent_tasks() -> Result<usize> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let tasks = sqlx::query(
        "SELECT task_id, operation FROM task_runs WHERE completed_at IS NULL
         AND ((source = 'agent_async' AND operation IN ('exec', 'template_execute', 'tx_workflow', 'orchestrate'))
              OR source = 'agent_task')",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let now = Utc::now().to_rfc3339();
    for task in &tasks {
        interrupt_task(
            &mut transaction,
            task,
            &now,
            "Agent execution interrupted; verify device state before retrying",
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(tasks.len())
}

#[cfg(any(feature = "server", test))]
async fn interrupt_task(
    connection: &mut sqlx::SqliteConnection,
    task: &sqlx::sqlite::SqliteRow,
    completed: &str,
    message: &str,
) -> Result<()> {
    use crate::domain::task::{build_error_result_summary, task_name_to_operation};
    let task_id: &str = task.try_get("task_id")?;
    let operation = task_name_to_operation(task.try_get("operation")?);
    let summary = build_error_result_summary(operation, message);
    sqlx::query(
        "UPDATE task_runs SET status = 'failed', outcome = 'failed', success = 0, has_error = 1,
        summary = ?, result_summary_json = ?, error_json = ?, completed_at = ?, updated_at = ?
        WHERE task_id = ? AND completed_at IS NULL",
    )
    .bind(message)
    .bind(serde_json::to_string(&summary)?)
    .bind(serde_json::json!({"message": message}).to_string())
    .bind(completed)
    .bind(completed)
    .bind(task_id)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO task_events (task_id, seq, operation, event_type, level, message, progress, occurred_at)
         SELECT ?, COALESCE(MAX(seq), 0) + 1, ?, 'failed', 'error', ?, 100, ? FROM task_events WHERE task_id = ?",
    )
    .bind(task_id)
    .bind(operation.as_str())
    .bind(message)
    .bind(completed)
    .bind(task_id)
    .execute(connection)
    .await?;
    Ok(())
}

#[cfg(all(test, feature = "server"))]
pub(crate) async fn save_task_accepted(task_id: &str, operation: TaskOperation) -> Result<()> {
    let mut connection = db::pool().acquire().await?;
    anyhow::ensure!(
        insert_accepted(&mut connection, task_id, operation, "agent_async").await?,
        "task ID already in use"
    );
    Ok(())
}

#[cfg(feature = "agent")]
pub(crate) enum AgentTaskSource {
    Queued,
    Inline,
}

#[cfg(feature = "agent")]
pub(crate) struct PendingAgentTask(sqlx::Transaction<'static, sqlx::Sqlite>);

#[cfg(feature = "agent")]
impl PendingAgentTask {
    pub(crate) async fn commit(self) -> Result<()> {
        self.0.commit().await?;
        Ok(())
    }
}

#[cfg(feature = "agent")]
#[derive(Default)]
pub(crate) struct AgentAdmissions(std::sync::OnceLock<sqlx::SqlitePool>);

#[cfg(feature = "agent")]
impl AgentAdmissions {
    pub(crate) async fn prepare(
        &self,
        task_id: &str,
        operation: TaskOperation,
        source: AgentTaskSource,
    ) -> Result<Option<PendingAgentTask>> {
        let source = match source {
            AgentTaskSource::Queued => "agent_async",
            AgentTaskSource::Inline => "agent_task",
        };
        let writer = self.0.get_or_init(|| {
            sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_lazy_with((*db::pool().connect_options()).clone())
        });
        let mut transaction = writer.begin_with("BEGIN IMMEDIATE").await?;
        if !insert_accepted(&mut transaction, task_id, operation, source).await? {
            return Ok(None);
        }
        Ok(Some(PendingAgentTask(transaction)))
    }
}

#[cfg(feature = "server")]
pub(crate) async fn save_scheduled_task_accepted(
    task_id: &str,
    operation: TaskOperation,
) -> Result<()> {
    let mut connection = db::pool().acquire().await?;
    anyhow::ensure!(
        insert_accepted(&mut connection, task_id, operation, "cron").await?,
        "task ID already in use"
    );
    Ok(())
}

pub(super) async fn insert_accepted(
    connection: &mut sqlx::SqliteConnection,
    task_id: &str,
    operation: TaskOperation,
    source: &str,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let summary_json = serde_json::to_string(&serde_json::json!({
        "operation": operation,
        "outcome": null,
        "success": false,
        "summary": "Task accepted and queued"
    }))?;
    let inserted = sqlx::query(
        r#"
            INSERT INTO task_runs (
                task_id, operation, status, outcome, summary, success, agent_name, source,
                target_label, started_at, completed_at, execution_time_ms, has_recording,
                has_error, result_summary_json, result_json, error_json, created_at, updated_at
            ) VALUES (?, ?, 'queued', NULL, 'Task accepted and queued', 0, NULL, ?,
                      NULL, ?, NULL, NULL, 0, 0, ?, NULL, NULL, ?, ?)
            ON CONFLICT(task_id) DO UPDATE SET
                status = excluded.status,
                summary = excluded.summary,
                updated_at = excluded.updated_at
            WHERE excluded.source = 'cron' AND task_runs.source = 'cron'
              AND task_runs.operation = excluded.operation AND task_runs.completed_at IS NULL
            "#,
    )
    .bind(task_id)
    .bind(operation.as_str())
    .bind(source)
    .bind(&now)
    .bind(summary_json)
    .bind(&now)
    .bind(&now)
    .execute(connection)
    .await?;
    Ok(inserted.rows_affected() == 1)
}

pub(crate) async fn append_task_event(
    task_id: &str,
    operation: TaskOperation,
    event: &TaskEvent,
) -> Result<()> {
    let details_json = event
        .details
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;

    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let target_label = infer_target_label_from_details(event.details.as_ref());
    let updated_at = Utc::now().to_rfc3339();
    let updated = sqlx::query(
        r#"
            UPDATE task_runs
            SET
                status = 'running',
                summary = ?,
                agent_name = COALESCE(agent_name, ?),
                target_label = COALESCE(target_label, ?),
                updated_at = ?
            WHERE task_id = ? AND operation = ? AND completed_at IS NULL
              AND source IN ('agent_task', 'agent_async', 'cron')
            "#,
    )
    .bind(&event.message)
    .bind(&event.agent_name)
    .bind(target_label)
    .bind(updated_at)
    .bind(task_id)
    .bind(operation.as_str())
    .execute(&mut *transaction)
    .await?;
    anyhow::ensure!(updated.rows_affected() == 1, "task is not active");
    sqlx::query(
        r#"
            INSERT INTO task_events (
                task_id, seq, operation, event_type, level, stage, message, progress,
                details_json, occurred_at
            ) SELECT ?, COALESCE(MAX(seq), 0) + 1, ?, ?, ?, ?, ?, ?, ?, ?
              FROM task_events WHERE task_id = ?
            "#,
    )
    .bind(task_id)
    .bind(operation.as_str())
    .bind(event.event_type.to_string())
    .bind(event.level.to_string())
    .bind(&event.stage)
    .bind(&event.message)
    .bind(event.progress.map(i64::from))
    .bind(details_json)
    .bind(&event.occurred_at)
    .bind(task_id)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn save_task_callback(
    callback: &TaskCallback,
    operation: TaskOperation,
) -> Result<()> {
    let operation = operation.to_string();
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
    let artifacts = extract_task_artifacts(
        &callback.task_id,
        &callback.completed_at,
        callback.result.as_ref(),
    );
    let now = Utc::now().to_rfc3339();
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let written = sqlx::query(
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
            WHERE task_runs.operation = excluded.operation
              AND task_runs.source IN ('cron', 'agent_task', 'agent_async')
              AND task_runs.completed_at IS NULL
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
    .execute(&mut *transaction)
    .await?;
    anyhow::ensure!(
        written.rows_affected() == 1,
        "task is already complete or owned by a workflow"
    );
    replace_task_artifacts(&mut transaction, &callback.task_id, &artifacts).await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(feature = "server")]
pub(crate) async fn finish_scheduled_if_pending(
    callback: &TaskCallback,
    operation: TaskOperation,
) -> Result<()> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let task = sqlx::query("SELECT task_id, operation, completed_at FROM task_runs WHERE task_id = ? AND operation = ? AND source = 'cron'")
        .bind(&callback.task_id).bind(operation.as_str()).fetch_one(&mut *transaction).await?;
    if task.try_get::<Option<&str>, _>("completed_at")?.is_none() {
        interrupt_task(
            &mut transaction,
            &task,
            &callback.completed_at,
            callback.error.as_deref().unwrap_or("Scheduled task failed"),
        )
        .await?;
        sqlx::query("UPDATE task_runs SET execution_time_ms = ?, agent_name = ? WHERE task_id = ?")
            .bind(i64::try_from(callback.execution_time_ms)?)
            .bind(&callback.agent_name)
            .bind(&callback.task_id)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(())
}

#[cfg(all(test, feature = "server"))]
pub(crate) async fn task_event_count(task_id: &str) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM task_events WHERE task_id = ?")
            .bind(task_id)
            .fetch_one(db::pool())
            .await?,
    )
}

#[cfg(feature = "server")]
pub(crate) async fn list_task_runs(
    limit: usize,
    operation: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<TaskRunListItem>> {
    let rows = task_runs_query(limit, operation, status)
        .build()
        .fetch_all(db::pool())
        .await?;
    rows.iter().map(row_to_task_list_item).collect()
}

#[cfg(any(feature = "server", test))]
fn task_runs_query(
    limit: usize,
    operation: Option<&str>,
    status: Option<&str>,
) -> sqlx::QueryBuilder<sqlx::Sqlite> {
    let mut query = sqlx::QueryBuilder::new(
        "SELECT task_id, operation, status, outcome, summary, success, agent_name, source,
                target_label, started_at, completed_at, execution_time_ms, has_recording, has_error
         FROM task_runs WHERE 1 = 1",
    );
    if let Some(operation) = operation.map(str::trim).filter(|value| !value.is_empty()) {
        query
            .push(" AND operation = ")
            .push_bind(operation.to_owned());
    }
    if let Some(status) = status.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(" AND status = ").push_bind(status.to_owned());
    }
    query.push(" ORDER BY updated_at DESC, created_at DESC, task_id ASC");
    if limit > 0 {
        query
            .push(" LIMIT ")
            .push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    }
    query
}

#[cfg(feature = "server")]
pub(crate) struct TaskDetail {
    pub run: TaskRunRecord,
    pub events: Vec<TaskEventRecord>,
    pub artifacts: Vec<TaskArtifactRecord>,
}

#[cfg(feature = "server")]
pub(crate) async fn task_detail(task_id: &str) -> Result<Option<TaskDetail>> {
    let task_id = task_id.trim();
    if task_id.is_empty() {
        return Ok(None);
    }
    let mut transaction = db::pool().begin().await?;
    let Some(run) = sqlx::query("SELECT * FROM task_runs WHERE task_id = ?")
        .bind(task_id)
        .fetch_optional(&mut *transaction)
        .await?
    else {
        return Ok(None);
    };
    let events = sqlx::query("SELECT * FROM task_events WHERE task_id = ? ORDER BY seq ASC")
        .bind(task_id)
        .fetch_all(&mut *transaction)
        .await?;
    let artifacts = sqlx::query(
        "SELECT * FROM task_artifacts WHERE task_id = ? ORDER BY created_at ASC, id ASC",
    )
    .bind(task_id)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(Some(TaskDetail {
        run: row_to_task_run_record(run)?,
        events: events
            .into_iter()
            .map(row_to_task_event_record)
            .collect::<Result<_>>()?,
        artifacts: artifacts
            .into_iter()
            .map(row_to_task_artifact_record)
            .collect::<Result<_>>()?,
    }))
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[cfg(feature = "agent")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn agent_tasks_recover_once_without_touching_other_owners() -> Result<()> {
        let _guard = db::isolated_test_db();
        db::init().await?;
        let admissions = AgentAdmissions::default();
        for (id, operation, source) in [
            (
                "pending",
                TaskOperation::TxWorkflow,
                AgentTaskSource::Queued,
            ),
            ("sync", TaskOperation::Exec, AgentTaskSource::Inline),
        ] {
            admissions
                .prepare(id, operation, source)
                .await?
                .unwrap()
                .commit()
                .await?;
        }
        save_task_accepted("discovery", TaskOperation::DeviceDiscovery).await?;
        save_scheduled_task_accepted("cron", TaskOperation::TxWorkflow).await?;
        assert!(
            insert_accepted(
                &mut *db::pool().acquire().await?,
                "integration",
                TaskOperation::TxWorkflow,
                "integration_workflow"
            )
            .await?
        );
        for id in ["pending", "sync", "discovery", "cron", "integration"] {
            assert!(
                admissions
                    .prepare(id, TaskOperation::Exec, AgentTaskSource::Queued)
                    .await?
                    .is_none()
            );
        }
        assert_eq!(recover_agent_tasks().await?, 2);
        assert_eq!(recover_agent_tasks().await?, 0);
        for id in ["pending", "sync"] {
            let TaskDetail {
                run: task, events, ..
            } = task_detail(id).await?.unwrap();
            assert_eq!(task.status, "failed");
            assert!(task.has_error && task.completed_at.is_some());
            assert!(task.summary.contains("verify device state"));
            assert_eq!(task.result_summary.unwrap()["operation"], task.operation);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].event_type, "failed");
        }
        for id in ["discovery", "cron", "integration"] {
            let detail = task_detail(id).await?.unwrap();
            assert_eq!(detail.run.status, "queued");
            assert!(detail.events.is_empty());
        }
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn agent_tasks_serialize_progress_and_commit_artifacts_with_the_result() -> Result<()> {
        use crate::domain::task::{TaskEventLevel, TaskEventType, TaskStatus};
        let _guard = db::isolated_test_db();
        db::init().await?;
        let id = "concurrent";
        save_task_accepted(id, TaskOperation::Exec).await?;
        let event = TaskEvent {
            task_id: id.into(),
            agent_name: "fixture".into(),
            event_type: TaskEventType::Progress,
            level: TaskEventLevel::Info,
            stage: None,
            message: "progress".into(),
            progress: Some(50),
            details: None,
            occurred_at: Utc::now().to_rfc3339(),
        };
        futures_util::future::try_join_all(
            (0..24).map(|_| append_task_event(id, TaskOperation::Exec, &event)),
        )
        .await?;
        assert_eq!(
            task_detail(id)
                .await?
                .unwrap()
                .events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            (1..=24).collect::<Vec<_>>()
        );
        let callback = TaskCallback {
            task_id: id.into(),
            agent_name: "fixture".into(),
            status: TaskStatus::Success,
            started_at: event.occurred_at.clone(),
            completed_at: Utc::now().to_rfc3339(),
            execution_time_ms: 1,
            result_summary: None,
            error: None,
            result: Some(serde_json::json!({"recording_jsonl":"fixture"})),
        };
        sqlx::query("CREATE TRIGGER fail_artifact BEFORE INSERT ON task_artifacts WHEN NEW.artifact_type = 'execution_result_json' BEGIN SELECT RAISE(ABORT, 'failed'); END")
            .execute(db::pool()).await?;
        assert!(
            save_task_callback(&callback, TaskOperation::Exec)
                .await
                .is_err()
        );
        let detail = task_detail(id).await?.unwrap();
        assert_eq!(detail.run.status, "running");
        assert!(detail.artifacts.is_empty());
        sqlx::query("DROP TRIGGER fail_artifact")
            .execute(db::pool())
            .await?;
        save_task_callback(&callback, TaskOperation::Exec).await?;
        assert!(
            append_task_event(id, TaskOperation::Exec, &event)
                .await
                .is_err()
        );
        assert!(save_task_accepted(id, TaskOperation::Exec).await.is_err());
        let late = TaskCallback {
            status: TaskStatus::Failed,
            result: None,
            ..callback
        };
        assert!(
            save_task_callback(&late, TaskOperation::Exec)
                .await
                .is_err()
        );
        let detail = task_detail(id).await?.unwrap();
        assert_eq!(detail.run.status, "success");
        assert_eq!(task_event_count(id).await?, 24);
        assert_eq!(detail.artifacts.len(), 2);
        Ok(())
    }

    #[cfg(feature = "server")]
    #[tokio::test]
    async fn task_queries_need_only_one_connection_and_no_blocking_runtime() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        save_task_accepted("fixture", TaskOperation::Exec).await?;
        let mut occupied = Vec::new();
        for _ in 1..db::pool().options().get_max_connections() {
            occupied.push(db::pool().acquire().await?);
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let rows = list_task_runs(0, Some(" exec "), Some(" ")).await?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_id, "fixture");
            let detail = task_detail(" fixture ").await?.unwrap();
            assert_eq!(detail.run.result_summary.unwrap()["operation"], "exec");
            assert!(detail.events.is_empty() && detail.artifacts.is_empty());
            assert!(task_detail("missing").await?.is_none());
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        drop(occupied);
        db::close_test_db(&path).await;
        Ok(())
    }

    #[tokio::test]
    async fn task_run_filters_bind_values_and_preserve_order_and_limits() {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        db::MIGRATOR.run(&pool).await.unwrap();
        for (id, operation, status, updated, created) in [
            (1, "show", "completed", 1, 1),
            (2, "show", "failed", 3, 2),
            (3, "exec", "completed", 3, 3),
        ] {
            sqlx::query("INSERT INTO task_runs (task_id, operation, status, updated_at, created_at, summary, success, started_at) VALUES (?, ?, ?, ?, ?, 'fixture', 0, 'now')")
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
            let rows = task_runs_query(limit, operation, status)
                .build()
                .fetch_all(&pool)
                .await
                .unwrap();
            let ids: Vec<i64> = rows
                .iter()
                .map(|row| {
                    assert!(row.try_get_raw("result_json").is_err());
                    assert!(row.try_get_raw("result_summary_json").is_err());
                    assert!(row.try_get_raw("error_json").is_err());
                    row.get::<&str, _>("task_id").parse().unwrap()
                })
                .collect();
            assert_eq!(ids, expected);
        }
        pool.close().await;
    }
}
