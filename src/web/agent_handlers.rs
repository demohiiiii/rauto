use crate::agent::{agent_counts, default_agent_name, list_agent_capabilities};
use crate::web::error::ApiError;
use crate::web::models::{
    AgentInfoResponse, AgentStatusResponse, DeviceProbeRequest, DeviceProbeResponse, SystemInfo,
};
use crate::web::state::AppState;
use axum::{Json, extract::State};
use std::sync::Arc;

pub async fn agent_info(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AgentInfoResponse>, ApiError> {
    let name = state.agent_name().unwrap_or_else(default_agent_name);
    let capabilities = list_agent_capabilities()
        .await
        .map_err(crate::application::storage::content_error)?;
    let (connections_count, templates_count, custom_profiles_count) = agent_counts()
        .await
        .map_err(|_| ApiError::internal("Unable to read Agent inventory counts"))?;

    Ok(Json(AgentInfoResponse {
        name,
        version: env!("CARGO_PKG_VERSION").to_string(),
        capabilities,
        uptime_seconds: state.uptime_seconds(),
        connections_count,
        templates_count,
        custom_profiles_count,
        managed: state.is_managed(),
    }))
}

pub async fn agent_status(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AgentStatusResponse>, ApiError> {
    let running_tasks = state.running_task_count();
    let registrar_snapshot = if let Some(registrar) = state.registrar() {
        Some(registrar.snapshot().await)
    } else {
        None
    };

    Ok(Json(AgentStatusResponse {
        status: "online".to_string(),
        running_tasks,
        last_heartbeat_at: registrar_snapshot
            .as_ref()
            .and_then(|item| item.last_heartbeat_at.clone()),
        registered_at: registrar_snapshot
            .as_ref()
            .and_then(|item| item.registered_at.clone()),
        system: SystemInfo {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            hostname: default_agent_name(),
        },
    }))
}

pub async fn probe_devices(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DeviceProbeRequest>,
) -> Result<Json<DeviceProbeResponse>, ApiError> {
    crate::application::device_probe::probe_devices(&state, req)
        .await
        .map(Json)
}
