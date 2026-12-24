use super::{OrchestrationAction, OrchestrationJob, OrchestrationPlan, targets, template_resolver};
use crate::EffectiveConnection;
use crate::application::options::ConnectionDefaults;
use crate::domain::orchestration::{RenderedOrchestrationWorkflow, job_name};
use anyhow::{Context, Result, bail};

pub(crate) async fn preview_plan_commands(
    plan: &super::ResolvedPlan,
    opts: &ConnectionDefaults,
) -> Result<Vec<RenderedOrchestrationWorkflow>> {
    preview_with_connections(&plan.0, |job| async move {
        let mut connections = Vec::with_capacity(job.targets.len());
        for target in targets::job_targets(job) {
            connections.push(targets::resolve_target_connection(opts, &target).await?);
        }
        Ok(connections)
    })
    .await
}

async fn preview_with_connections<'plan, Connections>(
    plan: &'plan OrchestrationPlan,
    mut resolve: impl FnMut(&'plan OrchestrationJob) -> Connections,
) -> Result<Vec<RenderedOrchestrationWorkflow>>
where
    Connections: Future<Output = Result<Vec<EffectiveConnection>>>,
{
    let mut previews = Vec::new();
    for (stage_index, stage) in plan.stages.iter().enumerate() {
        for (job_index, job) in stage.jobs.iter().enumerate() {
            let name = job_name(job, job_index);
            let connections = resolve(job)
                .await
                .with_context(|| format!("stage '{}' job '{}'", stage.name, name))?;
            if connections.is_empty() {
                bail!("stage '{}' job '{}' has no targets", stage.name, name);
            }
            let OrchestrationAction::TxWorkflow(action) = &job.action;
            for connection in connections {
                let workflow = template_resolver::load_workflow_preview(action, &connection)
                    .await
                    .with_context(|| {
                        format!(
                            "stage '{}' job '{}' target '{}'",
                            stage.name,
                            name,
                            connection
                                .connection_name
                                .as_deref()
                                .unwrap_or(&connection.host)
                        )
                    })?;
                previews.push(RenderedOrchestrationWorkflow {
                    stage_index,
                    stage_name: stage.name.clone(),
                    job_index,
                    job_name: name.clone(),
                    connection_name: connection.connection_name,
                    host: connection.host,
                    workflow,
                });
            }
        }
    }
    Ok(previews)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::renderer::Renderer;
    use serde_json::json;

    fn connection(host: &str) -> EffectiveConnection {
        EffectiveConnection {
            engine: crate::Engine::default(),
            saved: None,
            connection_name: Some(host.into()),
            keep_alive: None,
            credential_id: None,
            host: host.into(),
            username: "admin".into(),
            auth: rneter::session::SshAuthMethod::password("preview-secret"),
            password: "preview-secret".into(),
            port: 22,
            connect_timeout_secs: None,
            enable_password: Some("enable-secret".into()),
            ssh_security: Default::default(),
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: "linux".into(),
            vars: json!({}),
            force_autodetect: false,
            retry_policy: Default::default(),
        }
    }

    fn plan() -> OrchestrationPlan {
        let block = |command: &str| {
            json!({
                "name":"address-{{ loop.index }}", "rollback_policy":"per_step", "fail_fast":true,
                "steps":[{
                    "run":{"kind":"command", "mode":"Root,User", "command":command,
                        "interaction":{"prompts":[{"patterns":["Password:"],"response":"username\n{{ connection.password }}\nend"}]}},
                    "rollback":{"kind":"command", "mode":"Root,User", "command":"undo {{ ip }}\nverify {{ connection.host }}"}
                }]
            })
        };
        let source = json!({"name":"preview-plan", "stages":[{"name":"deploy", "strategy":"serial", "jobs":[{
            "name":"addresses", "strategy":"parallel", "targets":["device-a", "device-b"],
            "action":{"kind":"tx_workflow", "workflow":{"name":"addresses", "fail_fast":true, "blocks":[
                {"kind":"loop", "iterations":"vars.addresses", "item_variable":"ip", "blocks":[
                    {"kind":"choice", "branches":[{"condition":"connection.host == 'device-a'", "blocks":[block("echo {{ ip }}\necho {{ connection.host }}")]}],
                        "else":[block("echo alternate {{ ip }} {{ connection.host }}")]}
                ]}
            ]}}
        }]}]});
        Renderer::new()
            .render_orchestration_plan(
                &source,
                &json!({"vars":{"addresses":["192.0.2.1","192.0.2.2"]}}),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn preview_expands_each_target_with_matching_rollbacks_and_redacted_prompts() {
        let plan = plan();
        let previews = preview_with_connections(&plan, async |_| {
            Ok(vec![connection("device-a"), connection("device-b")])
        })
        .await
        .unwrap();
        assert_eq!(previews.len(), 2);
        let first = serde_json::to_value(&previews[0]).unwrap();
        let second = serde_json::to_value(&previews[1]).unwrap();
        assert_eq!(first["stage_name"], "deploy");
        assert_eq!(first["job_name"], "addresses");
        assert_eq!(first["connection_name"], "device-a");
        assert_eq!(first["workflow"]["blocks"].as_array().unwrap().len(), 2);
        assert_eq!(
            first["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            "echo 192.0.2.1\necho device-a"
        );
        assert_eq!(
            first["workflow"]["blocks"][1]["steps"][0]["rollback"]["command"],
            "undo 192.0.2.2\nverify device-a"
        );
        assert_eq!(
            second["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            "echo alternate 192.0.2.1 device-b"
        );
        assert_eq!(
            second["workflow"]["blocks"][1]["steps"][0]["run"]["interaction"]["prompts"][0]["response"],
            "username\n***\nend"
        );
        assert!(
            !serde_json::to_string(&previews)
                .unwrap()
                .contains("preview-secret")
        );
        // The preview must not mutate the plan used by actual execution.
        let OrchestrationAction::TxWorkflow(action) = &plan.stages[0].jobs[0].action;
        assert!(
            crate::domain::execution::workflow_template::has_workflow_controls(
                action.workflow.as_ref().unwrap()
            )
        );
    }

    #[tokio::test]
    async fn preview_keeps_block_local_controls_in_one_transaction_for_each_target() {
        let block = json!({
        "name":"one-block", "rollback_policy":"per_step", "fail_fast":true, "steps":[
            {"kind":"loop", "iterations":"vars.addresses", "item_variable":"ip", "steps":[
                {"kind":"choice", "branches":[{"condition":"connection.host == 'device-a'", "steps":[{
                    "run":{"kind":"command", "mode":"User", "command":"echo {{ ip }} {{ connection.password }}"},
                    "rollback":{"kind":"command", "mode":"User", "command":"undo {{ ip }}"}
                }]}], "else":[{"run":{"kind":"command", "mode":"User", "command":"alternate {{ ip }} {{ connection.host }}"}}]}
            ]}
        ]});
        let source = json!({"name":"plan", "stages":[{"name":"stage", "strategy":"serial", "jobs":[{
            "strategy":"parallel", "targets":["device-a", "device-b"],
            "action":{"kind":"tx_workflow", "workflow":{"name":"workflow", "fail_fast":true, "blocks":[block]}}
        }]}]});
        let plan = Renderer::new()
            .render_orchestration_plan(
                &source,
                &json!({"vars":{"addresses":["192.0.2.1", "192.0.2.2"]}}),
            )
            .unwrap();
        let previews = preview_with_connections(&plan, async |_| {
            Ok(vec![connection("device-a"), connection("device-b")])
        })
        .await
        .unwrap();
        let first = serde_json::to_value(&previews[0]).unwrap();
        let second = serde_json::to_value(&previews[1]).unwrap();
        assert_eq!(first["workflow"]["blocks"].as_array().unwrap().len(), 1);
        assert_eq!(
            first["workflow"]["blocks"][0]["steps"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            first["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            "echo 192.0.2.1 ***"
        );
        assert_eq!(
            first["workflow"]["blocks"][0]["steps"][1]["rollback"]["command"],
            "undo 192.0.2.2"
        );
        assert_eq!(
            second["workflow"]["blocks"][0]["steps"][1]["run"]["command"],
            "alternate 192.0.2.2 device-b"
        );
    }

    #[tokio::test]
    async fn preview_reports_unresolved_targets_and_invalid_workflows_with_context() {
        let plan = plan();
        let error = preview_with_connections(&plan, async |_| Ok(vec![]))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("addresses"));
        let error =
            preview_with_connections(&plan, async |_| anyhow::bail!("credential unavailable"))
                .await
                .unwrap_err();
        assert!(format!("{error:#}").contains("deploy"));
        assert!(format!("{error:#}").contains("credential unavailable"));
        let mut invalid = plan;
        let OrchestrationAction::TxWorkflow(action) = &mut invalid.stages[0].jobs[0].action;
        action.workflow = Some(json!({"name":"invalid", "fail_fast":true, "blocks":[{
            "name":"invalid", "rollback_policy":"none", "fail_fast":true,
            "steps":[{"run":{"kind":"command", "mode":"User", "command":""}}]
        }]}));
        let error = preview_with_connections(&invalid, async |_| Ok(vec![connection("device-a")]))
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("target 'device-a'"));
    }
}
