use super::{HistoryQuery, SessionHistoryQuery, saved_connection_detail_response};
use crate::config::connection_import;
use crate::config::connection_store::{self, SavedConnection};
use crate::config::{history_store, inventory_store, template_loader};
use crate::device::DeviceClient;
use crate::domain::connection::{
    ConnectionRuleError, normalize_optional_text, normalize_simple_name,
};
use crate::web::error::ApiError;
use crate::web::models::{
    ConnectionDisconnectRequest, ConnectionDisconnectResponse, ConnectionFactsDetectResponse,
    ConnectionHistoryDetailResponse, ConnectionHistoryEntry, ConnectionTestRequest,
    ConnectionTestResponse, InventoryGroup, InventoryLabel, SavedConnectionDetail,
    SavedConnectionMeta, UpsertConnectionRequest, UpsertInventoryGroupRequest,
    UpsertInventoryLabelRequest,
};
use crate::web::state::{
    AppState, merge_connection_options, resolve_autodetect_connection,
    resolve_autodetect_connection_with_mode,
};
use axum::Json;
use axum::extract::{Multipart, Path, Query, State};
use rneter::session::{ConnectionMode, SessionRecorder};
use serde_json::{Value, json};
use std::sync::Arc;

pub async fn disconnect_connection(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConnectionDisconnectRequest>,
) -> Result<Json<ConnectionDisconnectResponse>, ApiError> {
    if req.host.trim().is_empty() || req.username.trim().is_empty() || req.port == 0 {
        return Err(ApiError::bad_request(
            "host, username and a non-zero port are required",
        ));
    }
    // Closing is keyed only by user/host/port. Never autodetect and open a
    // connection just to release a previous workbench target.
    let handler = template_loader::load_device_profile_for_connection("linux", None)?;
    let request = crate::manager_connection_request(
        req.username,
        req.host,
        req.port,
        rneter::session::SshAuthMethod::password(String::new()),
        None,
        handler,
        Default::default(),
    );
    let closed_connections = state
        .defaults
        .engine
        .manager
        .close_connection(&request)
        .await?;
    Ok(Json(ConnectionDisconnectResponse { closed_connections }))
}

pub async fn connect_connection(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConnectionTestRequest>,
) -> Result<Json<ConnectionTestResponse>, ApiError> {
    let conn = resolve_autodetect_connection(
        merge_connection_options(&state.defaults, req.connection).await?,
    )
    .await?;
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let _client = DeviceClient::connect(
        &conn,
        handler,
        template_loader::default_profile_mode_for_connection(&conn.device_profile, &conn.username)?,
        None,
    )
    .await?;

    Ok(Json(ConnectionTestResponse {
        ok: true,
        host: conn.host,
        port: conn.port,
        username: conn.username,
        ssh_security: conn.ssh_security,
        linux_shell_flavor: conn.linux_shell_flavor,
        output_encoding: conn.output_encoding,
        device_profile: conn.device_profile,
    }))
}

pub async fn test_connection(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConnectionTestRequest>,
) -> Result<Json<ConnectionTestResponse>, ApiError> {
    let conn = resolve_autodetect_connection_with_mode(
        merge_connection_options(&state.defaults, req.connection).await?,
        ConnectionMode::OneShot,
    )
    .await?;
    let context = conn
        .execution_context()
        .with_connection_mode(ConnectionMode::OneShot)
        .with_keep_alive(false)
        .with_retry_policy(conn.retry_policy);
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let default_mode =
        template_loader::default_profile_mode_for_connection(&conn.device_profile, &conn.username)?;
    let request = crate::manager_connection_request(
        conn.username.clone(),
        conn.host.clone(),
        conn.port,
        conn.auth,
        conn.enable_password,
        handler,
        conn.output_encoding,
    );
    let _client =
        DeviceClient::connect_with_context(&conn.engine, request, context, default_mode, None)
            .await?;
    Ok(Json(ConnectionTestResponse {
        ok: true,
        host: conn.host,
        port: conn.port,
        username: conn.username,
        ssh_security: conn.ssh_security,
        linux_shell_flavor: conn.linux_shell_flavor,
        output_encoding: conn.output_encoding,
        device_profile: conn.device_profile,
    }))
}

