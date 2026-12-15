//! SQLite delivery state. All report bytes are immutable after preparation.
use crate::config::{config_catalog, connection_store};
#[cfg(test)]
use crate::domain::netfact::{Authentication, TestFixture};
use crate::domain::{
    device::NewDeviceConfigSnapshot,
    netfact::{
        Binding, Capture, CaptureInput, Delivery, DeliveryRecoveryAction, DeliveryState,
        QueuedDelivery, Sink, SinkStatus, normalization, rules,
    },
};
use crate::infrastructure::db;
use anyhow::{Result, bail};
use sqlx::{Row, Sqlite, Transaction};

#[cfg(any(feature = "server", test))]
pub struct SinkRecord {
    pub config: Sink,
    pub registration_id: String,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    #[cfg(test)]
    pub session_bytes: Option<Vec<u8>>,
    #[cfg(feature = "server")]
    pub retry_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDelivery {
    pub binding: Binding,
    pub session_id: String,
    pub rule: Option<rules::BindingRule>,
    pub normalizer: normalization::Normalizer,
}

#[cfg(any(feature = "server", test))]
pub struct Pending {
    pub delivery: Delivery,
    pub capture: Option<Capture>,
    pub bytes: Option<Vec<u8>>,
    pub digest: Option<String>,
    #[cfg(feature = "server")]
    pub source_session_id: String,
}

#[cfg(any(feature = "server", test))]
fn request_id() -> String {
    format!("rauto-{:032x}", rand::random::<u128>())
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(any(feature = "server", test))]
pub async fn sink(id: &str) -> Result<SinkRecord> {
    let row = sqlx::query("SELECT * FROM netfact_sinks WHERE id = ?")
        .bind(id)
        .fetch_one(db::pool())
        .await?;
    Ok(SinkRecord {
        config: serde_json::from_str(&row.get::<String, _>("config_json"))?,
        registration_id: row.get("registration_id"),
        session_id: row.get("session_id"),
        agent_id: row.get("agent_id"),
        #[cfg(test)]
        session_bytes: row.get("session_bytes"),
        #[cfg(feature = "server")]
        retry_at_ms: row.get("retry_at_ms"),
    })
}

#[cfg(feature = "server")]
pub(crate) async fn has_enabled_sink() -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM netfact_sinks WHERE enabled=1)")
            .fetch_one(db::pool())
            .await?,
    )
}

#[cfg(any(feature = "cli", test))]
pub async fn list_sinks() -> Result<Vec<Sink>> {
    let rows = sqlx::query("SELECT config_json FROM netfact_sinks WHERE enabled=1 ORDER BY id ASC")
        .fetch_all(db::pool())
        .await?;
    rows.into_iter()
        .map(|row| Ok(serde_json::from_str(&row.get::<String, _>("config_json"))?))
        .collect()
}

/// Disable persisted destinations when the service starts without a target.
/// This prevents a previous process configuration from being interpreted as
/// an implicit runtime destination.
#[cfg(any(feature = "server", test))]
pub async fn disable_all_sinks() -> Result<()> {
    sqlx::query("UPDATE netfact_sinks SET enabled=0")
        .execute(db::pool())
        .await?;
    Ok(())
}

/// Reconcile the single sink selected at process startup.
///
/// Destination identity is pinned after the first initialization so queued
/// reports cannot accidentally be delivered to a different database. Changes
/// to credentials create a fresh registration/session while preserving the
/// durable outbox. Local queue-limit changes preserve the existing session.
#[cfg(any(feature = "server", test))]
pub async fn initialize_sink(config: &Sink) -> Result<()> {
    config.validate()?;
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE netfact_sinks SET enabled=0 WHERE id<>?")
        .bind(&config.id)
        .execute(&mut *tx)
        .await?;
    let old = sqlx::query_scalar::<_, String>("SELECT config_json FROM netfact_sinks WHERE id=?")
        .bind(&config.id)
        .fetch_optional(&mut *tx)
        .await?;
    let (registration_id, reset_session) = if let Some(old) = old {
        let old: Sink = serde_json::from_str(&old)?;
        if !config.same_destination(&old) {
            bail!("netfact sink destination is pinned; use a new --netfact-sink-id")
        }
        let registration =
            sqlx::query_scalar::<_, String>("SELECT registration_id FROM netfact_sinks WHERE id=?")
                .bind(&config.id)
                .fetch_one(&mut *tx)
                .await?;
        if old.auth != config.auth {
            (request_id(), true)
        } else {
            (registration, false)
        }
    } else {
        (request_id(), true)
    };
    sqlx::query(
        "INSERT INTO netfact_sinks(id,config_json,enabled,registration_id,session_id,session_bytes,agent_id,reason,retry_at_ms) VALUES(?,?,1,?,NULL,NULL,NULL,NULL,0) ON CONFLICT(id) DO UPDATE SET config_json=excluded.config_json,enabled=1,registration_id=excluded.registration_id,session_id=CASE WHEN ? THEN NULL ELSE netfact_sinks.session_id END,session_bytes=CASE WHEN ? THEN NULL ELSE netfact_sinks.session_bytes END,agent_id=CASE WHEN ? THEN NULL ELSE netfact_sinks.agent_id END,reason=CASE WHEN ? THEN 'NEED_BASELINE' ELSE netfact_sinks.reason END,retry_at_ms=0",
    )
    .bind(&config.id)
    .bind(serde_json::to_string(config)?)
    .bind(&registration_id)
    .bind(reset_session)
    .bind(reset_session)
    .bind(reset_session)
    .bind(reset_session)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_bindings(sink_id: Option<&str>) -> Result<Vec<Binding>> {
    let rows = if let Some(sink_id) = sink_id {
        sqlx::query(
            "SELECT config_json,enabled FROM netfact_bindings WHERE sink_id=? ORDER BY connection_name, kind",
        )
        .bind(sink_id)
        .fetch_all(db::pool())
        .await?
    } else {
        sqlx::query(
            "SELECT config_json,enabled FROM netfact_bindings ORDER BY sink_id, connection_name, kind",
        )
        .fetch_all(db::pool())
        .await?
    };
    rows.into_iter()
        .map(|row| {
            let mut binding: Binding = serde_json::from_str(&row.get::<String, _>("config_json"))?;
            binding.enabled = row.get("enabled");
            Ok(binding)
        })
        .collect()
}

pub async fn upsert_binding(binding: Binding) -> Result<Binding> {
    binding.validate()?;
    sqlx::query("SELECT id FROM netfact_sinks WHERE id=? AND enabled=1")
        .bind(&binding.sink_id)
        .fetch_one(db::pool())
        .await?;
    let connection = connection_store::load_connection_raw(&binding.connection_name)?;
    if !connection.enabled {
        bail!("connection is disabled");
    }
    if connection.host.as_deref().is_none_or(str::is_empty) {
        bail!("connection host is required");
    }
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    if binding.enabled {
        let profile = connection
            .device_profile
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("a concrete device profile is required"))?;
        let normalizer =
            super::netfact_normalizer_store::resolve(&mut tx, profile, &binding.format).await?;
        super::netfact_rule_store::validate_collection(&mut tx, &binding, profile, &normalizer)
            .await?;
    }
    super::netfact_rule_store::check_explicit_writer(&mut tx, &binding).await?;
    sqlx::query(
        "INSERT INTO netfact_bindings(sink_id,connection_name,kind,config_json,enabled) VALUES(?,?,?,?,?) ON CONFLICT(sink_id,connection_name,kind) DO UPDATE SET config_json=excluded.config_json,enabled=excluded.enabled",
    )
    .bind(&binding.sink_id)
    .bind(&binding.connection_name)
    .bind(&binding.kind)
    .bind(serde_json::to_string(&binding)?)
    .bind(binding.enabled)
    .execute(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(database) if database.is_unique_violation() => {
            anyhow::anyhow!("netfact device already has an enabled binding in this sink")
        }
        _ => error.into(),
    })?;
    super::schedule_store::sync_collection_plan(
        &mut tx,
        &super::schedule_store::binding_owner(
            &binding.sink_id,
            &binding.connection_name,
            &binding.kind,
        ),
        binding.timer_id.as_deref(),
        binding.enabled,
        crate::domain::scheduling::ScheduledAction::NetfactCollect {
            sink_id: binding.sink_id.clone(),
            target: crate::domain::scheduling::NetfactCollectionTarget::Device {
                connection_name: binding.connection_name.clone(),
                kind: binding.kind.clone(),
            },
        },
    )
    .await?;
    tx.commit().await?;
    Ok(binding)
}

