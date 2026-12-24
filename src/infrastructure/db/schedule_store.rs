use crate::domain::scheduling::{
    MisfirePolicy, OverlapPolicy, ScheduleDefinition, ScheduleRun, ScheduleRunStatus,
    ScheduledAction, StoredSchedule, next_run_after_ms, timestamp_ms_to_rfc3339,
};
use crate::infrastructure::db;
use anyhow::{Context, Result, anyhow, bail};
use sqlx::{Row, Sqlite, Transaction};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(feature = "server", test))]
const MISFIRE_GRACE_MS: i64 = 60_000;

#[cfg(any(feature = "server", test))]
#[derive(Debug, Clone)]
pub struct ClaimedScheduleRun {
    #[cfg(feature = "server")]
    pub schedule: StoredSchedule,
    pub run: ScheduleRun,
}

pub async fn create_schedule(definition: ScheduleDefinition) -> Result<StoredSchedule> {
    ensure_user_action(&definition)?;
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let id = new_id("schedule");
    write_definition(&mut tx, &id, definition, None).await?;
    tx.commit().await?;
    get_schedule(&id)
        .await?
        .ok_or_else(|| anyhow!("created schedule was not found"))
}

pub async fn update_schedule(
    id: &str,
    definition: ScheduleDefinition,
) -> Result<Option<StoredSchedule>> {
    ensure_user_action(&definition)?;
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let Some(row) = sqlx::query("SELECT * FROM schedules WHERE id=?")
        .bind(id.trim())
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    ensure_unmanaged(&row)?;
    write_definition(&mut tx, id.trim(), definition, None).await?;
    tx.commit().await?;
    get_schedule(id).await
}

pub async fn set_schedule_enabled(id: &str, enabled: bool) -> Result<Option<StoredSchedule>> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let Some(row) = sqlx::query("SELECT * FROM schedules WHERE id=?")
        .bind(id.trim())
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    ensure_unmanaged(&row)?;
    let mut definition = row_to_schedule(row)?.definition;
    definition.enabled = enabled;
    write_definition(&mut tx, id.trim(), definition, None).await?;
    tx.commit().await?;
    get_schedule(id).await
}

pub async fn delete_schedule(id: &str) -> Result<bool> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let Some(row) = sqlx::query("SELECT * FROM schedules WHERE id=?")
        .bind(id.trim())
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(false);
    };
    ensure_unmanaged(&row)?;
    if active_run_exists(&mut tx, id.trim()).await? {
        bail!("schedule has an active run");
    }
    sqlx::query("DELETE FROM schedules WHERE id=?")
        .bind(id.trim())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

fn ensure_user_action(definition: &ScheduleDefinition) -> Result<()> {
    definition.validate()?;
    if matches!(definition.action, ScheduledAction::NetfactCollect { .. }) {
        bail!("collection schedules are managed through netfact bindings");
    }
    Ok(())
}

fn ensure_unmanaged(row: &sqlx::sqlite::SqliteRow) -> Result<()> {
    if row.get::<Option<String>, _>("owner_key").is_some() {
        bail!("collection schedules are managed through netfact bindings");
    }
    Ok(())
}

pub(crate) async fn cancel_queued(tx: &mut Transaction<'_, Sqlite>, id: &str) -> Result<()> {
    sqlx::query("UPDATE schedule_runs SET status='skipped',skip_reason='timing or binding changed',completed_at_ms=? WHERE schedule_id=? AND status='queued' AND trigger_type='cron'")
        .bind(now_ms()).bind(id).execute(&mut **tx).await?;
    Ok(())
}