pub async fn detect_connection_facts(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConnectionTestRequest>,
) -> Result<Json<ConnectionFactsDetectResponse>, ApiError> {
    crate::application::device_facts::detect_connection_facts(state, req)
        .await
        .map(Json)
}

pub async fn list_connections() -> Result<Json<Vec<SavedConnectionMeta>>, ApiError> {
    let path = connection_store::storage_path()
        .to_string_lossy()
        .into_owned();
    let items = connection_store::connection_records()
        .await
        .map_err(|_| ApiError::internal("Unable to list saved connections"))?
        .into_iter()
        .map(|record| {
            let data = record.data;
            let credential = record.credential;
            SavedConnectionMeta {
                name: record.name,
                path: path.clone(),
                has_password: credential.has_password,
                has_enable_password: credential.has_enable_password,
                enable_enabled: credential.enable_enabled,
                credential_id: data.credential_id,
                credential_required: credential.name.is_none(),
                credential_name: credential.name,
                host: data.host,
                port: data.port,
                connect_timeout_secs: data.connect_timeout_secs,
                device_model: data.device_model,
                software_version: data.software_version,
                ssh_security: data.ssh_security,
                linux_shell_flavor: data.linux_shell_flavor,
                output_encoding: data.output_encoding,
                device_profile: data.device_profile,
                enabled: data.enabled,
                labels: data.labels,
                groups: data.groups,
                vars: data.vars,
            }
        })
        .collect();
    Ok(Json(items))
}

pub async fn import_connections(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<connection_import::ConnectionImportReport>, ApiError> {
    let mut file_name = None;
    let mut file_bytes = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("failed to read upload field: {}", e)))?
    {
        if field.name() != Some("file") {
            continue;
        }
        file_name = field.file_name().map(ToOwned::to_owned);
        file_bytes =
            Some(field.bytes().await.map_err(|e| {
                ApiError::bad_request(format!("failed to read upload file: {}", e))
            })?);
        break;
    }

    let file_name = file_name
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("upload file name is required"))?;
    let file_bytes = file_bytes.ok_or_else(|| ApiError::bad_request("upload file is required"))?;

    let report = connection_import::import_connections_from_bytes(&file_name, &file_bytes)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    if report.imported > 0 {
        state.inventory_changed();
    }

    Ok(Json(report))
}

pub async fn get_connection(
    Path(name): Path<String>,
) -> Result<Json<SavedConnectionDetail>, ApiError> {
    let safe = connection_store::safe_connection_name(&name)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let record = connection_store::connection_record(&safe)
        .await
        .map_err(|_| ApiError::internal("Unable to read saved connection"))?
        .ok_or_else(|| ApiError::bad_request("saved connection not found"))?;
    let path = connection_store::storage_path();
    Ok(Json(saved_connection_detail_response(
        &safe,
        &path,
        &record.data,
        record.credential,
    )))
}

fn history_error(error: anyhow::Error) -> ApiError {
    if let Some(reason) = error.downcast_ref::<ConnectionRuleError>() {
        return ApiError::bad_request(reason.to_string());
    }
    ApiError::internal("Unable to access session history")
}