pub async fn disable_binding(sink_id: &str, connection_name: &str, kind: &str) -> Result<bool> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query("UPDATE netfact_bindings SET enabled=0,config_json=json_set(config_json,'$.enabled',json('false')) WHERE sink_id=? AND connection_name=? AND kind=?")
        .bind(sink_id).bind(connection_name).bind(kind).execute(&mut *tx).await?;
    let owner = super::schedule_store::binding_owner(sink_id, connection_name, kind);
    sqlx::query("UPDATE schedules SET enabled=0,next_run_at_ms=NULL WHERE owner_key=?")
        .bind(&owner)
        .execute(&mut *tx)
        .await?;
    if let Some(id) = sqlx::query_scalar::<_, String>("SELECT id FROM schedules WHERE owner_key=?")
        .bind(owner)
        .fetch_optional(&mut *tx)
        .await?
    {
        super::schedule_store::cancel_queued(&mut tx, &id).await?;
    }
    tx.commit().await?;
    Ok(result.rows_affected() == 1)
}

#[cfg(test)]
/// Apply an in-memory fixture atomically for delivery store tests.
/// Production destinations come from startup arguments; bindings use shared management services.
pub async fn apply_test_fixture(config: &TestFixture) -> Result<()> {
    config.validate()?;
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE netfact_bindings SET enabled=0")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE netfact_sinks SET enabled=0")
        .execute(&mut *tx)
        .await?;
    for value in &config.sinks {
        if let Some(old) =
            sqlx::query_scalar::<_, String>("SELECT config_json FROM netfact_sinks WHERE id=?")
                .bind(&value.id)
                .fetch_optional(&mut *tx)
                .await?
        {
            let old: Sink = serde_json::from_str(&old)?;
            if !value.same_destination(&old) {
                bail!("netfact sink destination is pinned; use a new sink ID");
            }
        }
        sqlx::query("INSERT INTO netfact_sinks(id,config_json,enabled,registration_id) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET config_json=excluded.config_json, enabled=excluded.enabled, retry_at_ms=0")
            .bind(&value.id).bind(serde_json::to_string(value)?).bind(value.enabled).bind(request_id()).execute(&mut *tx).await?;
    }
    for value in &config.bindings {
        sqlx::query("INSERT OR IGNORE INTO connections(name,host,device_profile,created_at_ms,updated_at_ms) VALUES(?,'192.0.2.1','cisco_ios',1,1)")
            .bind(&value.connection_name).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO netfact_bindings(sink_id,connection_name,kind,config_json,enabled) VALUES(?,?,?,?,?) ON CONFLICT(sink_id,connection_name,kind) DO UPDATE SET config_json=excluded.config_json, enabled=excluded.enabled")
            .bind(&value.sink_id).bind(&value.connection_name).bind(&value.kind).bind(serde_json::to_string(value)?).bind(value.enabled).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn prepare_capture(connection: &str, kind: &str) -> Result<Vec<PreparedDelivery>> {
    let mut tx = db::pool().begin().await?;
    super::netfact_rule_store::resolve(&mut tx, connection, kind).await
}

#[cfg(any(feature = "server", test))]
pub async fn scheduled_delivery(
    run_id: &str,
    connection: &str,
    kind: &str,
    sink_id: &str,
) -> Result<Option<QueuedDelivery>> {
    let id = sqlx::query_scalar("SELECT delivery_id FROM netfact_scheduled_deliveries WHERE run_id=? AND connection_name=? AND kind=? AND sink_id=?")
        .bind(run_id).bind(connection).bind(kind).bind(sink_id).fetch_optional(db::pool()).await?;
    Ok(id.map(|id| QueuedDelivery {
        id,
        sink_id: sink_id.to_owned(),
    }))
}

pub async fn enqueue_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    input: &NewDeviceConfigSnapshot<'_>,
    snapshot_id: &str,
    prepared: &[PreparedDelivery],
    normalized: &[normalization::Normalized],
) -> Result<Vec<QueuedDelivery>> {
    enqueue_capture_in_transaction(
        tx,
        &CaptureInput {
            schedule_run_id: input.schedule_run_id,
            connection_name: input.connection_name,
            host: input.host,
            profile: input.profile,
            kind: input.kind,
            command: input.command,
            content: input.content,
            fetched_at_ms: input.fetched_at_ms,
            task_id: input.task_id,
        },
        snapshot_id,
        prepared,
        normalized,
    )
    .await
}

