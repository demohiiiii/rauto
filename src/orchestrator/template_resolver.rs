use super::TxWorkflowAction;
use crate::EffectiveConnection;
use crate::application::runtime::{
    build_json_template_context, resolve_runtime_vars_with_connection,
};
use crate::config::content_store;
use crate::config::template_connection_refs::enrich_context_with_connection_refs_from_value;
use crate::domain::template::redaction::Redactor;
use crate::template::renderer::Renderer;
use anyhow::{Context, Result, anyhow};
use rneter::session::{TxBlock, TxWorkflow};
use serde_json::Value;

#[derive(Debug, serde::Deserialize)]
struct TxWorkflowBlockTemplateRefPayload {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    fail_fast: Option<bool>,
    #[serde(default)]
    tx_block_template_name: Option<String>,
    #[serde(default)]
    tx_block_template_content: Option<String>,
    #[serde(default)]
    tx_block_template_vars: Value,
}

pub(super) async fn load_workflow_preview(
    action: &TxWorkflowAction,
    conn: &EffectiveConnection,
) -> Result<TxWorkflow> {
    let mut redactor = Redactor::default();
    let workflow = load_workflow(action, conn, &mut redactor).await?;
    workflow.validate()?;
    let mut value = serde_json::to_value(workflow)?;
    crate::config::session_recording::redact_authentication_json(
        &mut value,
        &conn.auth,
        conn.enable_password.as_deref(),
    );
    redactor.include(&value);
    redactor.redact_json(&mut value);
    serde_json::from_value(value).map_err(Into::into)
}

pub(super) async fn load_workflow(
    action: &TxWorkflowAction,
    conn: &EffectiveConnection,
    redactor: &mut Redactor,
) -> Result<TxWorkflow> {
    redactor.include(&build_json_template_context(conn.vars.clone(), Some(conn)));
    let mut workflow_value = if let Some(name) = action
        .workflow_template_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let content = load_tx_workflow_template_content(name).await?;
        let source: Value = serde_json::from_str(&content)
            .with_context(|| format!("failed to parse tx workflow template '{}'", name))?;
        render_json_template_source(&source, action.workflow_vars.clone(), conn, None, redactor)
            .await?
    } else if let Some(value) = &action.workflow {
        if crate::domain::execution::workflow_template::has_workflow_controls(value) {
            let context = action.inline_template_context.as_ref();
            let vars = context.map_or(Value::Null, |context| context.vars.clone());
            render_json_template_source(value, vars, conn, context, redactor).await?
        } else {
            value.clone()
        }
    } else {
        return Err(anyhow!("workflow or workflow_template_name is required"));
    };
    workflow_value =
        resolve_tx_workflow_blocks_from_templates(workflow_value, conn, redactor).await?;
    serde_json::from_value(workflow_value).map_err(Into::into)
}

