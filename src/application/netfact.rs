//! Background delivery is independent of Agent control and device execution.
pub mod bindings;
pub mod collect;
pub mod delivery;
pub mod normalizers;

use crate::application::error::ApiError;
use crate::application::state::AppState;
use crate::domain::netfact::{Capture, DeliveryState, Sink};
use crate::infrastructure::db::netfact_store::{self as store, Pending, SinkRecord};
use anyhow::Result;
use netfact_protocol::{
    Configuration,
    client::{Client, ConnectOptions, Credentials, PushStream},
    v1,
};
use prost::Message;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, Weak},
    time::Duration,
};
use tokio::sync::Mutex;
use tonic::{Code, Status};

pub async fn collection_lane(name: &str) -> Arc<Mutex<()>> {
    static LANES: OnceLock<Mutex<HashMap<String, Weak<Mutex<()>>>>> = OnceLock::new();
    let mut lanes = LANES.get_or_init(Mutex::default).lock().await;
    lanes.retain(|_, lane| lane.strong_count() > 0);
    if let Some(lane) = lanes.get(name).and_then(Weak::upgrade) {
        return lane;
    }
    let lane = Arc::new(Mutex::new(()));
    lanes.insert(name.into(), Arc::downgrade(&lane));
    lane
}

/// Start delivery using the sink selected when rauto was launched.
pub async fn start_with_sink(
    state: Arc<AppState>,
    sink: Option<Sink>,
) -> Result<tokio::task::JoinHandle<()>> {
    state.bind_netfact(sink.clone())?;
    let Some(sink) = sink else {
        store::disable_all_sinks().await?;
        return Ok(tokio::spawn(async {}));
    };
    store::initialize_sink(&sink).await?;
    for status in store::statuses().await? {
        tracing::info!(
            sink_id = status.sink_id,
            pending_reports = status.pending_reports,
            pending_bytes = status.pending_bytes,
            reason = status.reason,
            "netfact startup queue status"
        );
    }
    Ok(tokio::spawn(run_sink(state, sink)))
}

async fn run_sink(state: Arc<AppState>, sink: Sink) {
    let sink_id = sink.id.clone();
    let mut shutdown = state.subscribe_shutdown();
    let mut connection: Option<(Sink, Client, v1::OpenSessionResponse)> = None;
    let mut stream = None;
    let mut failures = 0u32;
    let mut refreshed = tokio::time::Instant::now();
    loop {
        if *shutdown.borrow() {
            break;
        }
        let mut record = match store::sink(&sink_id).await {
            Ok(r) => r,
            Err(error) => {
                tracing::warn!(
                    sink_id,
                    category = storage_category(&error),
                    "netfact local delivery state unavailable"
                );
                tokio::select! { _ = shutdown.changed() => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
                continue;
            }
        };
        // Persisted settings support recovery checks. Transport always uses
        // the destination and authentication selected at startup.
        record.config = sink.clone();
        if record.retry_at_ms <= chrono::Utc::now().timestamp_millis() {
            if refreshed.elapsed() >= Duration::from_secs(30) {
                connection = None;
                stream = None;
                refreshed = tokio::time::Instant::now();
            }
            let result = tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                result = cycle(&record, &mut connection, &mut stream) => result,
            };
            if let Err(error) = result {
                stream = None;
                connection = None;
                failures = failures.saturating_add(1);
                let reason = error
                    .metadata()
                    .get("x-netfact-reason")
                    .and_then(|s| s.to_str().ok())
                    .unwrap_or(match error.code() {
                        Code::Unauthenticated => "UNAUTHENTICATED",
                        Code::PermissionDenied => "PERMISSION_DENIED",
                        Code::Unavailable | Code::DeadlineExceeded => "UNAVAILABLE",
                        _ => "DELIVERY_ERROR",
                    });
                if reason == "SESSION_CONFLICT"
                    && let Err(error) = store::reset_session(&sink_id).await
                {
                    tracing::warn!(
                        sink_id,
                        category = storage_category(&error),
                        "netfact session reset failed"
                    );
                }
                let delay = (500_i64 * (1_i64 << failures.min(6))).min(30000)
                    + i64::from(rand::random::<u16>() % 500);
                let delay = delay.max(
                    error
                        .metadata()
                        .get("x-netfact-retry-after-ms")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(0)
                        .clamp(0, 3_600_000),
                );
                if let Err(error) = store::sink_error(&sink_id, reason, delay).await {
                    tracing::warn!(
                        sink_id,
                        category = storage_category(&error),
                        "netfact retry delay could not be saved"
                    );
                }
                tracing::warn!(sink_id, reason, retry_ms = delay, "netfact delivery paused");
            } else {
                failures = 0;
            }
        }
        tokio::select! { _ = shutdown.changed() => {}, _ = tokio::time::sleep(Duration::from_millis(250)) => {} }
    }
}