async fn write_definition(
    tx: &mut Transaction<'_, Sqlite>,
    id: &str,
    definition: ScheduleDefinition,
    owner: Option<&str>,
) -> Result<()> {
    definition.validate()?;
    let mut definition = definition.normalized();
    let mut effective_enabled = definition.enabled;
    if let Some(timer_id) = &definition.timer_id {
        let timer = super::timer_store::get_in_transaction(tx, timer_id)
            .await?
            .ok_or_else(|| anyhow!("timer not found"))?;
        definition.cron_expression = timer.definition.cron_expression;
        definition.timezone = timer.definition.timezone;
        effective_enabled &= timer.definition.enabled;
    }
    let now = now_ms();
    let next = effective_enabled
        .then(|| next_run_after_ms(&definition.cron_expression, &definition.timezone, now))
        .transpose()?;
    sqlx::query("INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,payload_version,enabled,overlap_policy,misfire_policy,max_runtime_seconds,next_run_at_ms,created_at_ms,updated_at_ms,timer_id,owner_key) VALUES(?,?,?,?,?,?,1,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,cron_expression=excluded.cron_expression,timezone=excluded.timezone,action_type=excluded.action_type,action_payload_json=excluded.action_payload_json,enabled=excluded.enabled,overlap_policy=excluded.overlap_policy,misfire_policy=excluded.misfire_policy,max_runtime_seconds=excluded.max_runtime_seconds,next_run_at_ms=excluded.next_run_at_ms,updated_at_ms=excluded.updated_at_ms,timer_id=excluded.timer_id")
        .bind(id).bind(&definition.name).bind(&definition.cron_expression).bind(&definition.timezone)
        .bind(definition.action.action_type()).bind(serde_json::to_string(&definition.action)?)
        .bind(definition.enabled).bind(definition.overlap_policy.as_str()).bind(definition.misfire_policy.as_str())
        .bind(definition.max_runtime_seconds as i64).bind(next).bind(now).bind(now).bind(&definition.timer_id).bind(owner)
        .execute(&mut **tx).await?;
    cancel_queued(tx, id).await?;
    Ok(())
}

pub(crate) fn binding_owner(sink: &str, connection: &str, kind: &str) -> String {
    serde_json::json!(["device", sink, connection, kind]).to_string()
}
pub(crate) fn rule_owner(sink: &str, rule: &str) -> String {
    serde_json::json!(["rule", sink, rule]).to_string()
}

/// Keep a binding and its collection schedule in one SQLite transaction.
pub(crate) async fn sync_collection_plan(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    timer_id: Option<&str>,
    enabled: bool,
    action: ScheduledAction,
) -> Result<()> {
    let existing = sqlx::query("SELECT * FROM schedules WHERE owner_key=?")
        .bind(owner)
        .fetch_optional(&mut **tx)
        .await?;
    if timer_id.is_none() && existing.is_none() {
        return Ok(());
    }
    let id = existing
        .as_ref()
        .map(|row| row.get::<String, _>("id"))
        .unwrap_or_else(|| new_id("collection"));
    let definition = ScheduleDefinition {
        timer_id: timer_id.map(str::to_owned),
        name: format!("netfact:{id}"),
        cron_expression: "0 0 * * *".into(),
        timezone: "UTC".into(),
        action,
        enabled: enabled && timer_id.is_some(),
        overlap_policy: OverlapPolicy::Skip,
        misfire_policy: MisfirePolicy::FireOnce,
        max_runtime_seconds: 3600,
    };
    write_definition(tx, &id, definition, Some(owner)).await
}

pub(crate) async fn detach_collection_plan(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
) -> Result<()> {
    let id = sqlx::query_scalar::<_, String>("SELECT id FROM schedules WHERE owner_key=?")
        .bind(owner)
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(id) = id {
        sqlx::query("UPDATE schedules SET enabled=0,timer_id=NULL,next_run_at_ms=NULL,updated_at_ms=? WHERE id=?").bind(now_ms()).bind(&id).execute(&mut **tx).await?;
        cancel_queued(tx, &id).await?;
    }
    Ok(())
}

pub async fn get_schedule(id: &str) -> Result<Option<StoredSchedule>> {
    let row = sqlx::query("SELECT * FROM schedules WHERE id = ?")
        .bind(id.trim())
        .fetch_optional(db::pool())
        .await?;
    row.map(row_to_schedule).transpose()
}

pub async fn list_schedules() -> Result<Vec<StoredSchedule>> {
    let rows = sqlx::query(
        "SELECT * FROM schedules WHERE owner_key IS NULL ORDER BY name COLLATE NOCASE ASC",
    )
    .fetch_all(db::pool())
    .await?;
    rows.into_iter().map(row_to_schedule).collect()
}

pub async fn list_schedule_runs(schedule_id: &str, limit: usize) -> Result<Vec<ScheduleRun>> {
    let rows = sqlx::query(
        r#"
        SELECT r.*, s.name AS schedule_name
        FROM schedule_runs r
        JOIN schedules s ON s.id = r.schedule_id
        WHERE r.schedule_id = ?
        ORDER BY r.created_at_ms DESC
        LIMIT ?
        "#,
    )
    .bind(schedule_id.trim())
    .bind(limit.clamp(1, 500) as i64)
    .fetch_all(db::pool())
    .await?;
    rows.into_iter().map(row_to_schedule_run).collect()
}

