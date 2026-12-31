use crate::application::storage;
use crate::config::content_store::Content;
use crate::domain::template::{json_template, schema};
use crate::template::renderer::Renderer;
use crate::web::error::ApiError;
use crate::web::models::{
    CreateTemplateRequest, InspectJsonTemplateRequest, JsonTemplateDetail, JsonTemplateInspection,
    TemplateDetail, TemplateMeta, TxWorkflowTemplatePreviewRequest,
    TxWorkflowTemplatePreviewResponse, UpdateTemplateRequest,
};
use crate::web::state::AppState;
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::{Value, json};
use std::sync::Arc;

fn normalize_json_template_content(content: &str) -> Result<String, ApiError> {
    json_template::normalize(content).map_err(|error| ApiError::bad_request(error.to_string()))
}

fn inspect_content(content: &str) -> Result<JsonTemplateInspection, ApiError> {
    let inputs = schema::json_inputs(content)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    Ok(JsonTemplateInspection {
        vars_schema: inputs.into_iter().map(Into::into).collect(),
    })
}

pub async fn inspect_json_template(
    Path(name): Path<String>,
    request: Result<Json<InspectJsonTemplateRequest>, JsonRejection>,
) -> impl IntoResponse {
    if name != "inspect" {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    match request {
        Ok(Json(req)) => inspect_content(&req.content).map(Json).into_response(),
        Err(error) => error.into_response(),
    }
}

fn json_detail(name: String, content: String) -> Json<JsonTemplateDetail> {
    let vars_schema = schema::json_inputs(&content)
        .map(|inputs| inputs.into_iter().map(Into::into).collect())
        .unwrap_or_else(|error| {
            let error_kind = if error.is::<serde_json::Error>() { "invalid_json" } else { "invalid_template" };
            tracing::warn!(template_name = %name, error_kind, "Failed to inspect saved JSON template");
            Vec::new()
        });
    Json(JsonTemplateDetail {
        template: TemplateDetail { name, content },
        vars_schema,
    })
}

fn workflow_preview_context(workflow_vars: Value) -> Value {
    let mut context = serde_json::Map::new();
    context.insert("vars".to_string(), workflow_vars.clone());
    if let Some(vars) = workflow_vars.as_object() {
        for (key, value) in vars {
            context.insert(key.clone(), value.clone());
        }
    }
    Value::Object(context)
}

fn render_workflow_preview_value(
    value: Value,
    path: &str,
    context: &Value,
    renderer: &Renderer<'_>,
    unresolved_paths: &mut Vec<String>,
) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let child_path = format!("{}.{}", path, key);
                    (
                        key,
                        render_workflow_preview_value(
                            value,
                            &child_path,
                            context,
                            renderer,
                            unresolved_paths,
                        ),
                    )
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    render_workflow_preview_value(
                        value,
                        &format!("{}[{}]", path, index),
                        context,
                        renderer,
                        unresolved_paths,
                    )
                })
                .collect(),
        ),
        Value::String(text) if text.contains("{{") || text.contains("{%") => {
            let Ok(rendered) = renderer.render_string(&text, context.clone()) else {
                unresolved_paths.push(path.to_string());
                return Value::String(text);
            };
            let trimmed = rendered.trim();
            if trimmed.is_empty() {
                Value::String(rendered)
            } else {
                serde_json::from_str(trimmed).unwrap_or(Value::String(rendered))
            }
        }
        other => other,
    }
}

fn render_workflow_template_preview(
    workflow: Value,
    workflow_vars: Value,
) -> Result<TxWorkflowTemplatePreviewResponse, ApiError> {
    let context = workflow_preview_context(workflow_vars);
    let renderer = Renderer::new();
    let mut unresolved_paths = Vec::new();
    if crate::domain::execution::workflow_template::has_workflow_controls(&workflow) {
        return Ok(match renderer.render_json_value(&workflow, &context) {
            Ok(workflow) => TxWorkflowTemplatePreviewResponse {
                workflow,
                unresolved_paths,
            },
            Err(_) => TxWorkflowTemplatePreviewResponse {
                workflow,
                unresolved_paths: vec!["$.blocks".into()],
            },
        });
    }
    let workflow =
        render_workflow_preview_value(workflow, "$", &context, &renderer, &mut unresolved_paths);
    Ok(TxWorkflowTemplatePreviewResponse {
        workflow,
        unresolved_paths,
    })
}

pub async fn list_tx_block_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<TemplateMeta>>, ApiError> {
    let _ = state;
    let items = storage::list_tx_block_templates().await?;
    Ok(Json(items))
}

