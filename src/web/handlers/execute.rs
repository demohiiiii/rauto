use super::*;
use crate::application::execution::ShowObjectsQuery;
use crate::application::shared_sessions::{Selection, SharedBatch};
use crate::web::auth::WebSubject;
use crate::web::models::{SharedExecutionOptions, SharedExecutionRequest};
use axum::Extension;

async fn shared_batch(
    state: &AppState,
    owner: Option<Extension<WebSubject>>,
    options: SharedExecutionOptions,
    operation: &'static str,
    targets: &mut Vec<String>,
    groups: &mut Vec<String>,
    labels: &mut Vec<String>,
) -> Result<SharedBatch, ApiError> {
    let Some(selection) = Selection::new(owner.map(|Extension(owner)| owner.0), options)? else {
        return Ok(SharedBatch::new());
    };
    let names =
        crate::application::execution::resolve_batch_target_names(targets, groups, labels).await?;
    let batch = selection
        .acquire(&state.bastion.sessions, &names, operation)
        .await?;
    *targets = names;
    groups.clear();
    labels.clear();
    Ok(batch)
}

#[cfg(feature = "agent")]
pub async fn execute_orchestration_async(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteOrchestrationRequest>,
) -> Result<(StatusCode, Json<ApiResponse<AsyncTaskAcceptedResponse>>), ApiError> {
    let response = queue_orchestration_async_task(state, req).await?;
    Ok((StatusCode::ACCEPTED, Json(ApiResponse::accepted(response))))
}

pub async fn execute_orchestration(
    State(state): State<Arc<AppState>>,
    owner: Option<Extension<WebSubject>>,
    Json(input): Json<SharedExecutionRequest<ExecuteOrchestrationRequest>>,
) -> Result<Json<ApiResponse<ExecuteOrchestrationResponse>>, ApiError> {
    let selection = Selection::new(owner.map(|Extension(owner)| owner.0), input.options)?;
    crate::application::execution::execute_orchestration_bound(state, input.request, selection)
        .await
        .map(Json)
}

#[cfg(feature = "agent")]
pub async fn exec_command_async(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecRequest>,
) -> Result<(StatusCode, Json<ApiResponse<AsyncTaskAcceptedResponse>>), ApiError> {
    let response = queue_exec_async_task(state, req).await?;
    Ok((StatusCode::ACCEPTED, Json(ApiResponse::accepted(response))))
}

#[cfg(feature = "agent")]
pub async fn execute_template_async(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteTemplateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<AsyncTaskAcceptedResponse>>), ApiError> {
    let response = queue_template_async_task(state, req).await?;
    Ok((StatusCode::ACCEPTED, Json(ApiResponse::accepted(response))))
}

pub async fn render_template(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RenderRequest>,
) -> Result<Json<RenderResponse>, ApiError> {
    crate::application::execution::render_template(state, req)
        .await
        .map(Json)
}

pub async fn exec_command(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecRequest>,
) -> Result<Json<ApiResponse<ExecResponse>>, ApiError> {
    crate::application::execution::exec_command(state, req)
        .await
        .map(Json)
}

pub async fn execute_show(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ShowExecuteRequest>,
) -> Result<Json<ApiResponse<ShowExecuteResponse>>, ApiError> {
    crate::application::execution::execute_show(state, req)
        .await
        .map(Json)
}

pub async fn execute_show_batch(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ShowBatchExecuteRequest>,
) -> Result<Json<ApiResponse<ShowBatchExecuteResponse>>, ApiError> {
    crate::application::execution::execute_show_batch(state, req)
        .await
        .map(Json)
}

pub async fn execute_exec_batch(
    State(state): State<Arc<AppState>>,
    owner: Option<Extension<WebSubject>>,
    Json(input): Json<SharedExecutionRequest<ExecBatchExecuteRequest>>,
) -> Result<Json<ApiResponse<ExecBatchExecuteResponse>>, ApiError> {
    let mut req = input.request;
    let batch = shared_batch(
        &state,
        owner,
        input.options,
        "exec",
        &mut req.targets,
        &mut req.groups,
        &mut req.labels,
    )
    .await?;
    crate::application::execution::execute_exec_batch_bound(state, req, batch)
        .await
        .map(Json)
}

pub async fn execute_template(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteTemplateRequest>,
) -> Result<Json<ApiResponse<ExecuteTemplateResponse>>, ApiError> {
    crate::application::execution::execute_template(state, req)
        .await
        .map(Json)
}

#[cfg(feature = "agent")]
pub async fn execute_tx_workflow_async(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteTxWorkflowRequest>,
) -> Result<(StatusCode, Json<ApiResponse<AsyncTaskAcceptedResponse>>), ApiError> {
    let response = queue_tx_workflow_async_task(state, req).await?;
    Ok((StatusCode::ACCEPTED, Json(ApiResponse::accepted(response))))
}

pub async fn execute_tx_workflow(
    State(state): State<Arc<AppState>>,
    owner: Option<Extension<WebSubject>>,
    Json(input): Json<SharedExecutionRequest<ExecuteTxWorkflowRequest>>,
) -> Result<Json<ApiResponse<ExecuteTxWorkflowResponse>>, ApiError> {
    let selection = Selection::new(owner.map(|Extension(owner)| owner.0), input.options)?;
    crate::application::execution::execute_tx_workflow_bound(state, input.request, selection)
        .await
        .map(Json)
}

pub async fn execute_interactive(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteInteractiveRequest>,
) -> Result<Json<ApiResponse<ExecuteInteractiveResponse>>, ApiError> {
    crate::application::execution::execute_interactive(state, req)
        .await
        .map(Json)
}

pub async fn execute_interactive_batch(
    State(state): State<Arc<AppState>>,
    owner: Option<Extension<WebSubject>>,
    Json(input): Json<SharedExecutionRequest<InteractiveBatchExecuteRequest>>,
) -> Result<Json<ApiResponse<InteractiveBatchExecuteResponse>>, ApiError> {
    let mut req = input.request;
    let batch = shared_batch(
        &state,
        owner,
        input.options,
        "interactive",
        &mut req.targets,
        &mut req.groups,
        &mut req.labels,
    )
    .await?;
    crate::application::execution::execute_interactive_batch_bound(state, req, batch)
        .await
        .map(Json)
}

pub async fn execute_upload(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecuteUploadRequest>,
) -> Result<Json<ApiResponse<ExecuteUploadResponse>>, ApiError> {
    crate::application::execution::execute_upload(state, req)
        .await
        .map(Json)
}

pub async fn fetch_config(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConfigFetchRequest>,
) -> Result<Json<ApiResponse<ConfigFetchResponse>>, ApiError> {
    crate::application::execution::fetch_config(state, req)
        .await
        .map(Json)
}

pub async fn fetch_config_batch(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConfigBatchFetchRequest>,
) -> Result<Json<ApiResponse<ConfigBatchFetchResponse>>, ApiError> {
    crate::application::execution::fetch_config_batch(state, req)
        .await
        .map(Json)
}

pub async fn list_show_objects(
    Query(query): Query<ShowObjectsQuery>,
) -> Result<Json<ShowObjectsResponse>, ApiError> {
    crate::application::execution::list_show_objects(query)
        .await
        .map(Json)
}