pub async fn enqueue_manual_run(schedule_id: &str) -> Result<Option<ScheduleRun>> {
    let Some(schedule) = get_schedule(schedule_id).await? else {
        return Ok(None);
    };
    let now = now_ms();
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let latest_scheduled_for = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT MAX(scheduled_for_ms) FROM schedule_runs WHERE schedule_id = ?",
    )
    .bind(schedule_id)
    .fetch_one(&mut *transaction)
    .await?;
    let scheduled_for = latest_scheduled_for
        .map(|value| now.max(value.saturating_add(1)))
        .unwrap_or(now);
    let active = active_run_exists(&mut transaction, schedule_id).await?;
    let should_skip = active && schedule.definition.overlap_policy == OverlapPolicy::Skip;
    let run = insert_run(
        &mut transaction,
        &schedule,
        "manual",
        scheduled_for,
        should_skip,
        should_skip.then_some("another run is already active"),
    )
    .await?;
    transaction.commit().await?;
    Ok(Some(run))
}

#[cfg(any(feature = "server", test))]
pub async fn enqueue_due_runs(now: i64, limit: usize) -> Result<usize> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let rows = sqlx::query(
        r#"
        SELECT * FROM schedules
        WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?
          AND (owner_key IS NULL OR EXISTS(SELECT 1 FROM netfact_sinks WHERE id=json_extract(schedules.action_payload_json,'$.sink_id') AND enabled=1))
        ORDER BY next_run_at_ms ASC
        LIMIT ?
        "#,
    )
    .bind(now)
    .bind(limit.clamp(1, 100) as i64)
    .fetch_all(&mut *transaction)
    .await?;

    let mut created = 0;
    for row in rows {
        let schedule = row_to_schedule(row)?;
        let scheduled_for = schedule_next_run_ms(&schedule)?;
        let next_run_at = next_run_after_ms(
            &schedule.definition.cron_expression,
            &schedule.definition.timezone,
            now,
        )?;
        let active = active_run_exists(&mut transaction, &schedule.id).await?;
        let missed = now.saturating_sub(scheduled_for) > MISFIRE_GRACE_MS;
        let skip_reason = if active && schedule.definition.overlap_policy == OverlapPolicy::Skip {
            Some("another run is already active")
        } else if missed && schedule.definition.misfire_policy == MisfirePolicy::Skip {
            Some("missed trigger skipped by policy")
        } else {
            None
        };
        insert_run(
            &mut transaction,
            &schedule,
            "cron",
            scheduled_for,
            skip_reason.is_some(),
            skip_reason,
        )
        .await?;
        sqlx::query(
            "UPDATE schedules SET next_run_at_ms = ?, updated_at_ms = ? WHERE id = ? AND next_run_at_ms = ?",
        )
        .bind(next_run_at)
        .bind(now)
        .bind(&schedule.id)
        .bind(scheduled_for)
        .execute(&mut *transaction)
        .await?;
        created += 1;
    }
    transaction.commit().await?;
    Ok(created)
}