pub(crate) async fn connect_client(config: &Sink) -> Result<Client, Status> {
    let credentials = match &config.auth {
        Some(crate::domain::netfact::Authentication::None { agent_id }) => Credentials::None {
            agent_id: Some(agent_id.clone()),
        },
        Some(crate::domain::netfact::Authentication::Password {
            username,
            password_env,
        }) => {
            let password = std::env::var(password_env)
                .map_err(|_| Status::unauthenticated("netfact password environment is missing"))?;
            Credentials::Password {
                username: username.clone(),
                password,
            }
        }
        None => {
            return Err(Status::failed_precondition(
                "netfact authentication is not configured",
            ));
        }
    };
    let ca_pem = match &config.ca_file {
        Some(path) => Some(
            tokio::fs::read(path)
                .await
                .map_err(|_| Status::invalid_argument("netfact CA file unavailable"))?,
        ),
        None => None,
    };
    Client::connect_with_credentials(
        ConnectOptions {
            endpoint: config.endpoint.clone(),
            ca_pem,
            server_name: config.server_name.clone(),
            allow_insecure: config.allow_insecure,
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(10),
        },
        credentials,
        &config.space_id,
    )
    .await
}

async fn connect(record: &SinkRecord) -> Result<(Client, v1::OpenSessionResponse), Status> {
    let config = &record.config;
    let client = connect_client(config).await?;
    if config.create_space {
        client
            .ensure_space(&format!("{}-space", record.registration_id))
            .await?;
    }
    let session = client.open_session(record.registration_id.clone()).await?;
    if session.space_id != config.space_id
        || record
            .agent_id
            .as_ref()
            .is_some_and(|id| id != &session.agent_id)
        || session.session_id.is_empty()
        || session.agent_id.is_empty()
        || session.schema_set_id.is_empty()
        || session
            .limits
            .as_ref()
            .is_none_or(|l| l.max_report_bytes == 0)
    {
        return Err(Status::failed_precondition(
            "netfact session identity mismatch",
        ));
    }
    store::save_session(
        &config.id,
        &record.registration_id,
        &session.agent_id,
        &session.session_id,
        &session.encode_to_vec(),
    )
    .await
    .map_err(storage_error("save_session"))?;
    tracing::info!(
        sink_id = config.id,
        space_id = config.space_id,
        session_id = session.session_id,
        "netfact source session ready"
    );
    Ok((client, session))
}

async fn cycle(
    record: &SinkRecord,
    connection: &mut Option<(Sink, Client, v1::OpenSessionResponse)>,
    stream: &mut Option<PushStream>,
) -> Result<(), Status> {
    if connection.as_ref().is_none_or(|(config, _, session)| {
        *config != record.config || record.session_id.as_deref() != Some(&session.session_id)
    }) {
        let (client, session) = connect(record).await?;
        *connection = Some((record.config.clone(), client, session));
        *stream = None;
    }
    let (_, client, session) = connection.as_ref().unwrap();
    for pending in store::pending(&record.config.id)
        .await
        .map_err(storage_error("read_pending"))?
    {
        let id = pending.delivery.id;
        match pending.delivery.state {
            DeliveryState::Accepted => {
                let Some(receipt_id) = pending
                    .delivery
                    .receipt_id
                    .as_ref()
                    .filter(|id| !id.is_empty())
                else {
                    block_corrupt_delivery(id, "LOCAL_RECEIPT_CORRUPTED").await?;
                    continue;
                };
                match client.get_receipt(receipt_id.clone()).await {
                    Ok(receipt) => track_receipt(&pending.delivery, &receipt).await?,
                    Err(error) if error.code() == Code::NotFound => {
                        defer_receipt(id, "RECEIPT_NOT_FOUND").await?;
                    }
                    Err(error) => return Err(error),
                }
            }
            DeliveryState::Captured => {
                if pending.source_session_id != session.session_id {
                    store::finish(
                        id,
                        DeliveryState::Blocked,
                        Some("NEED_BASELINE"),
                        None,
                        None,
                    )
                    .await
                    .map_err(storage_error("block_stale_capture"))?;
                    continue;
                }
                let Some(capture) = pending.capture else {
                    block_corrupt_delivery(id, "LOCAL_CAPTURE_CORRUPTED").await?;
                    continue;
                };
                let result =
                    store::freeze_report(id, &session.session_id, |report_id, sequence| {
                        let dataset_id = capture
                            .normalized
                            .as_ref()
                            .and_then(|normalized| normalized.dataset_id.clone());
                        let collection_id = capture.binding.kind.clone();
                        let report = configuration_report(capture, report_id, sequence)?;
                        Ok(if let Some(dataset_id) = dataset_id {
                            netfact_protocol::Dataset {
                                report,
                                identity: v1::DatasetIdentity {
                                    dataset_id,
                                    collection_id,
                                },
                            }
                            .encode(session)?
                        } else {
                            report.encode(session)?
                        })
                    })
                    .await;
                if let Err(error) = result {
                    let Some(status) = error.downcast_ref::<Status>() else {
                        return Err(storage_error("freeze_report")(error));
                    };
                    let (state, reason) = match status.code() {
                        Code::ResourceExhausted => (DeliveryState::Rejected, "REPORT_TOO_LARGE"),
                        Code::InvalidArgument => (DeliveryState::Blocked, "SOURCE_NOT_AUTHORIZED"),
                        Code::FailedPrecondition => {
                            (DeliveryState::Blocked, "NORMALIZATION_REQUIRED")
                        }
                        _ => return Err(status.clone()),
                    };
                    store::finish(id, state, Some(reason), None, None)
                        .await
                        .map_err(storage_error("record_encoding_failure"))?;
                }
            }
            DeliveryState::Ready => deliver(client, session, stream, pending).await?,
            _ => {}
        }
    }
    Ok(())
}