pub async fn enqueue_capture_in_transaction(
    tx: &mut Transaction<'_, Sqlite>,
    input: &CaptureInput<'_>,
    capture_id: &str,
    prepared: &[PreparedDelivery],
    normalized: &[normalization::Normalized],
) -> Result<Vec<QueuedDelivery>> {
    let snapshot_id = capture_id;
    if prepared.len() != normalized.len() {
        bail!("missing normalized delivery payload");
    }
    if !prepared.is_empty()
        && super::netfact_rule_store::resolve(tx, input.connection_name, input.kind).await?
            != prepared
    {
        bail!("netfact binding or inventory changed during collection; collect a fresh baseline");
    }
    let mut queued = Vec::new();
    for (route, normalized) in prepared.iter().zip(normalized) {
        let binding = &route.binding;
        let expected_command = if binding.is_dataset() {
            let platform = crate::config::show_catalog::platform_for_show(input.profile);
            let custom = super::custom_show_object_store::load_enabled_with(
                &mut **tx,
                input.profile,
                input.kind,
            )
            .await?;
            crate::config::show_catalog::resolve_with_override(
                input.kind,
                platform.as_deref(),
                input.profile,
                custom,
            )?
            .command
        } else {
            let custom =
                super::config_command_store::load_with(&mut **tx, input.profile, input.kind)
                    .await?;
            config_catalog::resolve_with_override(input.profile, input.kind, custom)?.command
        };
        if expected_command != input.command {
            bail!(
                "configuration command does not match the current rauto command catalog for profile '{}' and kind '{}'",
                input.profile,
                input.kind
            );
        }
        Binding::validate_capture(input.content)?;
        if binding.is_dataset() && normalized.extensions.is_some() {
            bail!("operational datasets cannot contain configuration extensions");
        }
        let row = sqlx::query("SELECT config_json FROM netfact_sinks WHERE id=? AND enabled=1")
            .bind(&binding.sink_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| anyhow::anyhow!("netfact binding changed during collection"))?;
        let config: Sink = serde_json::from_str(&row.get::<String, _>("config_json"))?;
        let capture = Capture {
            binding: binding.clone(),
            source_session_id: route.session_id.clone(),
            name: input.connection_name.into(),
            host: input.host.into(),
            profile: input.profile.into(),
            command: input.command.into(),
            observed_at_ms: input.fetched_at_ms,
            task_id: input.task_id.map(str::to_owned),
            content: input.content.into(),
            normalized: Some(normalized.clone()),
        };
        let capture = serde_json::to_string(&capture)?;
        // Reserve both the raw capture and the immutable encoded report before accepting the collection.
        let accounted = i64::try_from(capture.len())?
            .checked_mul(2)
            .and_then(|size| size.checked_add(4096))
            .ok_or_else(|| anyhow::anyhow!("capture size exceeds accounting range"))?;
        let row = sqlx::query("SELECT count(*) AS n,coalesce(sum(accounted_bytes),0) AS bytes FROM netfact_outbox WHERE sink_id=? AND status IN ('captured','ready','accepted','blocked')")
            .bind(&binding.sink_id).fetch_one(&mut **tx).await?;
        if row.get::<i64, _>("n") >= i64::from(config.max_pending_reports)
            || row.get::<i64, _>("bytes").saturating_add(accounted)
                > i64::try_from(config.max_pending_bytes)?
        {
            bail!("netfact Outbox quota exceeded; collection was not durably queued");
        }
        let id = sqlx::query("INSERT INTO netfact_outbox(sink_id,device_id,snapshot_id,capture_json,source_session_id,status,accounted_bytes,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,'captured',?,?,?)")
            .bind(&binding.sink_id).bind(&binding.device_id).bind(snapshot_id).bind(capture).bind(&route.session_id).bind(accounted).bind(now()).bind(now())
            .execute(&mut **tx).await?.last_insert_rowid();
        if let Some(run_id) = input.schedule_run_id {
            let result = sqlx::query("INSERT INTO netfact_scheduled_deliveries(run_id,connection_name,kind,sink_id,delivery_id) VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING")
                .bind(run_id).bind(input.connection_name).bind(input.kind).bind(&binding.sink_id).bind(id)
                .execute(&mut **tx).await?;
            if result.rows_affected() != 1 {
                bail!("scheduled collection already queued for this target");
            }
        }
        queued.push(QueuedDelivery {
            id,
            sink_id: binding.sink_id.clone(),
        });
    }
    Ok(queued)
}

#[cfg(any(feature = "server", test))]
pub async fn save_session(
    id: &str,
    registration_id: &str,
    agent_id: &str,
    session_id: &str,
    bytes: &[u8],
) -> Result<()> {
    let result = sqlx::query("UPDATE netfact_sinks SET session_id=?,session_bytes=?,agent_id=?,reason=NULL,retry_at_ms=0 WHERE id=? AND registration_id=? AND (agent_id IS NULL OR agent_id=?)")
        .bind(session_id).bind(bytes).bind(agent_id).bind(id).bind(registration_id).bind(agent_id).execute(db::pool()).await?;
    if result.rows_affected() != 1 {
        bail!("netfact Agent identity or session registration changed");
    }
    Ok(())
}

#[cfg(any(feature = "server", test))]
pub async fn reset_session(id: &str) -> Result<()> {
    // Preserve the pinned Agent identity and immutable reports across re-registration.
    sqlx::query("UPDATE netfact_sinks SET registration_id=?,session_id=NULL,session_bytes=NULL,retry_at_ms=0,reason='NEED_BASELINE' WHERE id=?")
        .bind(request_id()).bind(id).execute(db::pool()).await?;
    Ok(())
}

#[cfg(feature = "server")]
pub async fn sink_error(id: &str, reason: &str, retry_ms: i64) -> Result<()> {
    sqlx::query("UPDATE netfact_sinks SET reason=?,retry_at_ms=? WHERE id=?")
        .bind(reason)
        .bind(now() + retry_ms)
        .bind(id)
        .execute(db::pool())
        .await?;
    Ok(())
}

fn delivery(row: &sqlx::sqlite::SqliteRow) -> Result<Delivery> {
    Ok(Delivery {
        id: row.try_get("id")?,
        sink_id: row.try_get("sink_id")?,
        device_id: row.try_get("device_id")?,
        snapshot_id: row.try_get("snapshot_id")?,
        report_id: row.try_get("report_id")?,
        sequence: row.try_get("sequence")?,
        receipt_id: row.try_get("receipt_id")?,
        state: DeliveryState::parse(row.try_get("status")?)?,
        attempts: row.try_get("attempts")?,
        reason: row.try_get("reason")?,
        state_seq: row
            .try_get::<Option<String>, _>("state_seq")?
            .map(|v| v.parse())
            .transpose()?,
        disposition: row.try_get("disposition")?,
        created_at_ms: row.try_get("created_at_ms")?,
        updated_at_ms: row.try_get("updated_at_ms")?,
    })
}

fn corrupt_field(error: &anyhow::Error) -> bool {
    error.is::<std::num::ParseIntError>()
        || matches!(
            error.downcast_ref::<sqlx::Error>(),
            Some(sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_))
        )
}

fn display_delivery(row: &sqlx::sqlite::SqliteRow) -> Result<Delivery> {
    match delivery(row) {
        Err(error) if corrupt_field(&error) => Ok(Delivery {
            id: row.try_get("id")?,
            sink_id: row.try_get("sink_id")?,
            state: DeliveryState::parse(row.try_get("status")?)?,
            reason: Some(
                if row.try_get::<&str, _>("reason").ok() == Some("OPERATOR_DISCARDED") {
                    "OPERATOR_DISCARDED"
                } else {
                    "LOCAL_METADATA_CORRUPTED"
                }
                .into(),
            ),
            device_id: row.try_get("device_id").unwrap_or_default(),
            snapshot_id: row.try_get("snapshot_id").unwrap_or_default(),
            report_id: row.try_get("report_id").unwrap_or_default(),
            receipt_id: row.try_get("receipt_id").unwrap_or_default(),
            sequence: row.try_get("sequence").unwrap_or_default(),
            attempts: row.try_get("attempts").unwrap_or_default(),
            created_at_ms: row.try_get("created_at_ms").unwrap_or_default(),
            updated_at_ms: row.try_get("updated_at_ms").unwrap_or_default(),
            state_seq: row
                .try_get::<&str, _>("state_seq")
                .ok()
                .and_then(|value| value.parse().ok()),
            disposition: row.try_get("disposition").unwrap_or_default(),
        }),
        result => result,
    }
}

#[cfg(any(feature = "server", test))]
fn decode_pending(row: &sqlx::sqlite::SqliteRow) -> Result<Pending> {
    let delivery = delivery(row)?;
    let capture = if delivery.state == DeliveryState::Captured {
        row.try_get::<Option<&str>, _>("capture_json")?
            .map(serde_json::from_str)
            .transpose()?
    } else {
        None
    };
    Ok(Pending {
        delivery,
        capture,
        bytes: row.try_get("report_bytes")?,
        digest: row.try_get("report_digest")?,
        #[cfg(feature = "server")]
        source_session_id: row.try_get("source_session_id")?,
    })
}