pub async fn get_connection_history(
    Path(name): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<Vec<ConnectionHistoryEntry>>, ApiError> {
    let limit = query.limit.unwrap_or(20);
    let rows = history_store::list_history(history_store::HistoryScope::Saved(&name), limit)
        .await
        .map_err(history_error)?;
    let items = rows.into_iter().map(history_entry_response).collect();
    Ok(Json(items))
}

pub async fn list_session_history(
    Query(query): Query<SessionHistoryQuery>,
) -> Result<Json<Vec<ConnectionHistoryEntry>>, ApiError> {
    let limit = query.limit.unwrap_or(20);
    let scope = if let Some(name) = query.connection_name.as_deref() {
        history_store::HistoryScope::Saved(name)
    } else if let Some(host) = query.temporary_host.as_deref() {
        history_store::HistoryScope::Temporary(host, query.temporary_port.unwrap_or(22))
    } else {
        history_store::HistoryScope::All
    };
    let rows = history_store::list_history(scope, limit)
        .await
        .map_err(history_error)?;
    Ok(Json(rows.into_iter().map(history_entry_response).collect()))
}

pub async fn list_session_history_devices() -> Result<Json<Vec<ConnectionHistoryEntry>>, ApiError> {
    let rows = history_store::list_history_devices()
        .await
        .map_err(history_error)?;
    Ok(Json(rows.into_iter().map(history_entry_response).collect()))
}

pub async fn get_connection_history_detail(
    Path((name, id)): Path<(String, String)>,
) -> Result<Json<ConnectionHistoryDetailResponse>, ApiError> {
    history_detail_response(Some(&name), &id).await
}

pub async fn get_session_history_detail(
    Path(id): Path<String>,
) -> Result<Json<ConnectionHistoryDetailResponse>, ApiError> {
    history_detail_response(None, &id).await
}

pub async fn delete_connection_history(
    Path((name, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let deleted = history_store::delete_history(Some(&name), &id)
        .await
        .map_err(history_error)?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

pub async fn delete_session_history(Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let deleted = history_store::delete_history(None, &id)
        .await
        .map_err(history_error)?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

async fn history_detail_response(
    name: Option<&str>,
    id: &str,
) -> Result<Json<ConnectionHistoryDetailResponse>, ApiError> {
    let (row, jsonl) = history_store::recording(name, Some(id))
        .await
        .map_err(history_error)?
        .ok_or_else(|| ApiError::bad_request("history record not found"))?;
    let recorder = SessionRecorder::from_jsonl(&jsonl)
        .map_err(|_| ApiError::internal("Invalid session recording"))?;
    let entries = recorder
        .entries()
        .map_err(|_| ApiError::internal("Unable to read session recording"))?;
    Ok(Json(ConnectionHistoryDetailResponse {
        meta: history_entry_response(row),
        entries,
        recording_jsonl: jsonl,
    }))
}

fn history_entry_response(row: history_store::HistoryEntry) -> ConnectionHistoryEntry {
    ConnectionHistoryEntry {
        id: row.id,
        ts_ms: row.ts_ms,
        connection_key: row.connection_key,
        connection_name: row.connection_name,
        host: row.host,
        port: row.port,
        username: row.username,
        device_profile: row.device_profile,
        operation: row.operation,
        command_label: row.command_label,
        mode: row.mode,
        record_level: row.record_level,
        record_path: row.record_path,
    }
}

pub(super) fn upsert_connection_target_name(
    route_name: &str,
    request_connection_name: Option<&str>,
) -> Result<String, anyhow::Error> {
    let requested = request_connection_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(route_name);
    connection_store::safe_connection_name(requested)
}

fn connection_write_error(error: anyhow::Error) -> ApiError {
    use connection_store::RenameError;
    if error.is::<crate::config::device_credential_store::UnknownCredential>() {
        return ApiError::bad_request(error.to_string());
    }
    if let Some(reason) = error.downcast_ref::<RenameError>() {
        return match reason {
            RenameError::NotFound => ApiError::not_found(reason.to_string()),
            RenameError::NameConflict | RenameError::Referenced => {
                ApiError::conflict(reason.to_string())
            }
        };
    }
    if let Some(reason) = error.downcast_ref::<ConnectionRuleError>() {
        return ApiError::bad_request(reason.to_string());
    }
    ApiError::internal("Unable to persist saved connection")
}

pub async fn upsert_connection(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpsertConnectionRequest>,
) -> Result<Json<SavedConnectionDetail>, ApiError> {
    let safe = connection_store::safe_connection_name(&name)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let input = req.connection;
    let target_safe = upsert_connection_target_name(&safe, input.connection_name.as_deref())
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let credential_id = normalize_optional_text(input.credential_id)
        .ok_or_else(|| ApiError::bad_request("device credential is required"))?;
    let write = connection_store::ConnectionWrite::begin(&safe)
        .await
        .map_err(connection_write_error)?;
    let existing = write.previous();
    let data = SavedConnection {
        credential_id: Some(credential_id),
        host: input.host,
        port: input.port,
        connect_timeout_secs: input.connect_timeout_secs,
        device_model: normalize_optional_text(input.device_model),
        software_version: normalize_optional_text(input.software_version),
        ssh_security: input
            .ssh_security
            .or_else(|| existing.and_then(|item| item.ssh_security)),
        linux_shell_flavor: input
            .linux_shell_flavor
            .or_else(|| existing.and_then(|item| item.linux_shell_flavor)),
        output_encoding: input
            .output_encoding
            .or_else(|| existing.map(|item| item.output_encoding))
            .unwrap_or_default(),
        device_profile: input.device_profile,
        enabled: input.enabled,
        labels: input.labels,
        groups: input.groups,
        vars: input.vars,
    };
    let record = write
        .save(&target_safe, data)
        .await
        .map_err(connection_write_error)?;
    state.inventory_changed();

    Ok(Json(saved_connection_detail_response(
        &record.name,
        &connection_store::storage_path(),
        &record.data,
        record.credential,
    )))
}

pub async fn delete_connection(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = connection_store::delete_connection(&name)
        .await
        .map_err(connection_write_error)?;
    if deleted {
        state.inventory_changed();
    }
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

fn group_error(error: anyhow::Error) -> ApiError {
    if error.is::<ConnectionRuleError>() || error.is::<inventory_store::UnknownMember>() {
        return ApiError::bad_request(error.to_string());
    }
    ApiError::internal("Unable to access inventory groups")
}

pub async fn list_inventory_groups() -> Result<Json<Vec<InventoryGroup>>, ApiError> {
    let items = inventory_store::list_groups().await.map_err(group_error)?;
    Ok(Json(items))
}

pub async fn get_inventory_group(
    Path(name): Path<String>,
) -> Result<Json<InventoryGroup>, ApiError> {
    let item = inventory_store::get_group(&name)
        .await
        .map_err(group_error)?
        .ok_or_else(|| ApiError::bad_request("inventory group not found"))?;
    Ok(Json(item))
}

pub async fn upsert_inventory_group(
    Path(name): Path<String>,
    Json(req): Json<UpsertInventoryGroupRequest>,
) -> Result<Json<InventoryGroup>, ApiError> {
    let item = inventory_store::upsert_group(&name, &req.group)
        .await
        .map_err(group_error)?;
    Ok(Json(item))
}

pub async fn delete_inventory_group(Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let deleted = inventory_store::delete_group(&name)
        .await
        .map_err(group_error)?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

fn label_error(error: anyhow::Error) -> ApiError {
    match error.downcast_ref::<ConnectionRuleError>() {
        Some(ConnectionRuleError::EmptySimpleName) => {
            ApiError::bad_request("label name is required")
        }
        Some(ConnectionRuleError::InvalidSimpleName(raw)) => ApiError::bad_request(format!(
            "invalid label name '{}', use only letters/numbers/_/./-",
            raw
        )),
        Some(_) => ApiError::bad_request(error.to_string()),
        None if error.is::<inventory_store::UnknownMember>() => {
            ApiError::bad_request(error.to_string())
        }
        None => ApiError::internal("Unable to update inventory labels"),
    }
}

pub async fn list_inventory_labels() -> Result<Json<Vec<InventoryLabel>>, ApiError> {
    inventory_store::list_labels()
        .await
        .map(Json)
        .map_err(|_| ApiError::internal("Unable to read inventory labels"))
}

pub async fn get_inventory_label(
    Path(name): Path<String>,
) -> Result<Json<InventoryLabel>, ApiError> {
    let normalized = normalize_simple_name(&name).map_err(|error| label_error(error.into()))?;
    let hosts = connection_store::list_connections_by_labels_any(std::slice::from_ref(&normalized))
        .await
        .map_err(|_| ApiError::internal("Unable to read inventory labels"))?;
    if hosts.is_empty() {
        return Err(ApiError::bad_request("inventory label not found"));
    }
    Ok(Json(InventoryLabel {
        name: normalized,
        hosts,
    }))
}

pub async fn upsert_inventory_label(
    Path(name): Path<String>,
    Json(req): Json<UpsertInventoryLabelRequest>,
) -> Result<Json<InventoryLabel>, ApiError> {
    let (item, _) = inventory_store::replace_label_hosts(&name, &req.hosts)
        .await
        .map_err(label_error)?;
    Ok(Json(item))
}

pub async fn delete_inventory_label(Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let (_, existed) = inventory_store::replace_label_hosts(&name, &[])
        .await
        .map_err(label_error)?;
    Ok(Json(json!({ "ok": true, "deleted": existed })))
}