fn configuration_report(
    capture: Capture,
    report_id: String,
    sequence: u64,
) -> Result<Configuration, Status> {
    let observed = chrono::DateTime::from_timestamp_millis(capture.observed_at_ms)
        .ok_or_else(|| Status::invalid_argument("invalid capture time"))?;
    let normalized = capture.normalized.ok_or_else(|| {
        Status::failed_precondition(
            "NORMALIZATION_REQUIRED: collect a new baseline with a local Rhai normalizer",
        )
    })?;
    if capture.binding.is_dataset() != normalized.dataset_id.is_some() {
        return Err(Status::failed_precondition(
            "NORMALIZATION_REQUIRED: collection and normalizer type differ",
        ));
    }
    let provenance = normalized.provenance;
    let extensions = normalized
        .extensions
        .map(|extensions| -> Result<_, Status> {
            Ok(v1::ConfigurationExtensionPayload {
                namespaces: extensions.namespaces,
                upserts: extensions
                    .upserts
                    .into_iter()
                    .map(|extension| {
                        Ok(v1::ConfigurationExtension {
                            id: Some(extension_id(extension.id)?),
                            data_json: serde_json::to_vec(&extension.data)
                                .map_err(|_| Status::invalid_argument("invalid extension JSON"))?,
                        })
                    })
                    .collect::<Result<Vec<_>, Status>>()?,
                deletes: extensions
                    .deletes
                    .into_iter()
                    .map(extension_id)
                    .collect::<Result<Vec<_>, _>>()?,
            })
        })
        .transpose()?;
    Ok(Configuration {
        report_id,
        sequence,
        device: v1::DeviceBinding {
            device_id: capture.binding.device_id,
            connection_id: capture.binding.connection_id,
            name: capture.name,
            host: capture.host,
            profile: capture.profile,
        },
        task_id: capture.task_id,
        observed_at: prost_types::Timestamp {
            seconds: observed.timestamp(),
            nanos: observed.timestamp_subsec_nanos() as i32,
        },
        command: capture.command,
        mode: if normalized.complete {
            v1::ScopeMode::Complete
        } else {
            v1::ScopeMode::Partial
        },
        payload: v1::YangPayload {
            json: serde_json::to_vec(&normalized.data)
                .map_err(|_| Status::invalid_argument("invalid normalized JSON"))?,
            raw: Some(capture.content),
            extensions,
            delete_interfaces: vec![],
            delete_network_instances: vec![],
        },
        transformation: v1::ParsingProvenance {
            parser_id: provenance.parser_id,
            parser_version: provenance.parser_version,
            code_digest: provenance.code_digest,
            binding_revision: 0,
            format: provenance.format,
            template_digest: provenance.template_digest,
        },
    })
}

fn extension_id(
    id: crate::domain::netfact::normalization::ExtensionId,
) -> Result<v1::ConfigurationExtensionId, Status> {
    Ok(v1::ConfigurationExtensionId {
        namespace: id.namespace,
        entity_path: id
            .entity_path
            .into_iter()
            .map(|element| {
                Ok(v1::ConfigurationPathElement {
                    name: element.name,
                    keys: element
                        .keys
                        .into_iter()
                        .map(|(name, value)| {
                            Ok(v1::ConfigurationListKey {
                                name,
                                value_json: serde_json::to_vec(&value).map_err(|_| {
                                    Status::invalid_argument("invalid extension key")
                                })?,
                            })
                        })
                        .collect::<Result<Vec<_>, Status>>()?,
                })
            })
            .collect::<Result<Vec<_>, Status>>()?,
    })
}

