use crate::config::connection_resolver::{ResolvedConnection, named_connection};
use crate::domain::template::redaction::Redactor;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const RESERVED_ROOTS: &[&str] = &[
    "vars",
    "connection",
    "now",
    "defaults",
    "loop",
    "self",
    "super",
    "true",
    "false",
    "none",
];

pub async fn enrich_context_with_connection_refs_from_template(
    context: &mut Value,
    template_text: &str,
) -> Result<()> {
    let roots = extract_connection_roots_from_template(template_text)?;
    enrich_context_with_connection_roots(context, &roots, &mut Redactor::default()).await
}

pub async fn enrich_context_with_connection_refs_from_value(
    context: &mut Value,
    template_value: &Value,
    redactor: &mut Redactor,
) -> Result<()> {
    let mut roots = BTreeSet::new();
    collect_connection_roots_from_value(template_value, &mut roots)?;
    enrich_context_with_connection_roots(context, &roots, redactor).await
}

async fn enrich_context_with_connection_roots(
    context: &mut Value,
    roots: &BTreeSet<String>,
    redactor: &mut Redactor,
) -> Result<()> {
    let Some(map) = context.as_object_mut() else {
        return Ok(());
    };
    for root in roots {
        if map.contains_key(root) {
            continue;
        }
        let Some(saved) = named_connection(root).await? else {
            continue;
        };
        let value = saved_connection_to_value(root, &saved);
        redactor.include(&value);
        map.insert(root.clone(), value);
    }
    Ok(())
}

fn saved_connection_to_value(name: &str, saved: &ResolvedConnection) -> Value {
    json!({
        "name": name,
        "connection_name": name,
        "host": saved.host,
        "username": saved.username,
        "password": saved.password,
        "port": saved.port,
        "enable_password": saved.enable_password,
        "ssh_security": saved.ssh_security,
        "linux_shell_flavor": saved.linux_shell_flavor,
        "device_profile": saved.device_profile,
        "enabled": saved.enabled,
        "labels": saved.labels,
        "groups": saved.groups,
        "vars": saved.vars
    })
}

fn collect_connection_roots_from_value(value: &Value, out: &mut BTreeSet<String>) -> Result<()> {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if key == "tx_block_template_content" {
                    continue;
                }
                if matches!(key.as_str(), "steps" | "blocks") && value["kind"] == "loop" {
                    let mut nested = BTreeSet::new();
                    collect_connection_roots_from_value(item, &mut nested)?;
                    nested.remove(value["item_variable"].as_str().unwrap_or("item"));
                    out.extend(nested);
                } else {
                    collect_connection_roots_from_value(item, out)?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_connection_roots_from_value(item, out)?;
            }
        }
        Value::String(text) if text.contains("{{") || text.contains("{%") => {
            out.extend(extract_connection_roots_from_template(text)?);
        }
        _ => {}
    }
    Ok(())
}

fn extract_connection_roots_from_template(template_text: &str) -> Result<BTreeSet<String>> {
    let references = crate::Renderer::new().undeclared_variables(template_text)?;
    Ok(references
        .iter()
        .filter_map(|path| path.split_once('.'))
        .filter(|(root, _)| !RESERVED_ROOTS.contains(root))
        .map(|(root, _)| root.to_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::extract_connection_roots_from_template;

    #[test]
    fn extracts_named_connection_roots() {
        let roots = extract_connection_roots_from_template(
            r#"
            {{ edge94.host }}
            {% if vars.peer_host %}{{ edge95.password }}{% endif %}
            {{ connection.host }}
            {% for device in vars.devices %}{{ device.name }}{% endfor %}
            {{ 'literal.name' }} {# {{ ignored.host }} #}
            "#,
        )
        .unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots.contains("edge94"));
        assert!(roots.contains("edge95"));
        assert!(!roots.contains("vars"));
        assert!(!roots.contains("connection"));
    }
}
