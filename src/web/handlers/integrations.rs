use crate::application::inventory_sync::{self, SyncError};
use crate::infrastructure::db::inventory_catalog::InventoryReadIssue;
use crate::interfaces::api::models::integrations::{
    Capabilities, IntegrationError, InventoryPage, PageQuery,
};
use axum::{
    Json,
    extract::{Query, rejection::QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};

fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
    tracing::info!(%trace_id, code, "inventory integration request failed");
    error_response(status, code, message, trace_id)
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    trace_id: String,
) -> Response {
    (
        status,
        Json(IntegrationError {
            code,
            message,
            trace_id,
        }),
    )
        .into_response()
}

pub fn unauthorized() -> Response {
    error(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Web login required",
    )
}

impl IntoResponse for SyncError {
    fn into_response(self) -> Response {
        match self {
            Self::InvalidLimit => error(
                StatusCode::BAD_REQUEST,
                "invalid_limit",
                "Invalid inventory page limit",
            ),
            Self::InvalidCursor => error(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "Invalid inventory cursor",
            ),
            Self::SnapshotChanged => error(
                StatusCode::CONFLICT,
                "snapshot_changed",
                "Inventory changed during pagination",
            ),
            Self::Read(source) => {
                let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
                let code = "inventory_read_failed";
                tracing::error!(%trace_id, code, error_kind = %InventoryReadIssue::classify(&source), "inventory snapshot read failed");
                error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    code,
                    "Cannot read inventory",
                    trace_id,
                )
            }
        }
    }
}

pub async fn capabilities() -> Result<Json<Capabilities>, SyncError> {
    inventory_sync::capabilities().await.map(Json)
}

pub async fn connections(query: Result<Query<PageQuery>, QueryRejection>) -> Response {
    let Ok(Query(query)) = query else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Invalid inventory query",
        );
    };
    inventory_sync::page(query)
        .await
        .map(Json::<InventoryPage>)
        .into_response()
}