async fn block_corrupt_delivery(id: i64, reason: &'static str) -> Result<(), Status> {
    store::finish(id, DeliveryState::Blocked, Some(reason), None, None)
        .await
        .map_err(storage_error("block_corrupt_delivery"))
}

async fn deliver(
    client: &Client,
    session: &v1::OpenSessionResponse,
    stream: &mut Option<PushStream>,
    pending: Pending,
) -> Result<(), Status> {
    let id = pending.delivery.id;
    let (Some(report_id), Some(bytes), Some(digest)) = (
        pending.delivery.report_id.clone(),
        pending.bytes,
        pending.digest,
    ) else {
        return block_corrupt_delivery(id, "LOCAL_REPORT_INCOMPLETE").await;
    };
    if netfact_protocol::report_digest(&bytes) != digest {
        return block_corrupt_delivery(id, "LOCAL_REPORT_DIGEST_MISMATCH").await;
    }
    let same_schema = {
        let Ok(report) = v1::ReportV1::decode(bytes.as_slice()) else {
            return block_corrupt_delivery(id, "LOCAL_REPORT_INVALID_ENCODING").await;
        };
        if report_id.is_empty() || report.report_id != report_id {
            return block_corrupt_delivery(id, "LOCAL_REPORT_ID_MISMATCH").await;
        }
        report.schema_set_id == session.schema_set_id
    };
    if pending.source_session_id != session.session_id || !same_schema {
        return recover_receipt(client, &pending.delivery, report_id, digest).await;
    }
    if stream.is_none() {
        *stream = Some(client.open_push(session.session_id.clone()).await?);
    }
    let push = stream.as_mut().unwrap();
    store::attempted(id)
        .await
        .map_err(storage_error("record_attempt"))?;
    let event = match push.send_report(&bytes).await {
        Ok(event) => event
            .event
            .ok_or_else(|| Status::data_loss("missing report acknowledgment"))?,
        Err(error)
            if error.code() == Code::ResourceExhausted
                && error.message().starts_with("report exceeds negotiated") =>
        {
            store::finish(
                id,
                DeliveryState::Rejected,
                Some("REPORT_TOO_LARGE"),
                None,
                None,
            )
            .await
            .map_err(storage_error("reject_oversized_report"))?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    record_push_event(id, &report_id, event).await
}

async fn record_push_event(
    id: i64,
    report_id: &str,
    event: v1::push_event::Event,
) -> Result<(), Status> {
    match event {
        v1::push_event::Event::Ack(ack)
            if ack.report_id == report_id
                && !ack.receipt_id.is_empty()
                && ack.durability == "local_synced" =>
        {
            store::accepted(id, &ack.receipt_id)
                .await
                .map_err(storage_error("record_ack"))?;
            tracing::info!(
                report_id,
                receipt_id = ack.receipt_id,
                delivery_id = id,
                "netfact report durably accepted"
            );
        }
        v1::push_event::Event::Rejection(rejection)
            if rejection.batch_index == 0
                && (rejection.report_id == report_id || rejection.report_id.is_empty()) =>
        {
            if matches!(
                rejection.code.as_str(),
                "RESOURCE_EXHAUSTED" | "SESSION_CONFLICT"
            ) {
                let mut error = Status::new(
                    if rejection.code == "RESOURCE_EXHAUSTED" {
                        Code::ResourceExhausted
                    } else {
                        Code::FailedPrecondition
                    },
                    "netfact delivery must reconnect",
                );
                error
                    .metadata_mut()
                    .insert("x-netfact-reason", rejection.code.parse().unwrap());
                error.metadata_mut().insert(
                    "x-netfact-retry-after-ms",
                    rejection.retry_after_ms.to_string().parse().unwrap(),
                );
                return Err(error);
            }
            store::finish(
                id,
                DeliveryState::Blocked,
                Some(&rejection.code),
                None,
                None,
            )
            .await
            .map_err(storage_error("record_rejection"))?;
        }
        _ => return Err(Status::data_loss("ACK does not match the immutable report")),
    }
    Ok(())
}

async fn recover_receipt(
    client: &Client,
    delivery: &crate::domain::netfact::Delivery,
    report_id: String,
    digest: String,
) -> Result<(), Status> {
    let id = delivery.id;
    let receipt = match client.lookup_receipt(report_id, digest).await {
        Ok(receipt) => receipt,
        Err(error) if error.code() == Code::NotFound => {
            return block_corrupt_delivery(id, "NEED_BASELINE").await;
        }
        Err(error) if error.code() == Code::AlreadyExists => {
            return block_corrupt_delivery(id, "REPORT_DIGEST_CONFLICT").await;
        }
        Err(error) => return Err(error),
    };
    let Ok(ack) = validate_receipt(delivery, &receipt) else {
        return block_corrupt_delivery(id, "RECEIPT_MISMATCH").await;
    };
    store::accepted(id, &ack.receipt_id)
        .await
        .map_err(storage_error("recover_receipt"))?;
    apply_receipt(id, &receipt).await
}

async fn defer_receipt(id: i64, reason: &'static str) -> Result<(), Status> {
    store::defer_receipt(id, reason)
        .await
        .map_err(storage_error("defer_receipt"))?;
    tracing::warn!(delivery_id = id, reason, "netfact receipt polling deferred");
    Ok(())
}

async fn track_receipt(
    delivery: &crate::domain::netfact::Delivery,
    receipt: &v1::Receipt,
) -> Result<(), Status> {
    if validate_receipt(delivery, receipt).is_err() {
        return defer_receipt(delivery.id, "RECEIPT_MISMATCH").await;
    }
    apply_receipt(delivery.id, receipt).await
}

fn validate_receipt<'a>(
    delivery: &crate::domain::netfact::Delivery,
    receipt: &'a v1::Receipt,
) -> Result<&'a v1::Ack, Status> {
    let ack = receipt
        .acceptance
        .as_ref()
        .ok_or_else(|| Status::data_loss("missing receipt acceptance"))?;
    if Some(&ack.report_id) != delivery.report_id.as_ref()
        || ack.receipt_id.is_empty()
        || delivery
            .receipt_id
            .as_ref()
            .is_some_and(|id| id != &ack.receipt_id)
        || ack.durability != "local_synced"
    {
        return Err(Status::data_loss(
            "receipt does not match the immutable report",
        ));
    }
    Ok(ack)
}

