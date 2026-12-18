//! Reusable timer definitions and atomic propagation to all referencing schedules.
use super::{pool, schedule_store};
use crate::domain::scheduling::{
    StoredTimer, TimerDefinition, next_run_after_ms, timestamp_ms_to_rfc3339,
};
use anyhow::{Result, bail};
use sqlx::{Row, Sqlite, Transaction};

#[derive(Debug, PartialEq, Eq)]
pub enum TimerConflict {
    NameTaken,
    InUse,
}

impl std::fmt::Display for TimerConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NameTaken => "a timer with this name already exists",
            Self::InUse => "timer is referenced; remove its bindings and schedule references first",
        })
    }
}

impl std::error::Error for TimerConflict {}

pub async fn list() -> Result<Vec<StoredTimer>> {
    let rows = sqlx::query("SELECT t.*, (SELECT COUNT(*) FROM schedules s WHERE s.timer_id=t.id) AS reference_count FROM timers t ORDER BY name COLLATE NOCASE,id").fetch_all(pool()).await?;
    rows.into_iter().map(from_row).collect()
}

pub async fn get(id: &str) -> Result<Option<StoredTimer>> {
    let mut tx = pool().begin().await?;
    get_in_transaction(&mut tx, id).await
}

pub(crate) async fn get_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    id: &str,
) -> Result<Option<StoredTimer>> {
    sqlx::query("SELECT t.*, (SELECT COUNT(*) FROM schedules s WHERE s.timer_id=t.id) AS reference_count FROM timers t WHERE id=?")
        .bind(id).fetch_optional(&mut **tx).await?.map(from_row).transpose()
}

pub async fn create(definition: TimerDefinition) -> Result<StoredTimer> {
    definition.validate()?;
    let definition = definition.normalized();
    let id = format!("timer-{:032x}", rand::random::<u128>());
    let now = chrono::Utc::now().timestamp_millis();
    // Reject a valid expression that cannot produce another occurrence.
    next_run_after_ms(&definition.cron_expression, &definition.timezone, now)?;
    let row = sqlx::query(
        "INSERT INTO timers(id,name,cron_expression,timezone,enabled,created_at_ms,updated_at_ms)
         VALUES(?,?,?,?,?,?,?) ON CONFLICT(name) DO NOTHING RETURNING *, 0 AS reference_count",
    )
    .bind(id)
    .bind(definition.name)
    .bind(definition.cron_expression)
    .bind(definition.timezone)
    .bind(definition.enabled)
    .bind(now)
    .bind(now)
    .fetch_optional(pool())
    .await?
    .ok_or(TimerConflict::NameTaken)?;
    from_row(row)
}

pub async fn update(id: &str, definition: TimerDefinition) -> Result<Option<StoredTimer>> {
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    let Some(mut timer) = get_in_transaction(&mut tx, id).await? else {
        return Ok(None);
    };
    timer.definition = definition;
    let updated = update_in_transaction(&mut tx, timer).await?;
    tx.commit().await?;
    Ok(Some(updated))
}

pub async fn set_enabled(id: &str, enabled: bool) -> Result<Option<StoredTimer>> {
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    let Some(mut timer) = get_in_transaction(&mut tx, id).await? else {
        return Ok(None);
    };
    timer.definition.enabled = enabled;
    let updated = update_in_transaction(&mut tx, timer).await?;
    tx.commit().await?;
    Ok(Some(updated))
}

async fn update_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    mut timer: StoredTimer,
) -> Result<StoredTimer> {
    let id = &timer.id;
    timer.definition.validate()?;
    timer.definition = timer.definition.normalized();
    let definition = &timer.definition;
    let now = chrono::Utc::now().timestamp_millis();
    let next = next_run_after_ms(&definition.cron_expression, &definition.timezone, now)?;
    let changed = sqlx::query(
        "UPDATE timers SET name=?,cron_expression=?,timezone=?,enabled=?,updated_at_ms=?
         WHERE id=? AND NOT EXISTS (SELECT 1 FROM timers WHERE name=? AND id<>?)",
    )
    .bind(&definition.name)
    .bind(&definition.cron_expression)
    .bind(&definition.timezone)
    .bind(definition.enabled)
    .bind(now)
    .bind(id)
    .bind(&definition.name)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    if changed.rows_affected() == 0 {
        bail!(TimerConflict::NameTaken);
    }
    let references = sqlx::query_scalar::<_, String>("SELECT id FROM schedules WHERE timer_id=?")
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
    sqlx::query("UPDATE schedules SET cron_expression=?,timezone=?,next_run_at_ms=CASE WHEN enabled=1 AND ? THEN ? ELSE NULL END,updated_at_ms=? WHERE timer_id=?")
        .bind(&definition.cron_expression).bind(&definition.timezone).bind(definition.enabled).bind(next).bind(now).bind(id).execute(&mut **tx).await?;
    for schedule in references {
        schedule_store::cancel_queued(tx, &schedule).await?;
    }
    timer.updated_at = timestamp_ms_to_rfc3339(now);
    Ok(timer)
}