#[cfg(any(feature = "server", test))]
pub async fn pending(sink_id: &str) -> Result<Vec<Pending>> {
    // Select metadata first so a backlog of large reports is never loaded in full.
    let candidates: Vec<(i64, i64)> = sqlx::query_as("SELECT id,coalesce(length(CAST(capture_json AS BLOB)),0)+coalesce(length(report_bytes),0) FROM netfact_outbox WHERE sink_id=? AND status IN ('captured','ready','accepted') AND retry_at_ms<=? ORDER BY id LIMIT 32")
        .bind(sink_id).bind(now()).fetch_all(db::pool()).await?;
    let mut rows = Vec::new();
    let mut bytes = 0_i64;
    for (id, size) in candidates {
        if !rows.is_empty() && bytes.saturating_add(size) > 8 * 1024 * 1024 {
            break;
        }
        if let Some(row) = sqlx::query(
            "SELECT * FROM netfact_outbox WHERE id=? AND status IN ('captured','ready','accepted')",
        )
        .bind(id)
        .fetch_optional(db::pool())
        .await?
        {
            bytes = bytes.saturating_add(size);
            let reason = match decode_pending(&row) {
                Ok(pending)
                    if pending.delivery.state == DeliveryState::Captured
                        && pending.capture.is_none() =>
                {
                    "LOCAL_CAPTURE_CORRUPTED"
                }
                Ok(pending) => {
                    rows.push(pending);
                    continue;
                }
                Err(error) if error.is::<serde_json::Error>() => "LOCAL_CAPTURE_CORRUPTED",
                Err(error) if corrupt_field(&error) => "LOCAL_METADATA_CORRUPTED",
                Err(error) => return Err(error),
            };
            finish(id, DeliveryState::Blocked, Some(reason), None, None).await?;
        }
    }
    Ok(rows)
}

#[cfg(any(feature = "server", test))]
pub async fn freeze_report(
    id: i64,
    session_id: &str,
    build: impl FnOnce(String, u64) -> Result<Vec<u8>>,
) -> Result<()> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT sink_id,device_id,source_session_id,status FROM netfact_outbox WHERE id=?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if row.get::<String, _>("status") != "captured" {
        return Ok(());
    }
    if row.get::<String, _>("source_session_id") != session_id {
        bail!("report source session changed");
    }
    let sink_id: String = row.get("sink_id");
    let device_id: String = row.get("device_id");
    let previous = sqlx::query_scalar::<_, i64>(
        "SELECT sequence FROM netfact_sequences WHERE sink_id=? AND session_id=? AND device_id=?",
    )
    .bind(&sink_id)
    .bind(session_id)
    .bind(&device_id)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or(0);
    let sequence = previous
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("configuration sequence exhausted"))?;
    let report_id = request_id();
    let bytes = build(report_id.clone(), u64::try_from(sequence)?)?;
    let digest = netfact_protocol::report_digest(&bytes);
    sqlx::query("INSERT INTO netfact_sequences(sink_id,session_id,device_id,sequence) VALUES(?,?,?,?) ON CONFLICT(sink_id,session_id,device_id) DO UPDATE SET sequence=excluded.sequence")
        .bind(&sink_id).bind(session_id).bind(device_id).bind(sequence).execute(&mut *tx).await?;
    sqlx::query("UPDATE netfact_outbox SET report_id=?,sequence=?,report_bytes=?,report_digest=?,status='ready',updated_at_ms=? WHERE id=?")
        .bind(report_id).bind(sequence).bind(bytes).bind(digest).bind(now()).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(feature = "server")]
pub async fn attempted(id: i64) -> Result<()> {
    sqlx::query("UPDATE netfact_outbox SET attempts=attempts+1,updated_at_ms=? WHERE id=? AND status='ready'")
        .bind(now()).bind(id).execute(db::pool()).await?;
    Ok(())
}

#[cfg(any(feature = "server", test))]
pub async fn accepted(id: i64, receipt_id: &str) -> Result<()> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE netfact_sinks SET last_ack_at_ms=?,reason=NULL WHERE id=(SELECT sink_id FROM netfact_outbox WHERE id=?)")
        .bind(now()).bind(id).execute(&mut *tx).await?;
    sqlx::query("UPDATE netfact_outbox SET receipt_id=?,status='accepted',capture_json=NULL,report_bytes=NULL,accounted_bytes=0,reason=NULL,updated_at_ms=? WHERE id=? AND status='ready'")
        .bind(receipt_id).bind(now()).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(feature = "server")]
pub async fn poll_later(id: i64) -> Result<()> {
    sqlx::query("UPDATE netfact_outbox SET retry_at_ms=?,reason=NULL WHERE id=?")
        .bind(now() + 1000)
        .bind(id)
        .execute(db::pool())
        .await?;
    Ok(())
}

#[cfg(feature = "server")]
pub async fn defer_receipt(id: i64, reason: &'static str) -> Result<()> {
    let timestamp = now();
    sqlx::query("UPDATE netfact_outbox SET reason=?, updated_at_ms=?, retry_at_ms=? +
        CASE WHEN reason IS NULL THEN 1000 ELSE min(60000,max(1000,2*(retry_at_ms-updated_at_ms))) END
        WHERE id=? AND status='accepted'")
        .bind(reason).bind(timestamp).bind(timestamp).bind(id).execute(db::pool()).await?;
    Ok(())
}

pub(crate) async fn recover_delivery(
    sink_id: &str,
    delivery_id: i64,
    action: DeliveryRecoveryAction<'_>,
) -> Result<Option<Delivery>> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let (operation, reason) = match action {
        DeliveryRecoveryAction::Retry => ("retry", None),
        DeliveryRecoveryAction::Discard(reason) => ("discard", Some(reason)),
    };
    let timestamp = now();
    let audit = sqlx::query("INSERT INTO netfact_delivery_recoveries(sink_id,delivery_id,action,blocked_reason,operator_reason,created_at_ms) SELECT sink_id,id,?,reason,?,? FROM netfact_outbox WHERE id=? AND sink_id=? AND status='blocked' AND EXISTS(SELECT 1 FROM netfact_sinks WHERE id=? AND enabled=1)")
        .bind(operation).bind(reason).bind(timestamp).bind(delivery_id).bind(sink_id).bind(sink_id)
        .execute(&mut *tx).await?;
    if audit.rows_affected() == 0 {
        return Ok(None);
    }
    let discard = reason.is_some();
    let row = sqlx::query("UPDATE netfact_outbox SET status=CASE WHEN ? THEN 'rejected' WHEN receipt_id IS NOT NULL THEN 'accepted' WHEN report_bytes IS NULL THEN 'captured' ELSE 'ready' END, reason=?,retry_at_ms=0,updated_at_ms=?,capture_json=CASE WHEN ? THEN NULL ELSE capture_json END,report_bytes=CASE WHEN ? THEN NULL ELSE report_bytes END,accounted_bytes=CASE WHEN ? THEN 0 ELSE accounted_bytes END WHERE id=? AND sink_id=? AND status='blocked' RETURNING id,sink_id,device_id,snapshot_id,report_id,sequence,receipt_id,status,attempts,reason,state_seq,disposition,created_at_ms,updated_at_ms")
        .bind(discard).bind(reason.map(|_| "OPERATOR_DISCARDED")).bind(timestamp)
        .bind(discard).bind(discard).bind(discard).bind(delivery_id).bind(sink_id)
        .fetch_one(&mut *tx).await?;
    let delivery = display_delivery(&row)?;
    tx.commit().await?;
    tracing::info!(
        delivery_id,
        sink_id,
        operation,
        "netfact delivery recovery recorded"
    );
    Ok(Some(delivery))
}