async fn apply_receipt(id: i64, receipt: &v1::Receipt) -> Result<(), Status> {
    match v1::ReceiptState::try_from(receipt.state).ok() {
        Some(v1::ReceiptState::Published) if receipt.state_seq.is_some() => store::finish(
            id,
            DeliveryState::Published,
            None,
            receipt.state_seq,
            receipt.disposition.as_deref(),
        )
        .await
        .map_err(storage_error("record_publication")),
        Some(v1::ReceiptState::Quarantined) => store::finish(
            id,
            DeliveryState::Quarantined,
            Some(&receipt.code),
            None,
            None,
        )
        .await
        .map_err(storage_error("record_quarantine")),
        Some(v1::ReceiptState::Failed) => {
            store::finish(id, DeliveryState::Failed, Some(&receipt.code), None, None)
                .await
                .map_err(storage_error("record_failure"))
        }
        Some(v1::ReceiptState::Accepted | v1::ReceiptState::Processing) => store::poll_later(id)
            .await
            .map_err(storage_error("defer_receipt")),
        _ => defer_receipt(id, "INVALID_RECEIPT_STATE").await,
    }
}

fn storage_category(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::PoolTimedOut) => "pool_timeout",
        Some(sqlx::Error::PoolClosed) => "pool_closed",
        Some(sqlx::Error::RowNotFound) => "row_not_found",
        Some(sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_)) => "decode",
        Some(_) => "database",
        None if error.is::<serde_json::Error>() => "serialization",
        None => "storage",
    }
}

fn log_storage_error(operation: &'static str, error: &anyhow::Error) {
    tracing::warn!(
        category = storage_category(error),
        operation,
        "netfact delivery storage operation failed"
    );
}

pub(crate) fn management_failure(error: anyhow::Error) -> ApiError {
    log_storage_error("netfact_management", &error);
    ApiError::internal("netfact storage operation failed")
}

pub(crate) fn request_error(error: anyhow::Error) -> ApiError {
    if error.is::<sqlx::Error>()
        || error.is::<serde_json::Error>()
        || error.is::<std::io::Error>()
        || error.is::<tokio::task::JoinError>()
    {
        return management_failure(error);
    }
    ApiError::bad_request(error.to_string())
}

fn storage_error(operation: &'static str) -> impl FnOnce(anyhow::Error) -> Status {
    move |error| {
        log_storage_error(operation, &error);
        Status::unavailable("local delivery storage unavailable")
    }
}

#[cfg(test)]
mod tests;