#[cfg(any(feature = "server", test))]
pub async fn claim_pending_runs(
    owner: &str,
    now: i64,
    limit: usize,
) -> Result<Vec<ClaimedScheduleRun>> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let rows = sqlx::query(
        r#"
        SELECT r.id, r.schedule_id, r.task_id, r.status,
               (s.owner_key IS NOT NULL AND s.action_type = 'netfact_collect'
                AND NOT EXISTS (
                    SELECT 1 FROM task_runs t
                    WHERE t.task_id = r.task_id AND t.source = 'cron' AND t.completed_at IS NOT NULL
                )) AS resumable
        FROM schedule_runs r
        JOIN schedules s ON s.id = r.schedule_id
        WHERE (r.status = 'queued'
           OR (r.status = 'running' AND COALESCE(r.lease_until_ms, 0) <= ?))
          AND (s.owner_key IS NULL OR EXISTS (
              SELECT 1 FROM netfact_sinks
              WHERE id = json_extract(s.action_payload_json, '$.sink_id') AND enabled = 1
          ))
        ORDER BY r.created_at_ms ASC
        LIMIT ?
        "#,
    )
    .bind(now)
    .bind(limit.clamp(1, 100) as i64)
    .fetch_all(&mut *transaction)
    .await?;

    let mut claimed = Vec::new();
    for row in rows {
        let run_id: String = row.try_get("id")?;
        if row.try_get::<&str, _>("status")? == "running" && !row.try_get::<bool, _>("resumable")? {
            let (status, error) = super::task_store::recover_scheduled_task(
                &mut transaction,
                row.try_get("task_id")?,
                now,
            )
            .await?;
            complete_run(
                &mut transaction,
                &run_id,
                row.try_get("schedule_id")?,
                status,
                error,
                now,
            )
            .await?;
            continue;
        }
        let schedule_row = sqlx::query(
            r#"
            SELECT s.*
            FROM schedules s
            JOIN schedule_runs r ON r.schedule_id = s.id
            WHERE r.id = ?
            "#,
        )
        .bind(&run_id)
        .fetch_one(&mut *transaction)
        .await?;
        let schedule = row_to_schedule(schedule_row)?;
        let timer_enabled = if let Some(timer_id) = &schedule.definition.timer_id {
            super::timer_store::get_in_transaction(&mut transaction, timer_id)
                .await?
                .is_some_and(|timer| timer.definition.enabled)
        } else {
            true
        };
        let automatic: bool =
            sqlx::query_scalar("SELECT trigger_type='cron' FROM schedule_runs WHERE id=?")
                .bind(&run_id)
                .fetch_one(&mut *transaction)
                .await?;
        if automatic && (!schedule.definition.enabled || !timer_enabled) {
            sqlx::query("UPDATE schedule_runs SET status='skipped',skip_reason='schedule or timer disabled',completed_at_ms=?,lease_owner=NULL,lease_until_ms=NULL WHERE id=?")
                .bind(now).bind(&run_id).execute(&mut *transaction).await?;
            continue;
        }
        let lease_until = now.saturating_add(
            (schedule.definition.max_runtime_seconds as i64)
                .saturating_add(60)
                .saturating_mul(1_000),
        );
        let updated = sqlx::query(
            r#"
            UPDATE schedule_runs
            SET status = 'running', started_at_ms = COALESCE(started_at_ms, ?),
                lease_owner = ?, lease_until_ms = ?
            WHERE id = ?
              AND (status = 'queued' OR (status = 'running' AND COALESCE(lease_until_ms, 0) <= ?))
            "#,
        )
        .bind(now)
        .bind(owner)
        .bind(lease_until)
        .bind(&run_id)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() == 0 {
            continue;
        }
        let run_row = sqlx::query(
            r#"
            SELECT r.*, s.name AS schedule_name
            FROM schedule_runs r
            JOIN schedules s ON s.id = r.schedule_id
            WHERE r.id = ?
            "#,
        )
        .bind(&run_id)
        .fetch_one(&mut *transaction)
        .await?;
        claimed.push(ClaimedScheduleRun {
            #[cfg(feature = "server")]
            schedule,
            run: row_to_schedule_run(run_row)?,
        });
    }
    transaction.commit().await?;
    Ok(claimed)
}

#[cfg(any(feature = "server", test))]
pub async fn finish_run(
    run_id: &str,
    owner: &str,
    status: ScheduleRunStatus,
    error: Option<&str>,
) -> Result<bool> {
    if !matches!(
        status,
        ScheduleRunStatus::Success | ScheduleRunStatus::Failed
    ) {
        return Err(anyhow!(
            "a running schedule can only finish as success or failed"
        ));
    }
    let now = now_ms();
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let schedule_id = sqlx::query_scalar::<_, String>(
        "SELECT schedule_id FROM schedule_runs WHERE id = ? AND lease_owner = ? AND status = 'running'",
    )
    .bind(run_id)
    .bind(owner)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(schedule_id) = schedule_id else {
        return Ok(false);
    };
    complete_run(&mut transaction, run_id, &schedule_id, status, error, now).await?;
    transaction.commit().await?;
    Ok(true)
}

