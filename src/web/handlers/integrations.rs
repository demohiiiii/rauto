use crate::application::inventory_sync::export::{self, ExportError};
use crate::application::inventory_sync::{self, InventoryAccess, Listing, Resource, SyncError};
use crate::application::state::AppState;
use crate::application::workflow_plans::{self, PlanError};
use crate::application::workflow_runs::{self, RunError, SnapshotSaveError};
use crate::domain::task::workflow::WorkflowStatus;
use crate::infrastructure::db::inventory_catalog::InventoryReadIssue;
use crate::interfaces::api::models::integrations::{
    CapabilityQuery, ConnectionQuery, CredentialExportRequest, IntegrationError, PageQuery,
    PlanRequest, SubmitRequest, TaskQuery, WorkflowDetail, WorkflowSummary,
};
use crate::web::auth::{SessionLifetime, WebSubject};
use axum::{
    Extension, Json,
    extract::{
        FromRequest, Path, Query, Request, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

pub(crate) mod bastion;
mod export_body;

fn error(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
    tracing::info!(%trace_id, code, "integration request failed");
    error_response(status, code, message, trace_id)
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    trace_id: String,
) -> Response {
    (
        status,
        Json(IntegrationError {
            code,
            message: message.into(),
            trace_id,
        }),
    )
        .into_response()
}

pub fn unauthorized(path: &str) -> Response {
    let resource = match path {
        "/api/integrations/v1/capabilities" => "capabilities",
        "/api/integrations/v1/connections" => "connections",
        "/api/integrations/v1/credentials" => "credentials",
        "/api/integrations/v1/credentials/export" => "credential_export",
        path if path.starts_with("/api/integrations/v1/terminals/") => "terminal_proxy",
        path if path.starts_with("/api/integrations/v1/tunnels/") => "connection_tunnel",
        _ => "workflows",
    };
    let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
    tracing::info!(%trace_id, resource, code = "unauthorized", "integration request failed");
    error_response(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Web login required",
        trace_id,
    )
}

fn sync_response<Payload: serde::Serialize>(
    resource: &'static str,
    result: Result<Payload, SyncError>,
) -> Response {
    let error = match result {
        Ok(payload) => return Json(payload).into_response(),
        Err(error) => error,
    };
    let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
    let (status, code) = match &error {
        SyncError::InvalidQuery => (StatusCode::BAD_REQUEST, "invalid_query"),
        SyncError::InvalidLimit => (StatusCode::BAD_REQUEST, "invalid_limit"),
        SyncError::InvalidCursor => (StatusCode::BAD_REQUEST, "invalid_cursor"),
        SyncError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        SyncError::SnapshotChanged => (StatusCode::CONFLICT, "snapshot_changed"),
        SyncError::Read(source) => {
            let (code, message) = if resource == "credentials" {
                ("credential_read_failed", "Cannot read credential metadata")
            } else {
                ("inventory_read_failed", "Cannot read inventory")
            };
            tracing::error!(%trace_id, resource, code, error_kind = %InventoryReadIssue::classify(source), "inventory snapshot read failed");
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, code, message, trace_id);
        }
    };
    tracing::info!(%trace_id, resource, code, "integration request failed");
    error_response(status, code, error.to_string(), trace_id)
}

pub async fn capabilities(
    State(state): State<Arc<AppState>>,
    Extension(access): Extension<InventoryAccess>,
    query: Result<Query<CapabilityQuery>, QueryRejection>,
) -> Response {
    let result = match query {
        Ok(Query(query)) => {
            inventory_sync::capabilities(
                access,
                query.include,
                &state.bastion.options,
                state.credential_exports.is_some(),
            )
            .await
        }
        Err(_) => Err(SyncError::InvalidQuery),
    };
    sync_response("capabilities", result)
}

pub async fn connections(
    Extension(access): Extension<InventoryAccess>,
    query: Result<Query<ConnectionQuery>, QueryRejection>,
) -> Response {
    let result = match query {
        Ok(Query(ConnectionQuery {
            include,
            limit,
            cursor,
        })) => {
            let listing = if include.is_some() {
                Listing::Extended(Resource::Connections)
            } else {
                Listing::Inventory
            };
            inventory_sync::page(access, listing, PageQuery { limit, cursor }).await
        }
        Err(_) => Err(SyncError::InvalidQuery),
    };
    sync_response("connections", result)
}

pub async fn credentials(
    Extension(access): Extension<InventoryAccess>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Response {
    let result = match query {
        Ok(Query(query)) => {
            inventory_sync::page(access, Listing::Extended(Resource::Credentials), query).await
        }
        Err(_) => Err(SyncError::InvalidQuery),
    };
    sync_response("credentials", result)
}

pub(crate) async fn export_credentials(
    State(state): State<Arc<AppState>>,
    Extension(access): Extension<InventoryAccess>,
    Extension(lifetime): Extension<SessionLifetime>,
    request: Request,
) -> Response {
    let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
    let Some(slots) = state.credential_exports.as_ref().filter(|_| {
        access == InventoryAccess::WebManager && !request.headers().contains_key(header::ORIGIN)
    }) else {
        tracing::info!(%trace_id, resource = "credential_export", code = "forbidden", "integration request failed");
        return error_response(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Credential export is disabled",
            trace_id,
        );
    };
    let operation = async {
        let Json(input) = Json::<CredentialExportRequest>::from_request(request, &())
            .await
            .map_err(|_| ExportError::Invalid)?;
        let permit = slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ExportError::Busy)?;
        let snapshot = export::export(input).await?;
        tokio::task::spawn_blocking(move || {
            let body = export_body::encode(&snapshot, permit)?;
            let ids = snapshot
                .items
                .iter()
                .map(|item| item.credential_id.clone())
                .collect::<Vec<_>>();
            Ok::<_, ExportError>((body, ids))
        })
        .await
        .map_err(|_| ExportError::Storage)?
    };
    let result = tokio::select! {
        biased;
        _ = lifetime.ended() => return unauthorized("/api/integrations/v1/credentials/export"),
        result = operation => result,
    };
    match result {
        Ok((body, credential_ids)) => {
            tracing::info!(%trace_id, resource = "credential_export", count = credential_ids.len(), ?credential_ids, "credential export authorized");
            (
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::PRAGMA, "no-cache"),
                ],
                body,
            )
                .into_response()
        }
        Err(failure) => export_error(failure, trace_id),
    }
}