#[cfg(any(feature = "server", test))]
pub async fn finish(
    id: i64,
    state: DeliveryState,
    reason: Option<&str>,
    state_seq: Option<u64>,
    disposition: Option<&str>,
) -> Result<()> {
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let released = !matches!(state, DeliveryState::Blocked);
    sqlx::query("UPDATE netfact_outbox SET status=?,reason=?,state_seq=?,disposition=?,updated_at_ms=?,capture_json=CASE WHEN ? THEN NULL ELSE capture_json END,report_bytes=CASE WHEN ? THEN NULL ELSE report_bytes END,accounted_bytes=CASE WHEN ? THEN 0 ELSE accounted_bytes END WHERE id=? AND status IN ('captured','ready','accepted')")
        .bind(state.as_str()).bind(reason).bind(state_seq.map(|v| v.to_string())).bind(disposition).bind(now()).bind(released).bind(released).bind(released).bind(id).execute(&mut *tx).await?;
    if state == DeliveryState::Published {
        sqlx::query("UPDATE netfact_sinks SET last_published_at_ms=? WHERE id=(SELECT sink_id FROM netfact_outbox WHERE id=?)")
            .bind(now()).bind(id).execute(&mut *tx).await?;
    }
    // Terminal diagnostics are bounded; blocked/unacknowledged reports are never evicted.
    sqlx::query("DELETE FROM netfact_outbox WHERE id IN (SELECT id FROM netfact_outbox WHERE status IN ('published','quarantined','failed','rejected') AND sink_id=(SELECT sink_id FROM netfact_outbox WHERE id=?) ORDER BY id DESC LIMIT -1 OFFSET 1000)")
        .bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    tracing::info!(
        delivery_id = id,
        state = state.as_str(),
        reason,
        state_seq,
        disposition,
        "netfact delivery state recorded"
    );
    Ok(())
}

#[cfg(test)]
pub async fn list_deliveries(sink_id: Option<&str>, limit: u32) -> Result<Vec<Delivery>> {
    recent_deliveries(sink_id, limit, false).await
}

pub async fn recent_deliveries(
    sink_id: Option<&str>,
    limit: u32,
    blocked_only: bool,
) -> Result<Vec<Delivery>> {
    sqlx::query("SELECT id,sink_id,device_id,snapshot_id,report_id,sequence,receipt_id,status,attempts,reason,state_seq,disposition,created_at_ms,updated_at_ms FROM netfact_outbox WHERE (? IS NULL OR sink_id=?) AND (NOT ? OR status='blocked') ORDER BY id DESC LIMIT ?")
        .bind(sink_id).bind(sink_id).bind(blocked_only).bind(limit.clamp(1,500)).fetch_all(db::pool()).await?.iter().map(display_delivery).collect()
}

