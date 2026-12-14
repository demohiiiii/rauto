use crate::{
    domain::scheduling::{StoredTimer, TimerDefinition},
    infrastructure::db::timer_store,
    web::{error::ApiError, state::AppState},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use std::sync::Arc;

pub async fn list_timers() -> Result<Json<Vec<StoredTimer>>, ApiError> {
    Ok(Json(timer_store::list().await.map_err(map_error)?))
}
pub async fn get_timer(Path(id): Path<String>) -> Result<Json<StoredTimer>, ApiError> {
    Ok(Json(
        timer_store::get(&id)
            .await
            .map_err(map_error)?
            .ok_or_else(not_found)?,
    ))
}
pub async fn create_timer(
    State(state): State<Arc<AppState>>,
    Json(definition): Json<TimerDefinition>,
) -> Result<(StatusCode, Json<StoredTimer>), ApiError> {
    definition
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let timer = timer_store::create(definition).await.map_err(map_error)?;
    state.notify_schedule_changed();
    Ok((StatusCode::CREATED, Json(timer)))
}
pub async fn update_timer(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(definition): Json<TimerDefinition>,
) -> Result<Json<StoredTimer>, ApiError> {
    definition
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let timer = timer_store::update(&id, definition)
        .await
        .map_err(map_error)?
        .ok_or_else(not_found)?;
    state.notify_schedule_changed();
    Ok(Json(timer))
}
pub async fn delete_timer(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !timer_store::delete(&id).await.map_err(map_error)? {
        return Err(not_found());
    }
    state.notify_schedule_changed();
    Ok(Json(serde_json::json!({"id":id,"changed":true})))
}
pub async fn enable_timer(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<StoredTimer>, ApiError> {
    set_enabled(state, id, true).await
}
pub async fn disable_timer(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<StoredTimer>, ApiError> {
    set_enabled(state, id, false).await
}
async fn set_enabled(
    state: Arc<AppState>,
    id: String,
    enabled: bool,
) -> Result<Json<StoredTimer>, ApiError> {
    let timer = timer_store::set_enabled(&id, enabled)
        .await
        .map_err(map_error)?
        .ok_or_else(not_found)?;
    state.notify_schedule_changed();
    Ok(Json(timer))
}
fn not_found() -> ApiError {
    ApiError {
        status: StatusCode::NOT_FOUND,
        message: "timer not found".into(),
    }
}
fn map_error(error: anyhow::Error) -> ApiError {
    if let Some(conflict) = error.downcast_ref::<timer_store::TimerConflict>() {
        ApiError::conflict(conflict.to_string())
    } else if let Some(validation) =
        error.downcast_ref::<crate::domain::scheduling::ScheduleValidationError>()
    {
        ApiError::bad_request(validation.to_string())
    } else {
        ApiError::internal("timer storage operation failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_typed_conflicts_are_exposed() {
        for conflict in [
            timer_store::TimerConflict::NameTaken,
            timer_store::TimerConflict::InUse,
        ] {
            let message = conflict.to_string();
            let mapped = map_error(anyhow::Error::new(conflict).context("storage context"));
            assert_eq!(mapped.status, StatusCode::CONFLICT);
            assert_eq!(mapped.message, message);
        }
        let mapped = map_error(anyhow::anyhow!("UNIQUE constraint failed: timers.name"));
        assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!mapped.message.contains("timers.name"));
    }
}