fn export_error(failure: ExportError, trace_id: String) -> Response {
    let (status, code, message) = match failure {
        ExportError::TooLarge => (
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Credential batch exceeds 8 MiB; request fewer credentials",
        ),
        ExportError::Busy => (
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_exports",
            "Credential export busy; retry later",
        ),
        ExportError::Invalid => (
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Invalid credential selection; request at most 200 credentials",
        ),
        ExportError::Missing => (
            StatusCode::NOT_FOUND,
            "credential_not_found",
            "Credential not found",
        ),
        ExportError::Changed => (
            StatusCode::CONFLICT,
            "snapshot_changed",
            "Credential catalog changed; refresh and retry",
        ),
        failure => {
            match failure {
                ExportError::Key {
                    credential_id,
                    field,
                    source,
                } => {
                    tracing::error!(%trace_id, %credential_id, %field, resource = "credential_export", stage = "master_key", backend = source.backend,
                    error_kind = %source.issue, retryable = source.retryable(), os_status = source.os_status, "credential export failed")
                }
                ExportError::Decryption {
                    credential_id,
                    field,
                    kind,
                } => {
                    tracing::error!(%trace_id, %credential_id, %field, resource = "credential_export", stage = "decryption", error_kind = kind, "credential export failed")
                }
                _ => {
                    tracing::error!(%trace_id, resource = "credential_export", stage = "storage", error_kind = "read_failed", "credential export failed")
                }
            }
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "credential_secret_read_failed",
                "Cannot read device credentials",
                trace_id,
            );
        }
    };
    tracing::info!(%trace_id, resource = "credential_export", code, "integration request failed");
    error_response(status, code, message, trace_id)
}

impl IntoResponse for PlanError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Missing => (StatusCode::NOT_FOUND, "workflow_not_found"),
            Self::TargetMissing => (StatusCode::NOT_FOUND, "target_not_found"),
            Self::Targets => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_targets"),
            Self::Parameters(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_parameters"),
            Self::Stale => (StatusCode::CONFLICT, "plan_stale"),
            Self::Snapshot(ref failure) => {
                let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
                match failure {
                    SnapshotSaveError::Key(error) => tracing::error!(
                        %trace_id, stage = "master_key", backend = error.backend,
                        error_kind = %error.issue, retryable = error.retryable(),
                        os_status = error.os_status, "workflow snapshot save failed"
                    ),
                    SnapshotSaveError::Serialization => tracing::error!(
                        %trace_id, stage = "serialization", backend = "json",
                        error_kind = "invalid_snapshot", retryable = false, "workflow snapshot save failed"
                    ),
                    SnapshotSaveError::Encryption => tracing::error!(
                        %trace_id, stage = "encryption", backend = "aes_gcm",
                        error_kind = "encryption_failed", retryable = false, "workflow snapshot save failed"
                    ),
                    SnapshotSaveError::Database(source) => tracing::error!(
                        %trace_id, stage = "database_write", backend = "sqlite",
                        error_kind = %source, retryable = source.retryable(),
                        "workflow snapshot save failed"
                    ),
                }
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "workflow_read_failed",
                    self.to_string(),
                    trace_id,
                );
            }
            Self::Read(ref source) => {
                let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
                tracing::error!(%trace_id, error_kind = %InventoryReadIssue::classify(source), "workflow catalog read failed");
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "workflow_read_failed",
                    self.to_string(),
                    trace_id,
                );
            }
        };
        error(status, code, self.to_string())
    }
}