#[cfg(any(feature = "server", test))]
async fn complete_run(
    transaction: &mut Transaction<'_, Sqlite>,
    run_id: &str,
    schedule_id: &str,
    status: ScheduleRunStatus,
    error: Option<&str>,
    now: i64,
) -> Result<()> {
    sqlx::query(
        r#"
        UPDATE schedule_runs
        SET status = ?, error = ?, completed_at_ms = ?, lease_owner = NULL,
            lease_until_ms = NULL
        WHERE id = ? AND status = 'running'
        "#,
    )
    .bind(status.as_str())
    .bind(error)
    .bind(now)
    .bind(run_id)
    .execute(&mut **transaction)
    .await?;
    sqlx::query("UPDATE schedules SET last_run_at_ms = ?, updated_at_ms = ? WHERE id = ?")
        .bind(now)
        .bind(now)
        .bind(schedule_id)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

#[cfg(feature = "server")]
pub async fn next_due_at_ms() -> Result<Option<i64>> {
    Ok(sqlx::query_scalar::<_, Option<i64>>(
        "SELECT MIN(next_run_at_ms) FROM schedules WHERE enabled=1 AND (owner_key IS NULL OR EXISTS(SELECT 1 FROM netfact_sinks WHERE id=json_extract(schedules.action_payload_json,'$.sink_id') AND enabled=1))",
    )
    .fetch_one(db::pool())
    .await?)
}

async fn active_run_exists(
    transaction: &mut Transaction<'_, Sqlite>,
    schedule_id: &str,
) -> Result<bool> {
    let count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM schedule_runs WHERE schedule_id = ? AND status IN ('queued', 'running')",
    )
    .bind(schedule_id)
    .fetch_one(&mut **transaction)
    .await?;
    Ok(count > 0)
}