pub async fn get_tx_block_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<JsonTemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let Some(stored) = Content::TxBlock
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request("tx block template not found"));
    };
    Ok(json_detail(safe_name, stored.content))
}

pub async fn create_tx_block_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&req.name)?;
    let content = normalize_json_template_content(&req.content)?;
    let created = Content::TxBlock
        .create(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !created {
        return Err(ApiError::bad_request("tx block template already exists"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn update_tx_block_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpdateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let content = normalize_json_template_content(&req.content)?;
    let updated = Content::TxBlock
        .update(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !updated {
        return Err(ApiError::bad_request("tx block template not found"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn delete_tx_block_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    Content::TxBlock
        .delete(&safe_name)
        .await
        .map_err(storage::content_error)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_tx_workflow_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<TemplateMeta>>, ApiError> {
    let _ = state;
    let items = storage::list_tx_workflow_templates().await?;
    Ok(Json(items))
}

pub async fn get_tx_workflow_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<JsonTemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let Some(stored) = Content::TxWorkflow
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request("tx workflow template not found"));
    };
    Ok(json_detail(safe_name, stored.content))
}

pub async fn preview_tx_workflow_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<TxWorkflowTemplatePreviewRequest>,
) -> Result<Json<TxWorkflowTemplatePreviewResponse>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let Some(stored) = Content::TxWorkflow
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request("tx workflow template not found"));
    };
    let workflow = serde_json::from_str(&stored.content).map_err(ApiError::from)?;
    Ok(Json(render_workflow_template_preview(
        workflow,
        req.workflow_vars,
    )?))
}

pub async fn create_tx_workflow_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&req.name)?;
    let content = normalize_json_template_content(&req.content)?;
    let created = Content::TxWorkflow
        .create(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !created {
        return Err(ApiError::bad_request("tx workflow template already exists"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn update_tx_workflow_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpdateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let content = normalize_json_template_content(&req.content)?;
    let updated = Content::TxWorkflow
        .update(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !updated {
        return Err(ApiError::bad_request("tx workflow template not found"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn delete_tx_workflow_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    Content::TxWorkflow
        .delete(&safe_name)
        .await
        .map_err(storage::content_error)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_orchestration_templates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<TemplateMeta>>, ApiError> {
    let _ = state;
    let items = storage::list_orchestration_templates().await?;
    Ok(Json(items))
}

pub async fn get_orchestration_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<JsonTemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let Some(stored) = Content::Orchestration
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
    else {
        return Err(ApiError::bad_request("orchestration template not found"));
    };
    Ok(json_detail(safe_name, stored.content))
}

pub async fn create_orchestration_template(
    State(_state): State<Arc<AppState>>,
    Json(req): Json<CreateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&req.name)?;
    let content = normalize_json_template_content(&req.content)?;
    let created = Content::Orchestration
        .create(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !created {
        return Err(ApiError::bad_request(
            "orchestration template already exists",
        ));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn update_orchestration_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<UpdateTemplateRequest>,
) -> Result<Json<TemplateDetail>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    let content = normalize_json_template_content(&req.content)?;
    let updated = Content::Orchestration
        .update(&safe_name, &content)
        .await
        .map_err(storage::content_error)?;
    if !updated {
        return Err(ApiError::bad_request("orchestration template not found"));
    }
    Ok(Json(TemplateDetail {
        name: safe_name.clone(),
        content,
    }))
}

pub async fn delete_orchestration_template(
    State(_state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let safe_name = storage::safe_json_template_name(&name)?;
    Content::Orchestration
        .delete(&safe_name)
        .await
        .map_err(storage::content_error)?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(content: &str) -> Vec<(String, String, bool)> {
        inspect_content(content)
            .unwrap()
            .vars_schema
            .into_iter()
            .map(|field| (field.name, field.kind, field.required))
            .collect()
    }

    #[test]
    fn nested_inputs_keep_literal_keys_and_require_the_parent_of_a_default() {
        let source = r#"{
            "name":"{{ vars['site.name'] }} {{ vars.site.name }} {{ vars['region.token'] }}",
            "timeout":"{{ vars.settings.delay | default(10) }}",
            "command":"{{ vars.devices[0] }} {{ vars.peers[index] }} {{ ports[1:] }} {{ vars['flat.key'] | default('') }}",
            "blocks":[{"kind":"choice", "condition":"vars.flags.enabled", "then":[]}]
        }"#;
        assert_eq!(
            inputs(source),
            [
                ("site.name", "string", true),
                ("site", "json", true),
                ("region.token", "secret", true),
                ("settings", "json", true),
                ("devices", "json", true),
                ("peers", "json", true),
                ("index", "string", true),
                ("ports", "json", true),
                ("flat.key", "string", false),
                ("flags", "json", true),
            ]
            .map(|(name, kind, required)| (name.into(), kind.into(), required))
        );
    }

    #[test]
    fn field_types_follow_runtime_inputs_not_filter_results() {
        let source = r#"{
            "rollback_on_stage_failure":"{{ undo }}",
            "rollback_completed_stages_on_failure":"{{ undo_previous }}",
            "multiline_mode":"{{ line_mode | default('whole') }}",
            "timeout":"{{ vars.commands | length }}",
            "command":"{{ names | join(',') }} {{ vars.ports | list }} {{ limit }}",
            "max_parallel":"{{ limit }}", "fail_fast":"{{ label | upper }}"
        }"#;
        let schema = inspect_content(source).unwrap().vars_schema;
        assert_eq!(schema[2].options, ["split_lines", "whole"]);
        assert_eq!(
            inputs(source),
            [
                ("undo", "boolean", true),
                ("undo_previous", "boolean", true),
                ("line_mode", "string", false),
                ("commands", "json", true),
                ("names", "json", true),
                ("ports", "json", true),
                ("limit", "integer", true),
                ("label", "string", true),
            ]
            .map(|(name, kind, required)| (name.into(), kind.into(), required))
        );
        for mixed in [
            r#"{"timeout":"{{ x }}","fail_fast":"{{ x }}"}"#,
            r#"{"fail_fast":"{{ x }}","timeout":"{{ x }}"}"#,
        ] {
            assert_eq!(inputs(mixed), [("x".into(), "json".into(), true)]);
        }
    }

    #[test]
    fn only_control_bodies_bind_loop_names_and_only_nodes_interpret_kind() {
        let source = r#"{
            "blocks":[{"kind":"loop", "name":"{{ ignored }}", "iterations":"vars.rows", "steps":[
                {"kind":"choice", "name":"{{ diagnostic }}", "condition":"item.active", "then":[
                    {"command":"{{ vars.item }} {{ loop.index }} {{ vars.loop }}"}
                ], "else":[{"kind":"loop","iterations":"vars.backup","steps":[{"name":"{{ loop.index }}"}]}]}
            ]}],
            "workflow_vars":{"kind":"choice","condition":"static", "branches":[{"condition":"{{ outer }}"}],
                "steps":[{"kind":"loop","iterations":"literal"}], "timeout":"{{ ordinary }}"},
            "name":"{{ loop }} {{ item }}"
        }"#;
        assert_eq!(
            inputs(source),
            [
                ("rows", "json"),
                ("loop", "string"),
                ("backup", "json"),
                ("outer", "string"),
                ("ordinary", "string"),
                ("item", "string"),
            ]
            .map(|(name, kind)| (name.into(), kind.into(), true))
        );
        assert!(inputs(r#"{"blocks":[{"kind":"loop","iterations":"2","steps":[{"command":"{{ loop.index }}"}]}]}"#).is_empty());
    }

    #[test]
    fn workflow_inputs_follow_source_order_and_keep_child_scopes_separate() {
        let source = r#"{
            "name":"deploy-{{ vars.release }}", "fail_fast":"{{ vars.fail_fast }}",
            "blocks":[{"kind":"loop", "iterations":"vars.vlans", "item_variable":"vlan",
                "blocks":[{"name":"{{ vlan.id }}-{{ loop.index }}-{{ vars.vlan.id }}",
                    "steps":[{"kind":"choice", "branches":[{"condition":"vars.enable_l3",
                        "steps":[{"run":{"command":"interface Vlan{{ vlan.id }} {{ connection.host }} {{ api_token }}"}}]
                    }],"else":[]}]}]},
                {"tx_block_template_name":"precheck",
                 "tx_block_template_content":"{\"name\":\"{{ local_only }}\"}",
                 "tx_block_template_vars":{"target_vrf":"{{ vars.vrf_name }}"}}]
        }"#;
        let expected = [
            ("release", "string"),
            ("fail_fast", "boolean"),
            ("vlans", "json"),
            ("enable_l3", "boolean"),
            ("api_token", "secret"),
            ("vrf_name", "string"),
        ]
        .map(|(name, kind)| (name.to_owned(), kind.to_owned(), true));
        assert_eq!(inputs(source), expected);
        assert_eq!(
            inputs(&normalize_json_template_content(source).unwrap()),
            expected
        );
    }

    #[test]
    fn orchestration_inputs_include_only_unbound_outer_values() {
        let source = r#"{
            "targets":"{{ vars.targets }}", "max_parallel":"{{ workers | default(3) }}",
            "jobs":[{"workflow_template_name":"common", "workflow_vars":{"role":"{{ vars.host }}"}},
            {"workflow":{"blocks":[{"kind":"loop", "iterations":"range(vars.count)", "blocks":[
                {"kind":"loop", "iterations":"vars.item.children", "item_variable":"entry", "steps":[
                    {"kind":"choice", "condition":"not vars.skip and entry.ready", "then":[
                        {"command":"{{ host }}{{ username }}{{ connection.host }}{{ now }}{{ defaults.mode }}{{ vars['username'] }}{{ item }}{{ vars.entry }}"}
                    ], "else":[{"command":"{{ vars.private_key | default('') }}"}]}
                ]}
            ]}, {"name":"{{ item }} {{ vars.entry }} {{ workers | default(2) }}"}]}}]
        }"#;
        assert_eq!(
            inputs(source),
            [
                ("targets", "json", true),
                ("workers", "integer", false),
                ("host", "string", true),
                ("count", "integer", true),
                ("skip", "boolean", true),
                ("username", "string", true),
                ("private_key", "secret", false),
                ("item", "string", true),
                ("entry", "string", true),
            ]
            .map(|(name, kind, required)| (name.into(), kind.into(), required))
        );
    }

    #[test]
    fn jinja_locals_defaults_and_expression_roles_are_per_use() {
        let source = r#"{
            "command":"{% set prefix = vars.prefix | default(fallback) %}{% for x in interfaces %}{% if enabled %}{{ prefix }} {{ x }} {{ loop.index }}{% endif %}{% endfor %}{{ vars.passphrase }} {{ enabled }} {{ fallback | default('') }}",
            "timeout_secs":"{{ vars.timeout | default(5) }}",
            "patterns":"prefix-{{ pattern }}",
            "record_input":"{{ vars.record }}",
            "steps":[{"kind":"choice", "condition":"vars.platform == 'ios'", "then":[], "else":[]}]
        }"#;
        assert_eq!(
            inputs(source),
            [
                ("prefix", "string", false),
                ("fallback", "string", true),
                ("interfaces", "json", true),
                ("enabled", "string", true),
                ("passphrase", "secret", true),
                ("timeout", "integer", false),
                ("pattern", "string", true),
                ("record", "boolean", true),
                ("platform", "string", true),
            ]
            .map(|(name, kind, required)| (name.into(), kind.into(), required))
        );
    }

    #[test]
    fn workflow_preview_renders_vars_and_preserves_connection_expressions() {
        let source = json!({
            "name": "deploy-{{ version }}",
            "blocks": [{
                "name": "{{ connection.name }}",
                "steps": [{
                    "run": {
                        "kind": "command",
                        "mode": "User",
                        "command": "copy image-{{ version }} {{ connection.host }}"
                    }
                }]
            }]
        });

        let preview = render_workflow_template_preview(source, json!({"version": "17.9"}))
            .expect("workflow preview");

        assert_eq!(preview.workflow["name"], "deploy-17.9");
        assert_eq!(
            preview.workflow["blocks"][0]["name"],
            "{{ connection.name }}"
        );
        assert_eq!(
            preview.workflow["blocks"][0]["steps"][0]["run"]["command"],
            "copy image-{{ version }} {{ connection.host }}"
        );
        assert_eq!(
            preview.unresolved_paths,
            vec![
                "$.blocks[0].name".to_string(),
                "$.blocks[0].steps[0].run.command".to_string()
            ]
        );
    }

    #[test]
    fn workflow_preview_expands_controls_and_reports_unresolved_control_vars() {
        let source = json!({"name":"preview","fail_fast":true,"blocks":[
            {"kind":"loop","iterations":"vars.count","blocks":[
                {"kind":"choice","condition":"item == 0","then":[{"name":"first"}],"else":[{"name":"other-{{ loop.index }}"}]}
            ]}
        ]});
        let preview = render_workflow_template_preview(source.clone(), json!({"count":2})).unwrap();
        assert_eq!(
            preview.workflow["blocks"],
            json!([{"name":"first"},{"name":"other-2"}])
        );
        assert!(preview.unresolved_paths.is_empty());
        let unresolved = render_workflow_template_preview(source.clone(), json!({})).unwrap();
        assert_eq!(unresolved.workflow, source);
        assert_eq!(unresolved.unresolved_paths, vec!["$.blocks"]);
    }

    #[test]
    fn workflow_preview_coerces_rendered_json_scalars() {
        let source = json!({
            "name": "preview",
            "blocks": [],
            "fail_fast": "{{ fail_fast }}"
        });

        let preview = render_workflow_template_preview(source, json!({"fail_fast": true}))
            .expect("workflow preview");

        assert_eq!(preview.workflow["fail_fast"], true);
        assert!(preview.unresolved_paths.is_empty());
    }
}