pub async fn statuses() -> Result<Vec<SinkStatus>> {
    let rows = sqlx::query("SELECT s.id,s.session_id,s.agent_id,s.reason,s.last_ack_at_ms,s.last_published_at_ms,count(o.id) AS pending_reports,coalesce(sum(o.accounted_bytes),0) AS pending_bytes,min(CASE WHEN typeof(o.created_at_ms)='integer' THEN o.created_at_ms END) AS oldest_pending_at_ms FROM netfact_sinks s LEFT JOIN netfact_outbox o ON o.sink_id=s.id AND o.status IN ('captured','ready','accepted','blocked') GROUP BY s.id ORDER BY s.id")
        .fetch_all(db::pool()).await?;
    rows.iter()
        .map(|row| {
            Ok(SinkStatus {
                sink_id: row.try_get("id")?,
                session_id: row.try_get("session_id")?,
                agent_id: row.try_get("agent_id")?,
                pending_reports: row.try_get("pending_reports")?,
                pending_bytes: row.try_get("pending_bytes")?,
                oldest_pending_at_ms: row.try_get("oldest_pending_at_ms")?,
                last_ack_at_ms: row.try_get("last_ack_at_ms")?,
                last_published_at_ms: row.try_get("last_published_at_ms")?,
                reason: row.try_get("reason")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::db::device_config_store;

    fn config() -> Sink {
        Sink {
            id: "primary".into(),
            endpoint: "http://127.0.0.1:50051".into(),
            space_id: "east".into(),
            auth: Some(Authentication::None {
                agent_id: "agent".into(),
            }),
            ca_file: None,
            server_name: None,
            allow_insecure: true,
            create_space: false,
            enabled: true,
            max_pending_reports: 1,
            max_pending_bytes: 4 * 1024 * 1024,
        }
    }
    fn binding() -> Binding {
        Binding {
            timer_id: None,
            sink_id: "primary".into(),
            connection_name: "edge".into(),
            device_id: "device-1".into(),
            connection_id: "connection-1".into(),
            format: "cisco-ios-running-config".into(),
            kind: "running".into(),
            enabled: true,
        }
    }
    fn capture(content: &str) -> NewDeviceConfigSnapshot<'_> {
        NewDeviceConfigSnapshot {
            schedule_run_id: None,
            connection_name: "edge",
            host: "192.0.2.1",
            profile: "cisco_ios",
            kind: "running",
            command: "show running-config",
            source: "manual",
            task_id: Some("task-1"),
            fetched_at_ms: now(),
            content,
            sha256: "hash",
        }
    }
    async fn setup(label: &str) -> (db::TestDbPathGuard, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "rauto-netfact-{label}-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        apply_test_fixture(&TestFixture {
            sinks: vec![config()],
            bindings: vec![binding()],
        })
        .await
        .unwrap();
        let r = sink("primary").await.unwrap();
        save_session(
            "primary",
            &r.registration_id,
            "agent",
            "session",
            b"session",
        )
        .await
        .unwrap();
        (guard, path)
    }
    async fn cleanup(guard: db::TestDbPathGuard, path: std::path::PathBuf) {
        db::close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn inactive_sink_runs_wait_for_reactivation_without_consuming_claim_slots() {
        use super::super::{schedule_store, timer_store};
        let (guard, path) = setup("inactive-sink").await;
        let timer = timer_store::create(crate::domain::scheduling::TimerDefinition {
            name: "collect".into(),
            cron_expression: "* * * * *".into(),
            timezone: "UTC".into(),
            enabled: true,
        })
        .await
        .unwrap();
        let mut selected = binding();
        selected.timer_id = Some(timer.id.clone());
        upsert_binding(selected).await.unwrap();
        let due = now();
        sqlx::query("UPDATE schedules SET next_run_at_ms=? WHERE owner_key IS NOT NULL")
            .bind(due)
            .execute(db::pool())
            .await
            .unwrap();
        assert_eq!(schedule_store::enqueue_due_runs(due, 1).await.unwrap(), 1);
        let original: String = sqlx::query_scalar("SELECT id FROM schedule_runs")
            .fetch_one(db::pool())
            .await
            .unwrap();
        let other = Sink {
            id: "other".into(),
            ..config()
        };
        initialize_sink(&other).await.unwrap();
        let ordinary = schedule_store::create_schedule(
            serde_json::from_value(serde_json::json!({
                "name":"ordinary", "timer_id":timer.id,
                "action":{"type":"orchestrate","template_name":"backup"}
            }))
            .unwrap(),
        )
        .await
        .unwrap();
        let manual = schedule_store::enqueue_manual_run(&ordinary.id)
            .await
            .unwrap()
            .unwrap();
        let claimed = schedule_store::claim_pending_runs("other", due, 1)
            .await
            .unwrap();
        assert_eq!(claimed[0].run.id, manual.id);
        schedule_store::finish_run(
            &manual.id,
            "other",
            crate::domain::scheduling::ScheduleRunStatus::Success,
            None,
        )
        .await
        .unwrap();
        assert!(
            schedule_store::claim_pending_runs("other", due, 1)
                .await
                .unwrap()
                .is_empty()
        );
        initialize_sink(&config()).await.unwrap();
        let claimed = schedule_store::claim_pending_runs("first", due, 1)
            .await
            .unwrap();
        assert_eq!(claimed[0].run.id, original);
        disable_all_sinks().await.unwrap();
        let expired = due + 4_000_000;
        assert!(
            schedule_store::claim_pending_runs("none", expired, 1)
                .await
                .unwrap()
                .is_empty()
        );
        initialize_sink(&config()).await.unwrap();
        let recovered = schedule_store::claim_pending_runs("second", expired, 1)
            .await
            .unwrap();
        assert_eq!(recovered[0].run.id, original);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn binding_timer_changes_rollback_invalid_ids_and_release_deleted_references() {
        use super::super::{schedule_store, timer_store};
        let (guard, path) = setup("timer-binding").await;
        let timer = timer_store::create(crate::domain::scheduling::TimerDefinition {
            name: "collect".into(),
            cron_expression: "* * * * *".into(),
            timezone: "UTC".into(),
            enabled: true,
        })
        .await
        .unwrap();
        let mut selected = binding();
        selected.timer_id = Some(timer.id.clone());
        upsert_binding(selected.clone()).await.unwrap();
        assert_eq!(
            timer_store::get(&timer.id)
                .await
                .unwrap()
                .unwrap()
                .reference_count,
            1
        );
        let id: String = sqlx::query_scalar("SELECT id FROM schedules WHERE timer_id=?")
            .bind(&timer.id)
            .fetch_one(db::pool())
            .await
            .unwrap();
        let mut invalid = selected.clone();
        invalid.timer_id = Some("missing".into());
        assert!(upsert_binding(invalid).await.is_err());
        assert_eq!(list_bindings(None).await.unwrap()[0], selected);
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query("UPDATE schedules SET next_run_at_ms=? WHERE id=?")
            .bind(now - 1000)
            .bind(&id)
            .execute(db::pool())
            .await
            .unwrap();
        assert_eq!(schedule_store::enqueue_due_runs(now, 10).await.unwrap(), 1);
        disable_binding("primary", "edge", "running").await.unwrap();
        assert!(
            schedule_store::claim_pending_runs("worker", now, 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            schedule_store::get_schedule(&id)
                .await
                .unwrap()
                .unwrap()
                .next_run_at
                .is_none()
        );
        upsert_binding(selected.clone()).await.unwrap();
        assert!(
            schedule_store::get_schedule(&id)
                .await
                .unwrap()
                .unwrap()
                .next_run_at
                .is_some()
        );
        // Removing a device stops automatic collection while preserving binding and delivery evidence.
        sqlx::query("DELETE FROM connections WHERE name='edge'")
            .execute(db::pool())
            .await
            .unwrap();
        assert_eq!(
            timer_store::get(&timer.id)
                .await
                .unwrap()
                .unwrap()
                .reference_count,
            0
        );
        assert!(timer_store::delete(&timer.id).await.unwrap());
        assert!(schedule_store::get_schedule(&id).await.unwrap().is_some());
        cleanup(guard, path).await;
    }

    async fn reserve_all_but_one_connection() -> Vec<sqlx::pool::PoolConnection<Sqlite>> {
        let mut held = Vec::new();
        for _ in 1..db::pool().options().get_max_connections() {
            held.push(db::pool().acquire().await.unwrap());
        }
        held
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn independent_collection_bindings_queue_frozen_data_and_reject_stale_capture() {
        use super::super::netfact_normalizer_store as normalizers;
        use crate::domain::netfact::normalization::{Normalizer, NormalizerBinding};
        let (guard, path) = setup("collection-items").await;
        normalizers::register(Normalizer {
            dataset_id: Some("routing.ipv4".into()),
            id: "test.routes".into(),
            version: "1".into(),
            textfsm: None,
            script: "fn normalize(input) { #{data: input.rows} }".into(),
            complete: true,
        })
        .await
        .unwrap();
        normalizers::bind(NormalizerBinding {
            profile: "cisco_ios".into(),
            format: "test-route-json".into(),
            normalizer_id: "test.routes".into(),
            version: "1".into(),
        })
        .await
        .unwrap();
        let mut route = binding();
        route.kind = "route".into();
        route.format = "test-route-json".into();
        upsert_binding(route.clone()).await.unwrap();
        assert_eq!(list_bindings(None).await.unwrap().len(), 2);
        let mut duplicate = route.clone();
        duplicate.kind = "other-routes".into();
        assert!(upsert_binding(duplicate).await.is_err());
        let platform = crate::config::show_catalog::platform_for_show("cisco_ios");
        let command = crate::config::show_catalog::resolve_show_command(
            "route",
            platform.as_deref(),
            "cisco_ios",
        )
        .unwrap()
        .command;
        let prepared = prepare_capture("edge", "route").await.unwrap();
        let mut input = crate::domain::netfact::CaptureInput {
            schedule_run_id: None,
            connection_name: "edge",
            host: "192.0.2.1",
            profile: "cisco_ios",
            kind: "route",
            command: &command,
            content: r#"{"path":{"prefix":"0.0.0.0/0"}}"#,
            fetched_at_ms: now(),
            task_id: None,
        };
        let custom = "show ip route detail";
        super::super::custom_show_object_store::upsert(
            "cisco_ios",
            "route",
            custom,
            None,
            None,
            None,
            true,
        )
        .unwrap();
        let held = reserve_all_but_one_connection().await;
        let stale = crate::application::netfact::collect::finish(&input, &prepared)
            .await
            .unwrap_err();
        assert!(stale.to_string().contains("command does not match"));
        input.command = custom;
        let queued = crate::application::netfact::collect::finish(&input, &prepared)
            .await
            .unwrap();
        drop(held);
        assert_eq!(queued.len(), 1);
        let pending = pending("primary").await.unwrap().remove(0);
        assert_eq!(
            pending
                .capture
                .as_ref()
                .unwrap()
                .normalized
                .as_ref()
                .unwrap()
                .dataset_id
                .as_deref(),
            Some("routing.ipv4")
        );
        assert_eq!(
            pending.capture.unwrap().normalized.unwrap().data["path"]["prefix"],
            "0.0.0.0/0"
        );
        // Rebinding the format cannot redirect an already queued capture.
        let mut changed = normalizers::get("test.routes", "1").await.unwrap().unwrap();
        changed.version = "2".into();
        changed.dataset_id = Some("routing.revised".into());
        normalizers::register(changed).await.unwrap();
        normalizers::bind(NormalizerBinding {
            profile: "cisco_ios".into(),
            format: "test-route-json".into(),
            normalizer_id: "test.routes".into(),
            version: "2".into(),
        })
        .await
        .unwrap();
        assert_eq!(
            super::pending("primary").await.unwrap()[0]
                .capture
                .as_ref()
                .unwrap()
                .normalized
                .as_ref()
                .unwrap()
                .dataset_id
                .as_deref(),
            Some("routing.ipv4")
        );
        assert!(
            crate::application::netfact::collect::finish(&input, &prepared)
                .await
                .is_err()
        );
        disable_binding("primary", "edge", "route").await.unwrap();
        assert!(
            crate::application::netfact::collect::finish(&input, &prepared)
                .await
                .is_err()
        );
        assert_eq!(super::pending("primary").await.unwrap().len(), 1);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn startup_sink_is_the_only_active_destination() {
        let path = std::env::temp_dir().join(format!(
            "rauto-netfact-startup-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        initialize_sink(&config()).await.unwrap();
        assert_eq!(list_sinks().await.unwrap().len(), 1);
        disable_all_sinks().await.unwrap();
        assert!(list_sinks().await.unwrap().is_empty());
        initialize_sink(&config()).await.unwrap();
        let mut changed = config();
        changed.endpoint = "http://127.0.0.2:50051".into();
        assert!(initialize_sink(&changed).await.is_err());
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn startup_preserves_queue_and_session_except_when_authentication_changes() {
        let (guard, path) = setup("startup-recovery").await;
        let mut previous = config();
        previous.allow_insecure = false;
        initialize_sink(&previous).await.unwrap();
        let routes = prepare_capture("edge", "running").await.unwrap();
        let saved = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend\n"),
            &routes,
        )
        .await
        .unwrap();
        freeze_report(saved.1[0].id, "session", |_, _| Ok(b"immutable".to_vec()))
            .await
            .unwrap();
        let before = sink("primary").await.unwrap();
        let queued = pending("primary").await.unwrap().remove(0);
        db::close_test_db(&path).await;
        db::init().await.unwrap();
        initialize_sink(&config()).await.unwrap();
        let restarted = sink("primary").await.unwrap();
        assert!(restarted.config.allow_insecure);
        assert_eq!(restarted.registration_id, before.registration_id);
        assert_eq!(restarted.session_id, before.session_id);
        assert_eq!(restarted.agent_id, before.agent_id);

        let mut settings = config();
        settings.max_pending_reports = 2;
        settings.create_space = true;
        initialize_sink(&settings).await.unwrap();
        let updated = sink("primary").await.unwrap();
        assert!(updated.config.create_space);
        assert_eq!(updated.registration_id, before.registration_id);
        assert_eq!(updated.session_id, before.session_id);
        settings.auth = Some(Authentication::Password {
            username: "another-agent".into(),
            password_env: "NETFACT_PASSWORD".into(),
        });
        initialize_sink(&settings).await.unwrap();
        let renewed = sink("primary").await.unwrap();
        assert_ne!(renewed.registration_id, before.registration_id);
        assert!(renewed.session_id.is_none());
        assert!(renewed.agent_id.is_none());
        let after = pending("primary").await.unwrap().remove(0);
        assert_eq!(after.bytes, queued.bytes);
        assert_eq!(after.delivery.report_id, queued.delivery.report_id);
        assert_eq!(after.digest, queued.digest);
        assert_eq!(list_bindings(None).await.unwrap().len(), 1);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn normalized_payload_is_pinned_at_capture_and_script_failure_rolls_back_history() {
        use super::super::netfact_normalizer_store as normalizers;
        let (guard, path) = setup("normalizer-atomic").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        device_config_store::save_snapshot_with_delivery(capture("hostname edge\nend\n"), &routes)
            .await
            .unwrap();
        let queued = pending("primary").await.unwrap().remove(0).capture.unwrap();
        assert_eq!(
            queued.normalized.as_ref().unwrap().provenance.parser_id,
            "builtin.cisco-ios"
        );
        let broken = normalization::Normalizer {
            dataset_id: None,
            id: "test.failure".into(),
            version: "1".into(),
            textfsm: Some("Value LINE (.+)\n\nStart\n  ^${LINE}$$ -> Record\n".into()),
            script: "fn normalize(input) { throw \"secret device data\"; }".into(),
            complete: true,
        };
        normalizers::register(broken.clone()).await.unwrap();
        normalizers::bind(normalization::NormalizerBinding {
            profile: "cisco_ios".into(),
            format: "cisco-ios-running-config".into(),
            normalizer_id: broken.id,
            version: broken.version,
        })
        .await
        .unwrap();
        let routes = prepare_capture("edge", "running").await.unwrap();
        let error = device_config_store::save_snapshot_with_delivery(
            capture("hostname changed\n"),
            &routes,
        )
        .await
        .unwrap_err();
        assert!(!error.to_string().contains("secret device data"));
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM device_config_snapshots")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            pending("primary")
                .await
                .unwrap()
                .remove(0)
                .capture
                .unwrap()
                .normalized
                .unwrap()
                .provenance
                .parser_id,
            "builtin.cisco-ios"
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn snapshot_enqueue_checks_overrides_using_only_the_writer_connection() {
        let (guard, path) = setup("single-writer").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        super::super::config_command_store::upsert("cisco_ios", "running", "show run", None)
            .unwrap();
        let held = reserve_all_but_one_connection().await;
        let error = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend\n"),
            &routes,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("command does not match"));
        let mut input = capture("hostname edge\nend\n");
        input.command = "show run";
        let (_, queued) = device_config_store::save_snapshot_with_delivery(input, &routes)
            .await
            .unwrap();
        assert_eq!(queued.len(), 1);
        drop(held);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn capture_and_outbox_commit_or_roll_back_together() {
        let (guard, path) = setup("atomic").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        let first = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend\n"),
            &routes,
        )
        .await
        .unwrap();
        assert_eq!(first.1.len(), 1);
        assert!(
            device_config_store::save_snapshot_with_delivery(
                capture("hostname changed\nend\n"),
                &routes
            )
            .await
            .is_err()
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM device_config_snapshots")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            1
        );
        assert_eq!(pending("primary").await.unwrap().len(), 1);
        let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
            .fetch_one(db::pool())
            .await
            .unwrap();
        assert_eq!(synchronous, 2);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn immutable_reports_survive_reopen_and_ack_releases_only_the_payload() {
        let (guard, path) = setup("recovery").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        let saved = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend\n"),
            &routes,
        )
        .await
        .unwrap();
        let id = saved.1[0].id;
        assert!(
            freeze_report(id, "session", |_, _| anyhow::bail!("encoding interrupted"))
                .await
                .is_err()
        );
        freeze_report(id, "session", |_, sequence| {
            assert_eq!(sequence, 1);
            Ok(b"immutable-report".to_vec())
        })
        .await
        .unwrap();
        let before = pending("primary").await.unwrap().remove(0);
        let identity = sink("primary").await.unwrap();
        db::close_test_db(&path).await;
        db::init().await.unwrap();
        apply_test_fixture(&TestFixture {
            sinks: vec![config()],
            bindings: vec![binding()],
        })
        .await
        .unwrap();
        let restarted = sink("primary").await.unwrap();
        assert_eq!(identity.registration_id, restarted.registration_id);
        assert_eq!(identity.agent_id, restarted.agent_id);
        assert_eq!(identity.session_id, restarted.session_id);
        assert_eq!(identity.session_bytes, restarted.session_bytes);
        let after = pending("primary").await.unwrap().remove(0);
        assert_eq!(before.bytes, after.bytes);
        assert_eq!(before.delivery.report_id, after.delivery.report_id);
        assert_eq!(before.digest, after.digest);
        freeze_report(id, "session", |_, _| panic!("frozen report was re-encoded"))
            .await
            .unwrap();
        device_config_store::delete_snapshot(&saved.0.id)
            .await
            .unwrap();
        assert!(pending("primary").await.unwrap()[0].bytes.is_some());
        accepted(id, "durable-receipt").await.unwrap();
        let accepted_row = pending("primary").await.unwrap().remove(0);
        assert_eq!(accepted_row.delivery.state, DeliveryState::Accepted);
        assert!(accepted_row.bytes.is_none());
        assert_eq!(
            accepted_row.delivery.receipt_id.as_deref(),
            Some("durable-receipt")
        );
        finish(
            id,
            DeliveryState::Published,
            None,
            Some(u64::MAX),
            Some("current"),
        )
        .await
        .unwrap();
        assert!(pending("primary").await.unwrap().is_empty());
        assert_eq!(
            list_deliveries(None, 10).await.unwrap()[0].state_seq,
            Some(u64::MAX)
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn destinations_and_agent_identity_are_pinned_and_stale_captures_are_rejected() {
        let (guard, path) = setup("identity").await;
        let mut changed = config();
        changed.space_id = "west".into();
        assert!(
            apply_test_fixture(&TestFixture {
                sinks: vec![changed],
                bindings: vec![binding()],
            })
            .await
            .is_err()
        );
        let routes = prepare_capture("edge", "running").await.unwrap();
        reset_session("primary").await.unwrap();
        let record = sink("primary").await.unwrap();
        assert!(
            save_session(
                "primary",
                &record.registration_id,
                "another-agent",
                "new",
                b"new"
            )
            .await
            .is_err()
        );
        assert!(
            device_config_store::save_snapshot_with_delivery(
                capture("hostname edge\nend\n"),
                &routes
            )
            .await
            .is_err()
        );
        assert!(prepare_capture("edge", "running").await.is_err());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM device_config_snapshots")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            0
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fixture_replaces_bindings_without_deleting_queued_evidence() {
        let (guard, path) = setup("startup").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        let saved = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend\n"),
            &routes,
        )
        .await
        .unwrap();
        freeze_report(saved.1[0].id, "session", |_, _| Ok(b"immutable".to_vec()))
            .await
            .unwrap();
        let before = pending("primary").await.unwrap().remove(0);
        let mut replacement = binding();
        replacement.connection_name = "new-edge".into();
        apply_test_fixture(&TestFixture {
            sinks: vec![config()],
            bindings: vec![replacement],
        })
        .await
        .unwrap();
        assert!(prepare_capture("edge", "running").await.unwrap().is_empty());
        assert_eq!(
            prepare_capture("new-edge", "running").await.unwrap().len(),
            1
        );
        apply_test_fixture(&TestFixture::default()).await.unwrap();
        assert!(
            prepare_capture("new-edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        let after = pending("primary").await.unwrap().remove(0);
        assert_eq!(before.bytes, after.bytes);
        assert_eq!(before.digest, after.digest);
        assert_eq!(before.delivery.report_id, after.delivery.report_id);
        assert!(statuses().await.unwrap()[0].pending_bytes > 0);
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn captures_without_a_trailing_sentinel_are_queued_and_invalid_payloads_are_rejected() {
        let (guard, path) = setup("coverage").await;
        let routes = prepare_capture("edge", "running").await.unwrap();
        let (_, queued) = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\ninterface GigabitEthernet0/1\n"),
            &routes,
        )
        .await
        .unwrap();
        assert_eq!(queued.len(), 1);
        for content in ["", " \n\t", "hostname edge\0"] {
            assert!(
                device_config_store::save_snapshot_with_delivery(capture(content), &routes)
                    .await
                    .is_err()
            );
        }
        assert!(Binding::validate_capture(&"x".repeat(64 * 1024 * 1024 + 1)).is_err());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM device_config_snapshots")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            1
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scheduled_snapshot_deduplication_survives_terminal_history_cleanup() {
        let (guard, path) = setup("scheduled-snapshot").await;
        sqlx::query("INSERT INTO schedules(id,name,cron_expression,timezone,action_type,action_payload_json,created_at_ms,updated_at_ms) VALUES('schedule','test','0 0 * * *','UTC','netfact_collect','{}',1,1)").execute(db::pool()).await.unwrap();
        sqlx::query("INSERT INTO schedule_runs(id,schedule_id,trigger_type,scheduled_for_ms,status,created_at_ms) VALUES('run','schedule','cron',1,'running',1)").execute(db::pool()).await.unwrap();
        let routes = prepare_capture("edge", "running").await.unwrap();
        let mut snapshot = capture("hostname edge\nend\n");
        snapshot.schedule_run_id = Some("run");
        let (_, queued) =
            device_config_store::save_snapshot_with_delivery(snapshot.clone(), &routes)
                .await
                .unwrap();
        finish(queued[0].id, DeliveryState::Published, None, None, None)
            .await
            .unwrap();
        sqlx::query("DELETE FROM netfact_outbox WHERE status='published'")
            .execute(db::pool())
            .await
            .unwrap();
        assert_eq!(
            scheduled_delivery("run", "edge", "running", "primary")
                .await
                .unwrap()
                .unwrap()
                .id,
            queued[0].id
        );
        assert!(
            device_config_store::save_snapshot_with_delivery(snapshot.clone(), &routes)
                .await
                .is_err()
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM device_config_snapshots")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            1
        );
        assert!(pending("primary").await.unwrap().is_empty());
        snapshot.schedule_run_id = None;
        device_config_store::save_snapshot_with_delivery(snapshot, &routes)
            .await
            .unwrap();
        sqlx::query("DELETE FROM schedule_runs WHERE id='run'")
            .execute(db::pool())
            .await
            .unwrap();
        assert!(
            scheduled_delivery("run", "edge", "running", "primary")
                .await
                .unwrap()
                .is_none()
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pending_payloads_are_read_with_a_byte_budget() {
        let (guard, path) = setup("pending-bytes").await;
        let mut config = sink("primary").await.unwrap().config;
        config.max_pending_reports = 100;
        config.max_pending_bytes = 64 * 1024 * 1024;
        initialize_sink(&config).await.unwrap();
        let routes = prepare_capture("edge", "running").await.unwrap();
        let content = "x".repeat(3 * 1024 * 1024 / 2);
        for _ in 0..3 {
            device_config_store::save_snapshot_with_delivery(capture(&content), &routes)
                .await
                .unwrap();
        }
        let batch = pending("primary").await.unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].capture.as_ref().unwrap().content, content);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM netfact_outbox")
                .fetch_one(db::pool())
                .await
                .unwrap(),
            3
        );
        cleanup(guard, path).await;
    }
}
