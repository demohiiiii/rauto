use super::*;

pub(crate) async fn load_json_template_from_input(
    template_name: Option<&str>,
    template_content: Option<&str>,
    inline_value: &Value,
    source: content_store::Content,
    missing_error: &'static str,
) -> Result<Value, ApiError> {
    match (
        template_name
            .map(str::trim)
            .filter(|value| !value.is_empty()),
        template_content
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    ) {
        (Some(name), None) => {
            let safe_name = storage::safe_json_template_name(name)?;
            let stored = source
                .load(&safe_name)
                .await
                .map_err(storage::content_error)?
                .ok_or_else(|| ApiError::bad_request(missing_error))?;
            serde_json::from_str(&stored.content).map_err(ApiError::from)
        }
        (None, Some(content)) => serde_json::from_str(content).map_err(ApiError::from),
        (Some(_), Some(_)) => Err(ApiError::bad_request(
            "use either template_name or template_content",
        )),
        (None, None) => Ok(inline_value.clone()),
    }
}

pub(crate) fn build_json_template_context(
    vars: Value,
    conn: Option<&crate::application::state::ResolvedConnection>,
) -> Value {
    let vars_for_root = vars.clone();
    let mut root = serde_json::Map::new();
    root.insert("vars".to_string(), vars_for_root);
    root.insert(
        "now".to_string(),
        json!({
            "rfc3339": Utc::now().to_rfc3339(),
            "timestamp_ms": Utc::now().timestamp_millis()
        }),
    );
    let mut flattened = serde_json::Map::new();
    if let Some(conn) = conn {
        let mut connection = json!({
            "name": conn.connection_name,
            "host": conn.host,
            "username": conn.username,
            "password": conn.password,
            "port": conn.port,
            "enable_password": conn.enable_password,
            "ssh_security": conn.ssh_security,
            "linux_shell_flavor": conn.linux_shell_flavor,
            "device_profile": conn.device_profile,
            "vars": conn.vars
        });
        if let Some(saved) = &conn.saved {
            connection["saved"] = json!({
                "enabled": saved.enabled,
                "labels": saved.labels,
                "groups": saved.groups,
                "vars": saved.vars
            });
        }
        root.insert("connection".to_string(), connection);

        if let Some(name) = conn.connection_name.as_deref()
            && !name.trim().is_empty()
        {
            flattened.insert("name".to_string(), Value::String(name.to_string()));
            flattened.insert(
                "connection_name".to_string(),
                Value::String(name.to_string()),
            );
        }
        flattened.insert("host".to_string(), Value::String(conn.host.clone()));
        flattened.insert("username".to_string(), Value::String(conn.username.clone()));
        flattened.insert("password".to_string(), Value::String(conn.password.clone()));
        flattened.insert("port".to_string(), Value::Number(conn.port.into()));
        if let Some(value) = conn.enable_password.clone() {
            flattened.insert("enable_password".to_string(), Value::String(value));
        }
        flattened.insert(
            "ssh_security".to_string(),
            Value::String(conn.ssh_security.to_string()),
        );
        if let Some(value) = conn.linux_shell_flavor {
            flattened.insert(
                "linux_shell_flavor".to_string(),
                Value::String(value.to_string()),
            );
        }
        flattened.insert(
            "device_profile".to_string(),
            Value::String(conn.device_profile.clone()),
        );
        if let Some(map) = conn.vars.as_object() {
            for (key, value) in map {
                flattened
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    if let Some(map) = vars.as_object() {
        for (key, value) in map {
            flattened.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in flattened {
        if matches!(key.as_str(), "vars" | "connection" | "now" | "defaults") {
            continue;
        }
        root.insert(key, value);
    }
    Value::Object(root)
}

pub(crate) async fn render_json_template_value(
    input: &Value,
    context: &mut Value,
    renderer: &Renderer<'_>,
    redactor: &mut Redactor,
) -> Result<Value, ApiError> {
    enrich_context_with_connection_refs_from_value(context, input, redactor)
        .await
        .map_err(ApiError::from)?;
    renderer
        .render_json_value(input, context)
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))
}

pub(crate) fn current_connection_param_context(
    conn: &ResolvedConnection,
) -> ConnectionParamContext {
    ConnectionParamContext::new(
        conn.connection_name.as_deref(),
        Some(&conn.host),
        Some(&conn.username),
        Some(&conn.password),
        Some(conn.port),
        conn.enable_password.as_deref(),
        Some(conn.ssh_security),
        conn.linux_shell_flavor,
        Some(&conn.device_profile),
        &conn.vars,
    )
}

pub(crate) async fn resolve_runtime_vars_with_connection(
    vars: Value,
    conn: Option<&ResolvedConnection>,
) -> anyhow::Result<ResolvedRuntimeVars> {
    let context = conn.map(current_connection_param_context);
    resolve_runtime_var_aliases(vars, context).await
}

async fn resolve_template_runtime_vars_with_connection(
    vars: Value,
    conn: Option<&ResolvedConnection>,
) -> Result<ResolvedRuntimeVars, ApiError> {
    if !vars.is_null() && !vars.is_object() {
        return Err(ApiError::bad_request("template vars must be a JSON object"));
    }
    resolve_runtime_vars_with_connection(vars, conn)
        .await
        .map_err(ApiError::from)
}

#[cfg(all(test, feature = "server"))]
pub(crate) use crate::domain::template::redaction::sanitize_rendered_output as sanitize_rendered_output_for_response;

pub(crate) async fn render_commands_with_runtime_context(
    template_name: Option<&str>,
    template_content: Option<&str>,
    vars: Value,
    conn: Option<&ResolvedConnection>,
) -> Result<(String, String, Redactor), ApiError> {
    let template_name = template_name
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let template_content = template_content.filter(|value| !value.trim().is_empty());
    if template_name.is_some() == template_content.is_some() {
        return Err(ApiError::bad_request(
            "use either template or template_content",
        ));
    }

    let ResolvedRuntimeVars {
        values,
        mut redactor,
    } = resolve_template_runtime_vars_with_connection(vars, conn).await?;
    let mut render_context = build_json_template_context(values, conn);
    let rendered = match (template_name, template_content) {
        (Some(name), None) => {
            let stored = content_store::Content::Command
                .load(name)
                .await
                .map_err(storage::content_error)?;
            if let Some(stored) = &stored {
                enrich_context_with_connection_refs_from_template(
                    &mut render_context,
                    &stored.content,
                )
                .await
                .map_err(ApiError::from)?;
            }
            Renderer::with_root(name.to_owned(), stored.map(|item| item.content))
                .render_file(name, render_context.clone())
                .map_err(ApiError::from)?
        }
        (None, Some(content)) => {
            enrich_context_with_connection_refs_from_template(&mut render_context, content)
                .await
                .map_err(ApiError::from)?;
            Renderer::new()
                .render_string(content, render_context.clone())
                .map_err(ApiError::from)?
        }
        _ => unreachable!("template source validation handled above"),
    };
    redactor.include(&render_context);
    let mut masked = rendered.clone();
    redactor.redact(&mut masked);
    Ok((rendered, masked, redactor))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct WebTextfsmParseOptions<'a> {
    pub template_file: Option<&'a str>,
    pub template_content: Option<&'a str>,
    pub enabled: bool,
    pub device_profile: Option<&'a str>,
    pub vendor: Option<&'a str>,
    pub filter_error_rules: bool,
}

impl Default for WebTextfsmParseOptions<'_> {
    fn default() -> Self {
        Self {
            template_file: None,
            template_content: None,
            enabled: false,
            device_profile: None,
            vendor: None,
            filter_error_rules: true,
        }
    }
}

pub(crate) fn parse_textfsm_output_optional(
    output: &str,
    command: &str,
    options: WebTextfsmParseOptions<'_>,
) -> (Option<Value>, Option<String>) {
    if !options.enabled {
        return (None, None);
    }
    let managed_template_content = match options
        .template_file
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(name) => {
            let safe_name = match crate::application::storage::safe_template_name(name) {
                Ok(value) => value,
                Err(_) => {
                    return (
                        None,
                        Some("invalid managed TextFSM template name".to_string()),
                    );
                }
            };
            match custom_textfsm_store::load_template(&safe_name) {
                Ok(Some(template)) => Some(template.content),
                Ok(None) => {
                    return (
                        None,
                        Some(format!("TextFSM template '{safe_name}' not found")),
                    );
                }
                Err(error) => return (None, Some(error.to_string())),
            }
        }
        None => None,
    };
    let parse_options = crate::config::textfsm::ParseOptions {
        template_file: None,
        template_content: options
            .template_content
            .map(str::to_string)
            .or(managed_template_content),
        enabled: options.enabled,
        device_profile: options.device_profile.map(str::to_string),
        vendor: options.vendor.map(str::to_string),
        filter_error_rules: options.filter_error_rules,
    };
    crate::config::textfsm::parse_command_output_optional(output, command, &parse_options)
}

#[cfg(test)]
mod tests {
    use super::{WebTextfsmParseOptions, parse_textfsm_output_optional};

    #[test]
    fn web_textfsm_templates_do_not_accept_host_file_paths() {
        let (parsed, error) = parse_textfsm_output_optional(
            "root:x:0:0",
            "show users",
            WebTextfsmParseOptions {
                template_file: Some("/etc/passwd"),
                enabled: true,
                ..Default::default()
            },
        );

        assert!(parsed.is_none());
        assert_eq!(
            error.as_deref(),
            Some("invalid managed TextFSM template name")
        );
    }
}