pub async fn delete(id: &str) -> Result<bool> {
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    if let Some(timer) = get_in_transaction(&mut tx, id).await?
        && timer.reference_count > 0
    {
        bail!(TimerConflict::InUse);
    }
    let changed = sqlx::query("DELETE FROM timers WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        == 1;
    tx.commit().await?;
    Ok(changed)
}

fn from_row(row: sqlx::sqlite::SqliteRow) -> Result<StoredTimer> {
    Ok(StoredTimer {
        id: row.get("id"),
        definition: TimerDefinition {
            name: row.get("name"),
            cron_expression: row.get("cron_expression"),
            timezone: row.get("timezone"),
            enabled: row.get("enabled"),
        },
        reference_count: row.get("reference_count"),
        created_at: timestamp_ms_to_rfc3339(row.get("created_at_ms")),
        updated_at: timestamp_ms_to_rfc3339(row.get("updated_at_ms")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::scheduling::{ScheduleDefinition, ScheduledAction},
        infrastructure::db,
    };
    fn definition(name: &str) -> TimerDefinition {
        TimerDefinition {
            name: name.into(),
            cron_expression: "*/5 * * * *".into(),
            timezone: "UTC".into(),
            enabled: true,
        }
    }
    fn task(timer: &str, name: &str) -> ScheduleDefinition {
        serde_json::from_value(serde_json::json!({"name":name,"timer_id":timer,"action":{"type":"orchestrate","template_name":"backup"}})).unwrap()
    }
    async fn setup() -> (db::TestDbPathGuard, std::path::PathBuf) {
        let path =
            std::env::temp_dir().join(format!("rauto-timer-{:032x}.db", rand::random::<u128>()));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        (guard, path)
    }
    async fn cleanup(guard: db::TestDbPathGuard, path: std::path::PathBuf) {
        db::close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn migration_preserves_existing_inline_tasks_and_queued_runs() {
        let path = std::env::temp_dir().join(format!(
            "rauto-timer-upgrade-{:032x}.db",
            rand::random::<u128>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::MIGRATOR
            .run_to(db::V0_5_3_SCHEMA, pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms) VALUES('old','old','0 2 * * *','UTC','orchestrate',?,1,1)")
            .bind(r#"{"type":"orchestrate","template_name":"backup","vars":{}}"#).execute(pool()).await.unwrap();
        sqlx::query("INSERT INTO schedule_runs(id,schedule_id,trigger_type,scheduled_for_ms,status,created_at_ms) VALUES('old-run','old','cron',1,'queued',1)").execute(pool()).await.unwrap();
        // An upgrade opens a fresh pool, as a restarted service does.
        db::close_test_db(&path).await;
        db::init().await.unwrap();
        let schedule = schedule_store::get_schedule("old").await.unwrap().unwrap();
        assert!(schedule.definition.timer_id.is_none());
        assert_eq!(schedule.definition.cron_expression, "0 2 * * *");
        assert_eq!(
            schedule_store::list_schedule_runs("old", 10).await.unwrap()[0].status,
            crate::domain::scheduling::ScheduleRunStatus::Queued
        );
        assert!(list().await.unwrap().is_empty());
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn duplicate_timer_names_are_typed_and_rename_rolls_back() {
        let (guard, path) = setup().await;
        create(definition("first")).await.unwrap();
        let second = create(definition("second")).await.unwrap();
        assert_eq!(second.reference_count, 0);
        schedule_store::create_schedule(task(&second.id, "linked"))
            .await
            .unwrap();
        for error in [
            create(definition("first")).await.unwrap_err(),
            update(&second.id, definition(" first ")).await.unwrap_err(),
        ] {
            assert_eq!(
                error.downcast_ref::<TimerConflict>(),
                Some(&TimerConflict::NameTaken)
            );
        }
        assert_eq!(
            get(&second.id).await.unwrap().unwrap().definition.name,
            "second"
        );
        let updated = update(&second.id, definition(" renamed "))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.definition.name, "renamed");
        assert_eq!(updated.reference_count, 1);
        let paused = set_enabled(&second.id, false).await.unwrap().unwrap();
        assert!(!paused.definition.enabled);
        assert_eq!(paused.reference_count, 1);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shared_timer_updates_pause_resume_and_reference_protection_are_atomic() {
        let (guard, path) = setup().await;
        let timer = create(definition("shared")).await.unwrap();
        let first = schedule_store::create_schedule(task(&timer.id, "first"))
            .await
            .unwrap();
        let second = schedule_store::create_schedule(task(&timer.id, "second"))
            .await
            .unwrap();
        assert_eq!(first.definition.cron_expression, "*/5 * * * *");
        assert_eq!(get(&timer.id).await.unwrap().unwrap().reference_count, 2);
        assert_eq!(
            delete(&timer.id)
                .await
                .unwrap_err()
                .downcast_ref::<TimerConflict>(),
            Some(&TimerConflict::InUse)
        );
        let due = chrono::Utc::now().timestamp_millis();
        sqlx::query("UPDATE schedules SET next_run_at_ms=?")
            .bind(due - 1000)
            .execute(pool())
            .await
            .unwrap();
        assert_eq!(schedule_store::enqueue_due_runs(due, 10).await.unwrap(), 2);
        set_enabled(&timer.id, false).await.unwrap();
        for id in [&first.id, &second.id] {
            let schedule = schedule_store::get_schedule(id).await.unwrap().unwrap();
            assert!(schedule.definition.enabled);
            assert!(schedule.next_run_at.is_none());
            assert_eq!(
                schedule_store::list_schedule_runs(id, 10).await.unwrap()[0].status,
                crate::domain::scheduling::ScheduleRunStatus::Skipped
            );
        }
        assert!(
            schedule_store::claim_pending_runs("worker", due, 10)
                .await
                .unwrap()
                .is_empty()
        );
        // Manual execution is independent of automatic trigger enablement.
        assert!(
            schedule_store::enqueue_manual_run(&first.id)
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(
            schedule_store::claim_pending_runs("worker", due, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        schedule_store::set_schedule_enabled(&second.id, false)
            .await
            .unwrap();
        let manual = schedule_store::enqueue_manual_run(&second.id)
            .await
            .unwrap()
            .unwrap();
        let mut changed = definition("shared-new");
        changed.cron_expression = "15 * * * *".into();
        changed.timezone = "Asia/Shanghai".into();
        update(&timer.id, changed).await.unwrap();
        assert_eq!(
            schedule_store::list_schedule_runs(&second.id, 10)
                .await
                .unwrap()
                .into_iter()
                .find(|run| run.id == manual.id)
                .unwrap()
                .status,
            crate::domain::scheduling::ScheduleRunStatus::Queued
        );
        let updated = schedule_store::get_schedule(&first.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.definition.cron_expression, "15 * * * *");
        assert_eq!(updated.definition.timezone, "Asia/Shanghai");
        assert!(updated.next_run_at.is_some());
        assert!(
            schedule_store::get_schedule(&second.id)
                .await
                .unwrap()
                .unwrap()
                .next_run_at
                .is_none()
        );
        // Failed replacement never changes the previous timing or references.
        let mut invalid = updated.definition.clone();
        invalid.timer_id = Some("missing".into());
        assert!(
            schedule_store::update_schedule(&first.id, invalid)
                .await
                .is_err()
        );
        assert_eq!(
            schedule_store::get_schedule(&first.id)
                .await
                .unwrap()
                .unwrap()
                .definition
                .timer_id,
            Some(timer.id.clone())
        );
        cleanup(guard, path).await;
    }
    #[tokio::test(flavor = "current_thread")]
    async fn managed_collection_plans_cannot_be_modified_as_public_tasks() {
        let (guard, path) = setup().await;
        let timer = create(definition("collect")).await.unwrap();
        let action = ScheduledAction::NetfactCollect {
            sink_id: "primary".into(),
            target: crate::domain::scheduling::NetfactCollectionTarget::Device {
                connection_name: "edge".into(),
                kind: "route".into(),
            },
        };
        let mut tx = pool().begin_with("BEGIN IMMEDIATE").await.unwrap();
        schedule_store::sync_collection_plan(&mut tx, "test-owner", Some(&timer.id), true, action)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let id: String =
            sqlx::query_scalar("SELECT id FROM schedules WHERE owner_key='test-owner'")
                .fetch_one(pool())
                .await
                .unwrap();
        assert!(schedule_store::list_schedules().await.unwrap().is_empty());
        assert!(schedule_store::delete_schedule(&id).await.is_err());
        assert!(
            schedule_store::set_schedule_enabled(&id, false)
                .await
                .is_err()
        );
        assert!(
            schedule_store::update_schedule(&id, task(&timer.id, "changed"))
                .await
                .is_err()
        );
        assert!(
            schedule_store::create_schedule(
                schedule_store::get_schedule(&id)
                    .await
                    .unwrap()
                    .unwrap()
                    .definition
            )
            .await
            .is_err()
        );
        cleanup(guard, path).await;
    }
}
