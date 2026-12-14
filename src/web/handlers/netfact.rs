use crate::application::netfact::{
    bindings,
    delivery::{self, RecoveryError},
    management_failure, normalizers, request_error,
};
use crate::domain::netfact::{
    Sink,
    rules::{BindingRule, BindingRulePreview, BindingRuleView},
};
use crate::interfaces::api::models::{
    DeleteNetfactBindingRequest, DeleteNetfactBindingRuleRequest, NetfactBindingView,
    UpsertNetfactBindingRequest,
};
use crate::web::error::ApiError;
use crate::web::state::AppState;
use axum::{Json, extract::State};
use std::sync::Arc;

pub async fn list_sinks(State(state): State<Arc<AppState>>) -> Json<Vec<Sink>> {
    Json(state.netfact_sink().cloned().into_iter().collect())
}

pub async fn status() -> Result<Json<Vec<crate::domain::netfact::SinkStatus>>, ApiError> {
    Ok(Json(delivery::statuses().await.map_err(|_| {
        ApiError::internal("failed to read delivery status")
    })?))
}

pub async fn list_deliveries(
    axum::extract::Query(query): axum::extract::Query<
        crate::interfaces::api::models::NetfactDeliveryListQuery,
    >,
) -> Result<Json<Vec<crate::domain::netfact::Delivery>>, ApiError> {
    let limit = query.limit.unwrap_or(100);
    Ok(Json(
        delivery::list(query.sink_id.as_deref(), limit, query.blocked_only)
            .await
            .map_err(|_| ApiError::internal("failed to list netfact deliveries"))?,
    ))
}

fn recovery_error(error: RecoveryError) -> ApiError {
    match error {
        RecoveryError::InvalidReason(message) => ApiError::bad_request(message),
        RecoveryError::NotBlocked => ApiError::conflict(error.to_string()),
        RecoveryError::Storage(_) => ApiError::internal(error.to_string()),
    }
}

pub async fn retry_delivery(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<crate::domain::netfact::Delivery>, ApiError> {
    let sink_id = state
        .netfact_sink()
        .map(|sink| sink.id.as_str())
        .ok_or_else(|| ApiError::bad_request("netfact delivery was not configured at startup"))?;
    Ok(Json(
        delivery::retry(sink_id, id).await.map_err(recovery_error)?,
    ))
}

pub async fn discard_delivery(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    Json(request): Json<crate::interfaces::api::models::RecoverNetfactDeliveryRequest>,
) -> Result<Json<crate::domain::netfact::Delivery>, ApiError> {
    let sink_id = state
        .netfact_sink()
        .map(|sink| sink.id.as_str())
        .ok_or_else(|| ApiError::bad_request("netfact delivery was not configured at startup"))?;
    Ok(Json(
        delivery::discard(sink_id, id, &request.reason)
            .await
            .map_err(recovery_error)?,
    ))
}

pub async fn list_bindings() -> Result<Json<Vec<NetfactBindingView>>, ApiError> {
    Ok(Json(
        bindings::list(None).await.map_err(management_failure)?,
    ))
}

pub async fn upsert_binding(
    State(state): State<Arc<AppState>>,
    Json(request): Json<UpsertNetfactBindingRequest>,
) -> Result<Json<NetfactBindingView>, ApiError> {
    let sink = state
        .netfact_sink()
        .ok_or_else(|| ApiError::bad_request("netfact delivery was not configured at startup"))?;
    let binding = bindings::upsert(sink, request)
        .await
        .map_err(request_error)?;
    state.notify_schedule_changed();
    Ok(Json(binding))
}

pub async fn delete_binding(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DeleteNetfactBindingRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let changed = bindings::disable(&request.sink_id, &request.connection_name, &request.kind)
        .await
        .map_err(management_failure)?;
    if !changed {
        return Err(ApiError::not_found("netfact binding not found"));
    }
    state.notify_schedule_changed();
    Ok(Json(serde_json::json!({"ok": true})))
}

pub async fn inherit_binding(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DeleteNetfactBindingRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !bindings::inherit(&request.sink_id, &request.connection_name, &request.kind)
        .await
        .map_err(request_error)?
    {
        return Err(ApiError::not_found("netfact binding not found"));
    }
    state.notify_schedule_changed();
    Ok(Json(serde_json::json!({"ok": true})))
}

pub async fn list_binding_rules() -> Result<Json<Vec<BindingRuleView>>, ApiError> {
    Ok(Json(
        bindings::list_rules(None)
            .await
            .map_err(management_failure)?,
    ))
}

pub async fn upsert_binding_rule(
    State(state): State<Arc<AppState>>,
    Json(rule): Json<BindingRule>,
) -> Result<Json<BindingRuleView>, ApiError> {
    let sink = state
        .netfact_sink()
        .ok_or_else(|| ApiError::bad_request("netfact delivery was not configured at startup"))?;
    let view = bindings::upsert_rule(sink, rule)
        .await
        .map_err(request_error)?;
    state.notify_schedule_changed();
    Ok(Json(view))
}

pub async fn preview_binding_rule(
    State(state): State<Arc<AppState>>,
    Json(rule): Json<BindingRule>,
) -> Result<Json<BindingRulePreview>, ApiError> {
    let sink = state
        .netfact_sink()
        .ok_or_else(|| ApiError::bad_request("netfact delivery was not configured at startup"))?;
    Ok(Json(
        bindings::preview_rule(sink, &rule)
            .await
            .map_err(request_error)?,
    ))
}

pub async fn delete_binding_rule(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DeleteNetfactBindingRuleRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !bindings::disable_rule(&request.sink_id, &request.id)
        .await
        .map_err(management_failure)?
    {
        return Err(ApiError::not_found("netfact binding rule not found"));
    }
    state.notify_schedule_changed();
    Ok(Json(serde_json::json!({"ok": true})))
}

// Normalizer administration uses the same authentication as other rauto management APIs.
pub async fn list_normalizers()
-> Result<Json<crate::interfaces::api::models::NetfactNormalizerCatalog>, ApiError> {
    normalizers::catalog()
        .await
        .map(Json)
        .map_err(|_| ApiError::internal("failed to read normalizer catalog"))
}

pub async fn get_normalizer(
    axum::extract::Path((id, version)): axum::extract::Path<(String, String)>,
) -> Result<Json<crate::domain::netfact::normalization::Normalizer>, ApiError> {
    normalizers::get(&id, &version)
        .await
        .map_err(management_failure)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("normalizer version not found"))
}

pub async fn register_normalizer(
    Json(definition): Json<crate::domain::netfact::normalization::Normalizer>,
) -> Result<Json<crate::domain::netfact::normalization::Normalizer>, ApiError> {
    Ok(Json(
        normalizers::register(definition)
            .await
            .map_err(request_error)?,
    ))
}

pub async fn bind_normalizer(
    Json(binding): Json<crate::domain::netfact::normalization::NormalizerBinding>,
) -> Result<Json<crate::domain::netfact::normalization::NormalizerBinding>, ApiError> {
    Ok(Json(
        normalizers::bind(binding).await.map_err(request_error)?,
    ))
}

/// Collect one existing binding; the destination remains pinned at startup.
pub async fn collect_binding(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DeleteNetfactBindingRequest>,
) -> Result<Json<Vec<crate::domain::netfact::QueuedDelivery>>, ApiError> {
    Ok(Json(
        crate::application::netfact::collect::run(
            state,
            &request.sink_id,
            &request.connection_name,
            &request.kind,
        )
        .await?,
    ))
}
