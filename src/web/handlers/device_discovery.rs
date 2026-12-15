use super::{ApiError, AppState};
use crate::application::device_discovery::{
    discovery_run_detail, import_device_discovery_run_results, require_run,
    start_device_discovery_run,
};
use crate::config::device_discovery_store::{self, DiscoveryRunRecord, DiscoveryRunStateUpdate};
use crate::web::models::{
    CreateDiscoveryRunRequest, DiscoveryRunDetailResponse, ImportDiscoveryResultsRequest,
    ImportDiscoveryResultsResponse,
};
use axum::{
    Json,
    extract::{Path, State},
};
use std::sync::Arc;

pub async fn create_device_discovery_run(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateDiscoveryRunRequest>,
) -> Result<Json<DiscoveryRunDetailResponse>, ApiError> {
    start_device_discovery_run(state, request).await.map(Json)
}

pub async fn list_device_discovery_runs() -> Result<Json<Vec<DiscoveryRunRecord>>, ApiError> {
    Ok(Json(
        device_discovery_store::list_runs(1)
            .await
            .map_err(ApiError::from)?,
    ))
}

pub async fn get_device_discovery_run(
    Path(run_id): Path<String>,
) -> Result<Json<DiscoveryRunDetailResponse>, ApiError> {
    discovery_run_detail(&run_id).await.map(Json)
}

pub async fn cancel_device_discovery_run(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
) -> Result<Json<DiscoveryRunDetailResponse>, ApiError> {
    let run = require_run(&run_id).await?;
    if matches!(run.status.as_str(), "completed" | "cancelled" | "failed") {
        return discovery_run_detail(&run_id).await.map(Json);
    }
    if state.cancel_discovery_run(&run_id) {
        device_discovery_store::update_run_state(
            &run_id,
            DiscoveryRunStateUpdate {
                status: "cancelling",
                phase: &run.phase,
                scanned_targets: run.scanned_targets,
                reachable_count: run.reachable_count,
                probed_targets: run.probed_targets,
                identified_count: run.identified_count,
                failed_count: run.failed_count,
                error: None,
                started_at_ms: run.started_at_ms,
                completed_at_ms: None,
            },
        )
        .await
        .map_err(ApiError::from)?;
    } else {
        device_discovery_store::update_run_state(
            &run_id,
            DiscoveryRunStateUpdate {
                status: "cancelled",
                phase: "cancelled",
                scanned_targets: run.scanned_targets,
                reachable_count: run.reachable_count,
                probed_targets: run.probed_targets,
                identified_count: run.identified_count,
                failed_count: run.failed_count,
                error: Some("discovery worker is no longer running"),
                started_at_ms: run.started_at_ms,
                completed_at_ms: Some(crate::application::device_discovery::now_ms()),
            },
        )
        .await
        .map_err(ApiError::from)?;
    }
    discovery_run_detail(&run_id).await.map(Json)
}

pub async fn import_device_discovery_results(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
    Json(request): Json<ImportDiscoveryResultsRequest>,
) -> Result<Json<ImportDiscoveryResultsResponse>, ApiError> {
    import_device_discovery_run_results(state, run_id, request)
        .await
        .map(Json)
}