async fn insert_run(
    transaction: &mut Transaction<'_, Sqlite>,
    schedule: &StoredSchedule,
    trigger_type: &str,
    scheduled_for: i64,
    skipped: bool,
    skip_reason: Option<&str>,
) -> Result<ScheduleRun> {
    let id = new_id("run");
    let task_id = (!skipped).then(|| format!("cron-{id}"));
    let now = now_ms();
    let status = if skipped {
        ScheduleRunStatus::Skipped
    } else {
        ScheduleRunStatus::Queued
    };
    sqlx::query(
        r#"
        INSERT INTO schedule_runs (
            id, schedule_id, task_id, trigger_type, scheduled_for_ms, status,
            skip_reason, completed_at_ms, created_at_ms
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&schedule.id)
    .bind(&task_id)
    .bind(trigger_type)
    .bind(scheduled_for)
    .bind(status.as_str())
    .bind(skip_reason)
    .bind(skipped.then_some(now))
    .bind(now)
    .execute(&mut **transaction)
    .await?;
    Ok(ScheduleRun {
        id,
        schedule_id: schedule.id.clone(),
        schedule_name: schedule.definition.name.clone(),
        task_id,
        trigger_type: trigger_type.to_string(),
        scheduled_for: timestamp_ms_to_rfc3339(scheduled_for),
        status,
        skip_reason: skip_reason.map(ToOwned::to_owned),
        error: None,
        started_at: None,
        completed_at: skipped.then(|| timestamp_ms_to_rfc3339(now)),
        created_at: timestamp_ms_to_rfc3339(now),
    })
}

fn row_to_schedule(row: sqlx::sqlite::SqliteRow) -> Result<StoredSchedule> {
    let action_type: String = row.get("action_type");
    let action_json: String = row.get("action_payload_json");
    let action: ScheduledAction = serde_json::from_str(&action_json)
        .with_context(|| format!("invalid {action_type} schedule action payload"))?;
    if action.action_type() != action_type {
        return Err(anyhow!(
            "schedule action type '{}' does not match payload type '{}'",
            action_type,
            action.action_type()
        ));
    }
    let next_run_at_ms: Option<i64> = row.get("next_run_at_ms");
    let last_run_at_ms: Option<i64> = row.get("last_run_at_ms");
    Ok(StoredSchedule {
        id: row.get("id"),
        definition: ScheduleDefinition {
            timer_id: row.get("timer_id"),
            name: row.get("name"),
            cron_expression: row.get("cron_expression"),
            timezone: row.get("timezone"),
            action,
            enabled: row.get("enabled"),
            overlap_policy: OverlapPolicy::from_str(
                row.get::<String, _>("overlap_policy").as_str(),
            )?,
            misfire_policy: MisfirePolicy::from_str(
                row.get::<String, _>("misfire_policy").as_str(),
            )?,
            max_runtime_seconds: row.get::<i64, _>("max_runtime_seconds") as u64,
        },
        next_run_at: next_run_at_ms.map(timestamp_ms_to_rfc3339),
        last_run_at: last_run_at_ms.map(timestamp_ms_to_rfc3339),
        created_at: timestamp_ms_to_rfc3339(row.get("created_at_ms")),
        updated_at: timestamp_ms_to_rfc3339(row.get("updated_at_ms")),
    })
}

fn row_to_schedule_run(row: sqlx::sqlite::SqliteRow) -> Result<ScheduleRun> {
    let started_at_ms: Option<i64> = row.get("started_at_ms");
    let completed_at_ms: Option<i64> = row.get("completed_at_ms");
    Ok(ScheduleRun {
        id: row.get("id"),
        schedule_id: row.get("schedule_id"),
        schedule_name: row.get("schedule_name"),
        task_id: row.get("task_id"),
        trigger_type: row.get("trigger_type"),
        scheduled_for: timestamp_ms_to_rfc3339(row.get("scheduled_for_ms")),
        status: ScheduleRunStatus::from_str(row.get::<String, _>("status").as_str())?,
        skip_reason: row.get("skip_reason"),
        error: row.get("error"),
        started_at: started_at_ms.map(timestamp_ms_to_rfc3339),
        completed_at: completed_at_ms.map(timestamp_ms_to_rfc3339),
        created_at: timestamp_ms_to_rfc3339(row.get("created_at_ms")),
    })
}

#[cfg(any(feature = "server", test))]
fn schedule_next_run_ms(schedule: &StoredSchedule) -> Result<i64> {
    let value = schedule
        .next_run_at
        .as_deref()
        .ok_or_else(|| anyhow!("due schedule is missing next_run_at"))?;
    Ok(chrono::DateTime::parse_from_rfc3339(value)?.timestamp_millis())
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{:016x}", rand::random::<u64>())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scheduling::{
        MisfirePolicy, OverlapPolicy, ScheduleDefinition, ScheduledAction,
    };
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn definition(name: &str, enabled: bool) -> ScheduleDefinition {
        ScheduleDefinition {
            timer_id: None,
            name: name.to_string(),
            cron_expression: "*/5 * * * *".to_string(),
            timezone: "Asia/Shanghai".to_string(),
            action: ScheduledAction::Orchestrate {
                template_name: "nightly".to_string(),
                vars: json!({"site": "lab"}),
            },
            enabled,
            overlap_policy: OverlapPolicy::Skip,
            misfire_policy: MisfirePolicy::FireOnce,
            max_runtime_seconds: 300,
        }
    }

    async fn setup_test_db(test_name: &str) -> (db::TestDbPathGuard, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "rauto-schedule-{test_name}-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.expect("initialize schedule test database");
        (guard, path)
    }

    async fn cleanup_test_db(guard: db::TestDbPathGuard, path: &Path) {
        db::close_test_db(path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn creates_and_updates_persisted_schedule() {
        let (guard, path) = setup_test_db("crud").await;
        let created = create_schedule(definition("nightly", true))
            .await
            .expect("create schedule");
        assert!(created.next_run_at.is_some());
        assert_eq!(created.definition.action.action_type(), "orchestrate");

        let mut changed = created.definition.clone();
        changed.cron_expression = "15 3 * * *".to_string();
        changed.enabled = false;
        let updated = update_schedule(&created.id, changed)
            .await
            .expect("update schedule")
            .expect("schedule exists");
        assert_eq!(updated.definition.cron_expression, "15 3 * * *");
        assert!(updated.next_run_at.is_none());

        cleanup_test_db(guard, &path).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn manual_run_is_claimed_only_once() {
        let (guard, path) = setup_test_db("claim").await;
        let schedule = create_schedule(definition("manual", false))
            .await
            .expect("create schedule");
        let queued = enqueue_manual_run(&schedule.id)
            .await
            .expect("enqueue manual run")
            .expect("schedule exists");
        assert_eq!(queued.status, ScheduleRunStatus::Queued);

        let claimed = claim_pending_runs("owner-a", now_ms(), 4)
            .await
            .expect("claim run");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].run.id, queued.id);
        assert!(
            claim_pending_runs("owner-b", now_ms(), 4)
                .await
                .expect("second claim")
                .is_empty()
        );

        cleanup_test_db(guard, &path).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn expired_ordinary_runs_are_reconciled_without_replaying_commands() -> Result<()> {
        let (guard, path) = setup_test_db("interruption").await;
        let schedule = create_schedule(definition("manual", false)).await?;
        for previous in ["running", "success", "failed", "missing"] {
            let queued = enqueue_manual_run(&schedule.id).await?.unwrap();
            let now = now_ms();
            let claimed = claim_pending_runs("original", now, 4).await?;
            assert_eq!(claimed.len(), 1);
            assert_eq!(claimed[0].run.id, queued.id);
            let task_id = queued.task_id.unwrap();
            if previous != "missing" {
                sqlx::query("INSERT INTO task_runs(task_id,operation,status,summary,success,source,started_at,completed_at,created_at,updated_at)
                    VALUES (?, 'orchestrate', ?, 'original', ?, 'cron', 'start', ?, 'start', 'start')")
                    .bind(&task_id).bind(previous).bind(previous == "success")
                    .bind((previous != "running").then_some("done"))
                    .execute(db::pool()).await?;
            }
            assert!(claim_pending_runs("new", now + 1, 4).await?.is_empty());
            assert_eq!(
                list_schedule_runs(&schedule.id, 4)
                    .await?
                    .iter()
                    .find(|run| run.id == queued.id)
                    .unwrap()
                    .status,
                ScheduleRunStatus::Running
            );
            assert!(
                claim_pending_runs("new", now + 400_000, 4)
                    .await?
                    .is_empty()
            );
            assert!(!finish_run(&queued.id, "original", ScheduleRunStatus::Success, None).await?);
            let runs = list_schedule_runs(&schedule.id, 4).await?;
            let run = runs.iter().find(|run| run.id == queued.id).unwrap();
            let expected = if previous == "success" {
                ScheduleRunStatus::Success
            } else {
                ScheduleRunStatus::Failed
            };
            assert_eq!(run.status, expected);
            assert!(run.completed_at.is_some());
            if matches!(previous, "running" | "missing") {
                assert!(
                    run.error
                        .as_deref()
                        .unwrap()
                        .contains("verify device state")
                );
            }
            if previous != "missing" {
                let (status, summary, completed): (String, String, String) = sqlx::query_as(
                    "SELECT status, summary, completed_at FROM task_runs WHERE task_id=?",
                )
                .bind(&task_id)
                .fetch_one(db::pool())
                .await?;
                assert_eq!(status, expected.as_str());
                if previous == "running" {
                    assert_eq!(run.error.as_deref(), Some(summary.as_str()));
                } else {
                    assert_eq!(summary, "original");
                    assert_eq!(completed, "done");
                }
            }
        }
        cleanup_test_db(guard, &path).await;
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn overlap_policy_records_skipped_manual_run() {
        let (guard, path) = setup_test_db("overlap").await;
        let schedule = create_schedule(definition("overlap", false))
            .await
            .expect("create schedule");
        let first = enqueue_manual_run(&schedule.id)
            .await
            .expect("enqueue first run")
            .expect("schedule exists");
        let second = enqueue_manual_run(&schedule.id)
            .await
            .expect("enqueue overlapping run")
            .expect("schedule exists");
        assert_eq!(first.status, ScheduleRunStatus::Queued);
        assert_eq!(second.status, ScheduleRunStatus::Skipped);
        assert!(second.skip_reason.is_some());
        assert!(delete_schedule(&schedule.id).await.is_err());

        cleanup_test_db(guard, &path).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn due_schedule_advances_before_dispatch() {
        let (guard, path) = setup_test_db("due").await;
        let schedule = create_schedule(definition("due", true))
            .await
            .expect("create schedule");
        let due_at = now_ms().saturating_sub(1_000);
        sqlx::query("UPDATE schedules SET next_run_at_ms = ? WHERE id = ?")
            .bind(due_at)
            .bind(&schedule.id)
            .execute(db::pool())
            .await
            .expect("make schedule due");

        assert_eq!(
            enqueue_due_runs(now_ms(), 10).await.expect("enqueue due"),
            1
        );
        assert_eq!(
            enqueue_due_runs(now_ms(), 10)
                .await
                .expect("enqueue due again"),
            0
        );
        let runs = list_schedule_runs(&schedule.id, 10)
            .await
            .expect("list runs");
        assert_eq!(runs.len(), 1);

        cleanup_test_db(guard, &path).await;
    }
}
