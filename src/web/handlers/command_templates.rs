use crate::application::storage;
use crate::config::content_store::Content;
use crate::domain::template::schema::command_inputs;
use crate::web::error::ApiError;
use crate::web::models::{
    CommandTemplateInspection, CreateTemplateRequest, InspectCommandTemplateRequest,
    InteractiveTemplateVarField, TemplateDetail, TemplateMeta, UpdateTemplateRequest,
};
use crate::web::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};
use std::sync::Arc;

fn inspect_command_template_content(content: &str) -> Result<CommandTemplateInspection, ApiError> {
    Ok(CommandTemplateInspection {
        vars_schema: command_inputs(content)
            .map_err(|error| ApiError::bad_request(error.to_string()))?
            .into_iter()
            .map(InteractiveTemplateVarField::from)
            .collect(),
    })
}

pub async fn inspect_command_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<InspectCommandTemplateRequest>,
) -> Result<Json<CommandTemplateInspection>, ApiError> {
    Ok(Json(inspect_command_template_content(&req.content)?))
}

pub async fn list_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<TemplateMeta>>, ApiError> {
    let _ = state;
    let templates = storage::list_templates().await?;
    Ok(Json(templates))
}

pub async fn get_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_template_name(&name)?;
    let Some(stored) = Content::Command
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request("template not found"));
    };
    Ok(Json(TemplateDetail {
        name: safe_name,
        content: stored.content,
    }))
}

pub async fn create_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_template_name(&req.name)?;
    let created = Content::Command
        .create(&safe_name, &req.content)
        .await
        .map_err(storage::content_error)?;
    if !created {
        return Err(ApiError::bad_request("template already exists"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name,
        content: req.content,
    }))
}

pub async fn update_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpdateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_template_name(&name)?;
    let updated = Content::Command
        .update(&safe_name, &req.content)
        .await
        .map_err(storage::content_error)?;
    if !updated {
        return Err(ApiError::bad_request("template not found"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name,
        content: req.content,
    }))
}

pub async fn delete_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let safe_name = storage::safe_template_name(&name)?;
    Content::Command
        .delete(&safe_name)
        .await
        .map_err(storage::content_error)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_template_inspection_returns_ordered_runtime_fields() {
        let detail = inspect_command_template_content(
            "copy {{source}} {{peer.host}}\nverify {{source}} {{transfer_password}}",
        )
        .unwrap();
        assert_eq!(
            detail
                .vars_schema
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            vec!["peer", "source", "transfer_password"]
        );
        assert_eq!(detail.vars_schema[2].kind, "secret");
    }

    #[test]
    fn command_template_inspection_returns_filtered_and_loop_inputs() {
        let detail = inspect_command_template_content(
            "interface {{ iface }}\n description {{ description | upper }}\n\
             {% if enabled %}{% for vlan in vlans %}vlan {{ vlan.id }}{% endfor %}{% endif %}",
        )
        .unwrap();
        assert_eq!(
            detail
                .vars_schema
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            vec!["description", "enabled", "iface", "vlans"]
        );
        assert_eq!(detail.vars_schema[1].kind, "boolean");
        assert_eq!(detail.vars_schema[3].kind, "json");
    }

    #[test]
    fn command_inspection_preserves_literal_keys_and_unbound_loop() {
        let detail = inspect_command_template_content(
            "{% for row in rows %}{{ loop.index }} {{ row }}{% endfor %} {{ loop }} {{ vars['region.token'] }}",
        ).unwrap();
        assert_eq!(
            detail
                .vars_schema
                .iter()
                .map(|field| (field.name.as_str(), field.kind.as_str()))
                .collect::<Vec<_>>(),
            [
                ("loop", "string"),
                ("region.token", "secret"),
                ("rows", "json")
            ]
        );
    }

    #[test]
    fn command_inspection_recognizes_range_and_optional_inputs() {
        let detail = inspect_command_template_content(
            "{% for i in range(count | default(1)) %}{{ value | default('') }} {{ value }}{% endfor %}",
        ).unwrap();
        assert_eq!(detail.vars_schema.len(), 2);
        assert_eq!(detail.vars_schema[0].kind, "integer");
        assert!(!detail.vars_schema[0].required);
        assert!(detail.vars_schema[1].required);
    }

    #[test]
    fn command_template_inspection_returns_bad_request_for_invalid_syntax() {
        let error = inspect_command_template_content("{{ description | }}").unwrap_err();
        assert_eq!(
            error.kind,
            crate::application::error::ErrorKind::InvalidRequest
        );
        assert!(error.message.contains("Failed to inspect template"));
    }
}
