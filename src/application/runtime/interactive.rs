use crate::config::interactive_template::cisco_like_copy_interactive_template;
const BUILTIN_FLOW_TEMPLATE_PREFIX: &str = "builtin:";
const BUILTIN_FLOW_TEMPLATE_CISCO_LIKE_COPY: &str = "cisco-like-copy";
pub(crate) fn normalize_builtin_interactive_template_name(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('_', "-")
}

pub(crate) fn parse_builtin_interactive_template_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed
        .get(..BUILTIN_FLOW_TEMPLATE_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(BUILTIN_FLOW_TEMPLATE_PREFIX))
    {
        return None;
    }
    let suffix = trimmed
        .get(BUILTIN_FLOW_TEMPLATE_PREFIX.len()..)
        .unwrap_or("");
    let normalized = normalize_builtin_interactive_template_name(suffix);
    (!normalized.is_empty()).then_some(normalized)
}

pub(crate) fn builtin_interactive_template_by_name(name: &str) -> Option<InteractiveTemplate> {
    let normalized = normalize_builtin_interactive_template_name(name);
    match normalized.as_str() {
        BUILTIN_FLOW_TEMPLATE_CISCO_LIKE_COPY => {
            let mut template = cisco_like_copy_interactive_template().ok()?;
            template.name = BUILTIN_FLOW_TEMPLATE_CISCO_LIKE_COPY.to_string();
            Some(template)
        }
        _ => None,
    }
}

use super::context::current_connection_param_context;
use super::*;

async fn load_interactive_template_form(name: &str) -> Result<InteractiveTemplate, ApiError> {
    if let Some(builtin_name) = parse_builtin_interactive_template_token(name) {
        return builtin_interactive_template_by_name(&builtin_name).ok_or_else(|| {
            ApiError::bad_request("builtin interactive command template not found")
        });
    }
    let safe_name = storage::safe_interactive_template_name(name)?;
    let stored = content_store::Content::Interactive
        .load(&safe_name)
        .await
        .map_err(storage::content_error)?
        .ok_or_else(|| ApiError::bad_request("interactive command template not found"))?;
    parse_interactive_template(&stored.content, Some(&safe_name)).map_err(ApiError::from)
}

pub(crate) async fn load_interactive_template_from_input(
    template_name: Option<&str>,
    builtin_template_name: Option<&str>,
    content: Option<&str>,
    inline_name: &str,
) -> Result<InteractiveTemplate, ApiError> {
    let template_name = template_name
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let builtin_template_name = builtin_template_name
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let content = content.map(str::trim).filter(|value| !value.is_empty());

    match (template_name, builtin_template_name, content) {
        (Some(_), Some(_), _) => Err(ApiError::bad_request(
            "use either template_name or builtin_template_name for interactive command execution",
        )),
        (Some(_), None, Some(_)) | (None, Some(_), Some(_)) => Err(ApiError::bad_request(
            "use either template_name/builtin_template_name or content for interactive command execution",
        )),
        (Some(name), None, None) => load_interactive_template_form(name).await,
        (None, Some(name), None) => builtin_interactive_template_by_name(name)
            .ok_or_else(|| ApiError::bad_request("builtin interactive command template not found")),
        (None, None, Some(content)) => {
            let mut template = parse_interactive_template(content, None)
                .map_err(|error| ApiError::bad_request(error.to_string()))?;
            if template.name.trim().is_empty() {
                template.name = inline_name.to_string();
            }
            Ok(template)
        }
        (None, None, None) => Err(ApiError::bad_request(
            "interactive command execution requires template_name, builtin_template_name, or content",
        )),
    }
}

pub(crate) async fn resolve_interactive_connection_vars(
    template: &InteractiveTemplate,
    vars: Value,
    conn: &ResolvedConnection,
) -> Result<ResolvedRuntimeVars, ApiError> {
    resolve_interactive_runtime_vars(template, vars, Some(current_connection_param_context(conn)))
        .await
        .map_err(ApiError::from)
}

pub(crate) async fn checked_interactive_flow(
    flow: rneter::session::CommandFlow,
    context: &str,
) -> Result<rneter::session::CommandFlow, ApiError> {
    let concrete = flow
        .expand_multiline()
        .map_err(|_| ApiError::bad_request("Invalid interactive command sequence"))?;
    if concrete.steps.is_empty() {
        return Err(ApiError::bad_request("interactive command has no steps"));
    }
    command_blacklist::ensure_commands_allowed(
        concrete.steps.iter().map(|step| step.command.as_str()),
        context,
    )
    .await
    .map_err(ApiError::command_policy)?;
    Ok(concrete)
}

#[cfg(feature = "server")]
pub(crate) async fn render_interactive(
    request: crate::interfaces::api::models::RenderInteractiveRequest,
) -> Result<rneter::session::CommandFlow, ApiError> {
    let template = load_interactive_template_from_input(
        request.template_name.as_deref(),
        request.builtin_template_name.as_deref(),
        request.content.as_deref(),
        "inline_interactive",
    )
    .await
    .map_err(|error| match error.kind {
        crate::application::error::ErrorKind::InvalidRequest => {
            ApiError::bad_request("Invalid interactive template or template selection")
        }
        _ => ApiError::internal("Cannot load interactive template"),
    })?;
    let mode = resolve_interactive_runtime_default_mode(
        None,
        template.operation.mode.as_deref(),
        request.default_mode.as_deref().unwrap_or_default().trim(),
    );
    let flow = template
        .to_execution_sequence(&build_interactive_runtime(mode, request.vars))
        .map_err(|_| ApiError::bad_request("Invalid or missing interactive template variables"))?;
    if flow.steps.iter().any(|step| step.mode.trim().is_empty()) {
        return Err(ApiError::bad_request(
            "A template mode or default_mode is required",
        ));
    }
    checked_interactive_flow(flow.clone(), "interactive command").await?;
    Ok(flow)
}
