use super::*;
use crate::config::session_recording;

pub(crate) fn persist_history_jsonl(
    conn: &crate::application::state::ResolvedConnection,
    operation: &str,
    command_label: &str,
    mode: Option<&str>,
    level: Option<RecordLevel>,
    jsonl: &str,
) {
    let jsonl = normalize_recording_jsonl_for_web_level(level, jsonl);
    if let Err(e) = history_store::save_recording(
        HistoryBinding {
            connection_name: conn.connection_name.as_deref(),
            host: &conn.host,
            port: conn.port,
            username: &conn.username,
            device_profile: &conn.device_profile,
        },
        operation,
        command_label,
        mode,
        record_level_name(level),
        &jsonl,
    ) {
        warn!("failed to persist execution history: {}", e);
    }
}

pub(crate) fn normalize_recording_jsonl_for_web_level(
    level: Option<RecordLevel>,
    jsonl: &str,
) -> String {
    if !matches!(level, Some(RecordLevel::KeyEventsOnly) | None) {
        return jsonl.to_string();
    }
    match session_recording::command_output_only_jsonl(jsonl) {
        Ok(value) => value,
        Err(err) => {
            warn!(
                "failed to apply audit recording filter, fallback to raw jsonl: {}",
                err
            );
            jsonl.to_string()
        }
    }
}

pub(crate) fn to_record_level(level: Option<RecordLevel>) -> Option<SessionRecordLevel> {
    Some(session_record_level(
        level.unwrap_or(RecordLevel::KeyEventsOnly),
    ))
}

pub(crate) fn session_record_level(level: RecordLevel) -> SessionRecordLevel {
    match level {
        RecordLevel::KeyEventsOnly => SessionRecordLevel::KeyEventsOnly,
        RecordLevel::Full => SessionRecordLevel::Full,
    }
}

pub(crate) fn record_level_name(level: Option<RecordLevel>) -> &'static str {
    match level {
        Some(RecordLevel::KeyEventsOnly) | None => "key-events-only",
        Some(RecordLevel::Full) => "full",
    }
}

pub(crate) fn persist_history_if_recorded(
    conn: &crate::application::state::ResolvedConnection,
    client: &DeviceClient,
    operation: &str,
    command_label: &str,
    mode: Option<&str>,
    level: Option<RecordLevel>,
) {
    let Some(jsonl) = client.recording_jsonl().ok().flatten() else {
        return;
    };
    let jsonl = normalize_recording_jsonl_for_web_level(level, &jsonl);
    if let Err(e) = history_store::save_recording(
        HistoryBinding {
            connection_name: conn.connection_name.as_deref(),
            host: &conn.host,
            port: conn.port,
            username: &conn.username,
            device_profile: &conn.device_profile,
        },
        operation,
        command_label,
        mode,
        record_level_name(level),
        &jsonl,
    ) {
        warn!("failed to persist execution history: {}", e);
    }
}

pub(crate) fn resolve_effective_mode(
    requested_mode: Option<&str>,
    device_profile: &str,
    username: &str,
) -> Result<String, ApiError> {
    template_loader::resolve_profile_mode_for_connection(device_profile, username, requested_mode)
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

pub(crate) fn persist_auto_recording_history_jsonl(
    jsonl: &str,
    conn: &crate::application::connection::EffectiveConnection,
    operation: &str,
    command_label: &str,
    mode: Option<&str>,
    record_level: RecordLevel,
) {
    let result = history_store::save_recording(
        HistoryBinding {
            connection_name: conn.connection_name.as_deref(),
            host: &conn.host,
            port: conn.port,
            username: &conn.username,
            device_profile: &conn.device_profile,
        },
        operation,
        command_label,
        mode,
        record_level_name(Some(record_level)),
        jsonl,
    );
    match result {
        Ok(entry) => {
            tracing::info!(
                "Auto-saved recording history: {} -> {}",
                entry.connection_key,
                entry.record_path
            );
        }
        Err(e) => {
            tracing::error!("Failed to auto-save recording history: {}", e);
        }
    }
}