pub(crate) async fn require_workflow_access(
    Extension(access): Extension<InventoryAccess>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if access != InventoryAccess::WebManager {
        return error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Workflow access required",
        );
    }
    next.run(request).await
}

pub async fn workflows() -> Result<Json<Vec<WorkflowSummary>>, PlanError> {
    workflow_plans::list().await.map(Json)
}

pub async fn workflow(Path(id): Path<String>) -> Result<Json<WorkflowDetail>, PlanError> {
    workflow_plans::detail(&id).await.map(Json)
}

pub async fn plan(
    State(state): State<Arc<AppState>>,
    Extension(subject): Extension<WebSubject>,
    body: Result<Json<PlanRequest>, JsonRejection>,
) -> Response {
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => {
            return error(
                rejection.status(),
                "invalid_request",
                "Invalid workflow plan request",
            );
        }
    };
    match workflow_plans::preview(&state.defaults, subject.0, request).await {
        Ok(mut plan) => {
            if plan.can_submit {
                state.workflow_queue().notify_one();
            }
            if !plan.blockers.is_empty() {
                let trace_id = format!("trace_{}", crate::infrastructure::runtime::new_id());
                tracing::info!(%trace_id, blockers = ?plan.blockers, "workflow preview blocked");
                plan.trace_id = Some(trace_id);
            }
            Json(plan).into_response()
        }
        Err(error) => error.into_response(),
    }
}

impl IntoResponse for RunError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Key => (StatusCode::BAD_REQUEST, "invalid_idempotency_key"),
            Self::Missing => (StatusCode::NOT_FOUND, "request_not_found"),
            Self::TaskMissing => (StatusCode::NOT_FOUND, "task_not_found"),
            Self::InvalidSequence => (StatusCode::BAD_REQUEST, "invalid_query"),
            Self::Conflict => (StatusCode::CONFLICT, "idempotency_conflict"),
            Self::Stale => (StatusCode::CONFLICT, "plan_stale"),
            Self::Shared(reason) => (reason.http_status(), reason.code()),
            Self::Storage(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "workflow_queue_unavailable",
            ),
        };
        error(status, code, self.to_string())
    }
}

pub async fn submit(
    State(state): State<Arc<AppState>>,
    Extension(subject): Extension<WebSubject>,
    headers: HeaderMap,
    body: Result<Json<SubmitRequest>, JsonRejection>,
) -> Response {
    let mut keys = headers.get_all("idempotency-key").iter();
    let (Some(key), None) = (
        keys.next().and_then(|value| value.to_str().ok()),
        keys.next(),
    ) else {
        return RunError::Key.into_response();
    };
    let request = match body {
        Ok(Json(request)) => request,
        Err(rejection) => {
            return error(
                rejection.status(),
                "invalid_request",
                "Expected a plan_id and optional terminal binding",
            );
        }
    };
    let options = crate::web::models::SharedExecutionOptions {
        shared_session_id: request.shared_session_id,
        shared_session_policy: request.shared_session_policy,
        pre_exec_policy: request.pre_exec_policy,
    };
    let selection =
        match crate::application::shared_sessions::Selection::new(Some(subject.0), options) {
            Ok(selection) => selection,
            Err(reason) => return RunError::Shared(reason).into_response(),
        };
    workflow_runs::submit(&state, &subject.0, key, &request.plan_id, selection)
        .await
        .map(|receipt| {
            state.workflow_queue().notify_one();
            (StatusCode::ACCEPTED, Json(receipt))
        })
        .into_response()
}

pub async fn receipt(Path(key): Path<String>) -> Response {
    workflow_runs::lookup(&key).await.map(Json).into_response()
}

pub async fn task(
    Path(task_id): Path<String>,
    query: Result<Query<TaskQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return RunError::InvalidSequence.into_response();
    };
    workflow_runs::task(task_id, query.after_seq)
        .await
        .map(Json)
        .into_response()
}

pub async fn cancel(State(state): State<Arc<AppState>>, Path(task_id): Path<String>) -> Response {
    match workflow_runs::cancel(task_id).await {
        Ok(result) => {
            let status = match result.status {
                WorkflowStatus::Cancelling => {
                    state.workflow_queue().notify_one();
                    StatusCode::ACCEPTED
                }
                WorkflowStatus::Cancelled => {
                    state.workflow_queue().notify_one();
                    StatusCode::OK
                }
                _ => StatusCode::OK,
            };
            (status, Json(result)).into_response()
        }
        Err(error) => error.into_response(),
    }
}