async fn resolve_tx_workflow_blocks_from_templates(
    workflow: Value,
    conn: &EffectiveConnection,
    redactor: &mut Redactor,
) -> Result<Value> {
    let mut root = match workflow {
        Value::Object(map) => map,
        other => return Ok(other),
    };
    let blocks = root
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if blocks.is_empty() {
        return Ok(Value::Object(root));
    }

    let mut resolved_blocks = Vec::with_capacity(blocks.len());
    for block in blocks {
        let Some(block_obj) = block.as_object() else {
            resolved_blocks.push(block);
            continue;
        };
        let has_template_name = block_obj
            .get("tx_block_template_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let has_template_content = block_obj
            .get("tx_block_template_content")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        if !has_template_name && !has_template_content {
            resolved_blocks.push(block);
            continue;
        }

        let block_ref: TxWorkflowBlockTemplateRefPayload =
            serde_json::from_value(Value::Object(block_obj.clone()))?;
        let mut tx_block = resolve_tx_block_from_template_source(
            block_ref.tx_block_template_name.as_deref(),
            block_ref.tx_block_template_content.as_deref(),
            block_ref.tx_block_template_vars,
            conn,
            redactor,
        )
        .await?;
        if let Some(name) = block_ref.name.filter(|value| !value.trim().is_empty()) {
            tx_block.name = name;
        }
        if let Some(fail_fast) = block_ref.fail_fast {
            tx_block.fail_fast = fail_fast;
        }
        tx_block.validate()?;
        resolved_blocks.push(serde_json::to_value(&tx_block)?);
    }

    root.insert("blocks".to_string(), Value::Array(resolved_blocks));
    Ok(Value::Object(root))
}

async fn resolve_tx_block_from_template_source(
    template_name: Option<&str>,
    template_content: Option<&str>,
    template_vars: Value,
    conn: &EffectiveConnection,
    redactor: &mut Redactor,
) -> Result<TxBlock> {
    let source = load_tx_block_template_source_value(template_name, template_content).await?;
    let rendered_value =
        render_json_template_source(&source, template_vars, conn, None, redactor).await?;
    serde_json::from_value(rendered_value).map_err(Into::into)
}

async fn load_tx_block_template_source_value(
    template_name: Option<&str>,
    template_content: Option<&str>,
) -> Result<Value> {
    match (
        template_name
            .map(str::trim)
            .filter(|value| !value.is_empty()),
        template_content
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    ) {
        (Some(name), None) => {
            let content = load_tx_block_template_content(name).await?;
            serde_json::from_str(&content)
                .with_context(|| format!("failed to parse tx block template '{}'", name))
        }
        (None, Some(content)) => {
            serde_json::from_str(content).context("failed to parse tx_block_template_content")
        }
        (Some(_), Some(_)) => Err(anyhow!(
            "use either tx_block_template_name or tx_block_template_content"
        )),
        (None, None) => Err(anyhow!(
            "tx block template source requires tx_block_template_name or tx_block_template_content"
        )),
    }
}

async fn load_tx_block_template_content(name: &str) -> Result<String> {
    let safe_name = name.trim();
    if safe_name.is_empty() {
        return Err(anyhow!("tx block template name is required"));
    }
    content_store::Content::TxBlock
        .load(safe_name)
        .await
        .map_err(|_| anyhow!("Unable to load tx block template"))?
        .map(|item| item.content)
        .ok_or_else(|| anyhow!("tx block template '{}' not found", safe_name))
}

async fn load_tx_workflow_template_content(name: &str) -> Result<String> {
    let safe_name = name.trim();
    if safe_name.is_empty() {
        return Err(anyhow!("tx workflow template name is required"));
    }
    content_store::Content::TxWorkflow
        .load(safe_name)
        .await
        .map_err(|_| anyhow!("Unable to load tx workflow template"))?
        .map(|item| item.content)
        .ok_or_else(|| anyhow!("tx workflow template '{}' not found", safe_name))
}

async fn render_json_template_source(
    source: &Value,
    vars: Value,
    conn: &EffectiveConnection,
    plan_context: Option<&crate::domain::orchestration::template::InlineWorkflowTemplateContext>,
    redactor: &mut Redactor,
) -> Result<Value> {
    let mut resolved_vars = resolve_runtime_vars_with_connection(vars, Some(conn)).await?;
    let mut context = build_json_template_context(resolved_vars.values, Some(conn));
    if let Some(plan_context) = plan_context {
        if let Some(now) = &plan_context.now {
            context["now"] = now.clone();
        }
        if let Some(defaults) = &plan_context.defaults {
            context["defaults"] = defaults.clone();
        }
    }
    enrich_context_with_connection_refs_from_value(
        &mut context,
        source,
        &mut resolved_vars.redactor,
    )
    .await?;
    let renderer = Renderer::new();
    redactor.merge(resolved_vars.redactor);
    redactor.include(&context);
    renderer.render_json_value(source, &context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ssh_security::SshSecurityProfile;
    use serde_json::json;

    fn connection(host: &str, role: &str) -> EffectiveConnection {
        EffectiveConnection {
            engine: crate::Engine::default(),
            saved: None,
            connection_name: None,
            keep_alive: None,
            credential_id: None,
            host: host.into(),
            username: "admin".into(),
            password: "test".into(),
            auth: rneter::session::SshAuthMethod::password("test"),
            port: 22,
            connect_timeout_secs: None,
            enable_password: None,
            ssh_security: SshSecurityProfile::Balanced,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: "linux".into(),
            vars: json!({"role":role}),
            force_autodetect: false,
            retry_policy: Default::default(),
        }
    }

    #[tokio::test]
    async fn preview_resolves_block_template_vars_and_masks_secrets_without_changing_execution() {
        let block = json!({
            "name":"reusable", "fail_fast":true, "rollback_policy":"per_step",
            "steps":[{
                "run":{"kind":"command", "mode":"Root,User", "command":"send {{ vars.api_token }} to {{ connection.host }}"},
                "rollback":{"kind":"command", "mode":"Root,User", "command":"undo {{ vars.api_token }}"}
            }]
        });
        let action = TxWorkflowAction {
            workflow: Some(
                json!({"name":"template-preview", "fail_fast":true, "blocks":[{
                    "tx_block_template_content":serde_json::to_string(&block).unwrap(),
                    "tx_block_template_vars":{"api_token":"private\ntoken"}
                }]}),
            ),
            workflow_template_name: None,
            workflow_vars: Value::Null,
            inline_template_context: None,
        };
        let conn = connection("192.0.2.10", "edge");
        let mut redactor = Redactor::default();
        let actual =
            serde_json::to_value(load_workflow(&action, &conn, &mut redactor).await.unwrap())
                .unwrap();
        assert_eq!(redactor.masked("send private\ntoken".into()), "send ******");
        let preview =
            serde_json::to_value(load_workflow_preview(&action, &conn).await.unwrap()).unwrap();
        assert_eq!(
            actual["blocks"][0]["steps"][0]["run"]["command"],
            "send private\ntoken to 192.0.2.10"
        );
        assert_eq!(
            preview["blocks"][0]["steps"][0]["run"]["command"],
            "send ****** to 192.0.2.10"
        );
        assert_eq!(
            preview["blocks"][0]["steps"][0]["rollback"]["command"],
            "undo ******"
        );
    }

    #[tokio::test]
    async fn block_template_controls_use_their_own_scope_when_the_plan_is_rendered() {
        let block = json!({"name":"block", "fail_fast":true, "rollback_policy":"per_step", "steps":[
            {"kind":"loop", "iterations":"vars.commands", "steps":[{
                "run":{"kind":"command", "mode":"User", "command":"{{ item }} {{ connection.host }}"},
                "rollback":{"kind":"command", "mode":"User", "command":"undo {{ vars.item }}"}
            }]}
        ]});
        let source = json!({"name":"plan", "stages":[{"name":"stage", "strategy":"serial", "jobs":[{
            "strategy":"serial", "targets":["target"], "action":{"kind":"tx_workflow", "workflow":{
                "name":"workflow", "fail_fast":true, "blocks":[{
                    "tx_block_template_content":serde_json::to_string(&block).unwrap(),
                    "tx_block_template_vars":{"commands":"{{ vars.commands }}"}
                }]
            }}
        }]}]});
        let plan = Renderer::new()
            .render_orchestration_plan(&source, &json!({"vars":{"commands":["first", "second"]}}))
            .unwrap();
        let super::super::OrchestrationAction::TxWorkflow(action) = &plan.stages[0].jobs[0].action;
        let workflow = load_workflow(
            action,
            &connection("target", "edge"),
            &mut Redactor::default(),
        )
        .await
        .unwrap();
        let value = serde_json::to_value(workflow).unwrap();
        assert_eq!(value["blocks"].as_array().unwrap().len(), 1);
        assert_eq!(value["blocks"][0]["steps"].as_array().unwrap().len(), 2);
        assert_eq!(
            value["blocks"][0]["steps"][0]["run"]["command"],
            "first target"
        );
        assert_eq!(
            value["blocks"][0]["steps"][1]["rollback"]["command"],
            "undo second"
        );
    }

    #[tokio::test]
    async fn inline_controls_use_each_target_context_and_keep_plan_vars() {
        let block = |name: &str, command: &str| {
            json!({
                "name":name, "rollback_policy":"none", "fail_fast":true,
                "steps":[{"run":{"kind":"command", "mode":"User", "command":command}}]
            })
        };
        let source = json!({"name":"plan", "stages":[{"name":"stage", "strategy":"serial", "jobs":[{
            "strategy":"serial", "targets":["target-a","target-b"], "action":{"kind":"tx_workflow", "workflow":{
                "name":"workflow", "fail_fast":true, "blocks":[
                    {"kind":"loop", "iterations":"vars.commands", "blocks":[
                        block("iteration-{{ loop.index }}", "{{ item }} {{ connection.host }} {{ role }}")
                    ]},
                    {"kind":"choice", "branches":[{
                        "condition":"connection.host == 'target-a'", "blocks":[block("a", "show a")]
                    }], "else":[block("b", "show b")]}
                ]
            }}
        }]}]});
        for global_connection in [None, Some(json!({"host":"target-a"}))] {
            let mut context = json!({"vars":{"commands":["echo first","echo second"]}});
            if let Some(connection) = global_connection {
                context["connection"] = connection;
                context["host"] = json!("target-a");
                context["role"] = json!("global-role");
            }
            let plan = Renderer::new()
                .render_orchestration_plan(&source, &context)
                .unwrap();
            let super::super::OrchestrationAction::TxWorkflow(action) =
                &plan.stages[0].jobs[0].action;
            for (host, role, selected) in [
                ("target-a", "edge", "show a"),
                ("target-b", "core", "show b"),
            ] {
                let workflow =
                    load_workflow(action, &connection(host, role), &mut Redactor::default())
                        .await
                        .unwrap();
                workflow.validate().unwrap();
                let rendered = serde_json::to_value(workflow).unwrap();
                assert_eq!(rendered["blocks"].as_array().unwrap().len(), 3);
                assert_eq!(
                    rendered["blocks"][0]["steps"][0]["run"]["command"],
                    format!("echo first {host} {role}")
                );
                assert_eq!(
                    rendered["blocks"][1]["steps"][0]["run"]["command"],
                    format!("echo second {host} {role}")
                );
                assert_eq!(
                    rendered["blocks"][2]["steps"][0]["run"]["command"],
                    selected
                );
            }
        }
    }
}
