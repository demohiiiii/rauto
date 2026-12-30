use crate::application::runtime::{
    builtin_interactive_template_by_name, normalize_builtin_interactive_template_name,
    parse_builtin_interactive_template_token,
};
use crate::application::storage::{
    self, InteractiveWrite, interactive_detail, save_interactive_template,
};
use crate::config::content_store::Content;
use crate::config::interactive_template::{
    cisco_like_copy_interactive_template, parse_interactive_template,
};
use crate::web::error::ApiError;
use crate::web::models::{
    CreateInteractiveTemplateRequest, InspectInteractiveTemplateRequest, InteractiveTemplateDetail,
    InteractiveTemplateMeta, RenderInteractiveRequest, UpdateInteractiveTemplateRequest,
};
use crate::web::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};
use std::sync::Arc;

const BUILTIN_FLOW_TEMPLATE_CISCO_LIKE_COPY: &str = "cisco-like-copy";

pub async fn render_interactive_template(
    Json(request): Json<RenderInteractiveRequest>,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    let flow = crate::application::runtime::render_interactive(request).await?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(flow),
    ))
}

fn builtin_interactive_template_metas() -> Vec<InteractiveTemplateMeta> {
    let Ok(template) = cisco_like_copy_interactive_template() else {
        return Vec::new();
    };
    let content = toml::to_string_pretty(&template).unwrap_or_default();
    vec![InteractiveTemplateMeta {
        name: BUILTIN_FLOW_TEMPLATE_CISCO_LIKE_COPY.to_string(),
        kind: "interactive".to_string(),
        source: "builtin".to_string(),
        content_type: "application/toml".to_string(),
        size_bytes: content.len() as u64,
        created_at_ms: 0,
        updated_at_ms: 0,
    }]
}

fn interactive_template_detail_from_content(
    name: &str,
    content: &str,
) -> Result<InteractiveTemplateDetail, ApiError> {
    let template = parse_interactive_template(content, Some(name))
        .map_err(|_| ApiError::internal("Invalid stored interactive command template"))?;
    interactive_detail(template, false)
}

fn inspect_interactive_template_content(
    content: &str,
) -> Result<InteractiveTemplateDetail, ApiError> {
    let template = parse_interactive_template(content, None)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    interactive_detail(template, false)
}

pub async fn list_interactive_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<InteractiveTemplateMeta>>, ApiError> {
    let _ = state;
    let items = storage::list_interactive_templates().await?;
    Ok(Json(items))
}

pub async fn list_builtin_interactive_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<InteractiveTemplateMeta>>, ApiError> {
    let _ = state;
    Ok(Json(builtin_interactive_template_metas()))
}

pub async fn inspect_interactive_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<InspectInteractiveTemplateRequest>,
) -> Result<Json<InteractiveTemplateDetail>, ApiError> {
    Ok(Json(inspect_interactive_template_content(&req.content)?))
}

pub async fn get_interactive_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<InteractiveTemplateDetail>, ApiError> {
    let safe_name = storage::safe_interactive_template_name(&name)?;
    let Some(stored) = Content::Interactive
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request(
            "interactive command template not found",
        ));
    };
    Ok(Json(interactive_template_detail_from_content(
        &safe_name,
        &stored.content,
    )?))
}

pub async fn get_builtin_interactive_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<InteractiveTemplateDetail>, ApiError> {
    let normalized = parse_builtin_interactive_template_token(&name)
        .unwrap_or_else(|| normalize_builtin_interactive_template_name(&name));
    if normalized.is_empty() {
        return Err(ApiError::bad_request(
            "builtin interactive command template name is required",
        ));
    }
    let template = builtin_interactive_template_by_name(&normalized)
        .ok_or_else(|| ApiError::bad_request("builtin interactive command template not found"))?;
    Ok(Json(interactive_detail(template, true)?))
}

pub async fn create_interactive_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateInteractiveTemplateRequest>,
) -> Result<Json<InteractiveTemplateDetail>, ApiError> {
    save_interactive_template(&req.name, &req.content, InteractiveWrite::Create)
        .await
        .map(Json)
}

pub async fn update_interactive_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpdateInteractiveTemplateRequest>,
) -> Result<Json<InteractiveTemplateDetail>, ApiError> {
    save_interactive_template(&name, &req.content, InteractiveWrite::Update)
        .await
        .map(Json)
}

pub async fn delete_interactive_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let safe_name = storage::safe_interactive_template_name(&name)?;
    Content::Interactive
        .delete(&safe_name)
        .await
        .map_err(storage::content_error)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_template_schema_infers_runtime_roots_and_filters_current_fields() {
        let detail = interactive_template_detail_from_content(
            "deploy",
            r#"
name = "deploy"

command = "scp {{local_path}} {{peer.username}}@{{peer.host}}:{{remote_path}} {{host}} {{api_token}}"
"#,
        )
        .expect("template detail");

        let fields = detail
            .vars_schema
            .iter()
            .map(|field| (field.name.as_str(), field.kind.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            fields,
            vec![
                ("api_token", "secret"),
                ("local_path", "string"),
                ("peer", "string"),
                ("remote_path", "string"),
            ]
        );
    }

    #[test]
    fn builtin_copy_schema_keeps_explicit_empty_credentials() {
        let template =
            builtin_interactive_template_by_name("cisco-like-copy").expect("builtin copy template");
        let detail = interactive_detail(template, true).expect("detail");

        let username = detail
            .vars_schema
            .iter()
            .find(|field| field.name == "transfer_username")
            .expect("transfer username");
        let password = detail
            .vars_schema
            .iter()
            .find(|field| field.name == "transfer_password")
            .expect("transfer password");
        let overwrite = detail
            .vars_schema
            .iter()
            .find(|field| field.name == "overwrite_answer")
            .expect("overwrite answer");

        assert!(username.required);
        assert!(username.allow_empty);
        assert!(password.required);
        assert!(password.allow_empty);
        assert_eq!(password.kind, "secret");
        assert!(overwrite.required);
        assert!(!overwrite.allow_empty);
    }

    #[test]
    fn inspects_unsaved_interactive_content_without_persisting_it() {
        let detail = inspect_interactive_template_content(
            r#"
name = "temporary-copy"

command = "copy {{source}} {{peer.host}} {{host}} {{api_token}}"
"#,
        )
        .expect("inspect temporary interactive");

        assert_eq!(detail.name, "temporary-copy");
        assert_eq!(
            detail
                .vars_schema
                .iter()
                .map(|field| (field.name.as_str(), field.kind.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("api_token", "secret"),
                ("peer", "string"),
                ("source", "string"),
            ]
        );
    }

    #[test]
    fn rejects_invalid_unsaved_interactive_content() {
        let error =
            inspect_interactive_template_content("name = [").expect_err("invalid TOML must fail");
        assert_eq!(
            error.kind,
            crate::application::error::ErrorKind::InvalidRequest
        );
        assert!(
            error
                .message
                .contains("invalid interactive command template TOML")
        );
    }
}
