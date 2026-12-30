use super::{
    ActionExecutionOutcome, CompensationExecutionResult, OrchestrationAction,
    OrchestrationEventHook, OrchestrationPlan, OrchestrationRuntimeEvent, PlanContext, RecordLevel,
    TxWorkflowAction, template_resolver,
};
use crate::application::runtime::{
    normalize_recording_jsonl_for_web_level, persist_auto_recording_history_jsonl,
    session_record_level,
};
use crate::config::command_blacklist;
use crate::config::session_recording::{
    redacted_tx_result, redacting_recorder, with_template_redaction,
};
use crate::config::template_loader;
use crate::domain::template::redaction::Redactor;
use crate::{
    EffectiveConnection, manager_connection_request, manager_execution_context_with_security,
};
use anyhow::Result;
use rneter::session::{
    RollbackPolicy, SessionRecorder, TxBlock, TxStep, TxWorkflow, TxWorkflowResult,
};
use std::time::Instant;

pub(super) async fn emit_orchestration_event(
    hook: &Option<OrchestrationEventHook>,
    event: OrchestrationRuntimeEvent,
) {
    if let Some(hook) = hook {
        hook(event).await;
    }
}

pub(super) fn task_progress(current: usize, total: usize) -> Option<u8> {
    if total == 0 {
        return None;
    }
    let pct = ((current as f64 / total as f64) * 100.0).round() as i64;
    Some(pct.clamp(0, 100) as u8)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_action(
    plan: &OrchestrationPlan,
    stage_name: &str,
    job_name: &str,
    action: &OrchestrationAction,
    context: &PlanContext,
    conn: &EffectiveConnection,
    redactor: &Redactor,
    record_level: RecordLevel,
) -> Result<ActionExecutionOutcome> {
    match action {
        OrchestrationAction::TxWorkflow(action) => {
            let mut redactor = redactor.clone();
            execute_tx_workflow_action(
                context,
                plan,
                stage_name,
                job_name,
                action,
                conn,
                record_level,
                &mut redactor,
            )
            .await
            .map_err(|error| anyhow::anyhow!(redactor.masked(error.to_string())))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_compensation_action(
    scope: &str,
    _plan: &OrchestrationPlan,
    stage_name: &str,
    job_name: &str,
    action: &OrchestrationAction,
    context: &PlanContext,
    conn: &EffectiveConnection,
    redactor: &Redactor,
    record_level: RecordLevel,
) -> Result<CompensationExecutionResult> {
    let started = Instant::now();
    let mut redactor = redactor.clone();
    let (rollback_block, source_operation) =
        build_compensation_block(stage_name, job_name, action, conn, &mut redactor)
            .await
            .map_err(|error| anyhow::anyhow!(redactor.masked(error.to_string())))?;
    if rollback_block.steps.is_empty() {
        return Ok(CompensationExecutionResult {
            scope: scope.to_string(),
            attempted: false,
            success: true,
            reason: Some("no rollback operations planned".to_string()),
            operation: Some(redactor.masked(source_operation)),
            duration_ms: started.elapsed().as_millis(),
            error: None,
            tx_result: None,
            recording_jsonl: None,
        });
    }

    command_blacklist::ensure_tx_block_allowed(
        &rollback_block,
        &format!("orchestration compensation '{}'", rollback_block.name),
    )
    .await?;

    let rollback_name = redactor.masked(rollback_block.name.clone());
    let (workflow_result, recorder) = execute_recorded(
        context,
        conn,
        TxWorkflow {
            name: rollback_block.name.clone(),
            blocks: vec![rollback_block],
            fail_fast: true,
        },
        record_level,
        &redactor,
        true,
    )
    .await
    .map_err(|error| anyhow::anyhow!(redactor.masked(error.to_string())))?;
    let tx_result = workflow_result.block_results.first().ok_or_else(|| {
        anyhow::anyhow!("single-block compensation workflow returned no block result")
    })?;
    let jsonl = normalize_recording_jsonl_for_web_level(Some(record_level), &recorder.to_jsonl()?);
    persist_auto_recording_history_jsonl(
        &jsonl,
        conn,
        "orchestrate_compensation",
        &rollback_name,
        None,
        record_level,
    )
    .await;
    let success = tx_result.committed;
    let tx_result = redacted_tx_result(
        tx_result,
        &redactor,
        &conn.auth,
        conn.enable_password.as_deref(),
    )?;
    Ok(CompensationExecutionResult {
        scope: scope.to_string(),
        attempted: true,
        success,
        reason: None,
        operation: Some(format!("compensation: {}", rollback_name)),
        duration_ms: started.elapsed().as_millis(),
        error: if success {
            None
        } else {
            Some(format!(
                "compensation '{}' finished with failure",
                rollback_name
            ))
        },
        tx_result: Some(tx_result),
        recording_jsonl: Some(jsonl),
    })
}

async fn build_compensation_block(
    stage_name: &str,
    job_name: &str,
    action: &OrchestrationAction,
    conn: &EffectiveConnection,
    redactor: &mut Redactor,
) -> Result<(TxBlock, String)> {
    let (operations, source_operation) = match action {
        OrchestrationAction::TxWorkflow(action) => {
            let workflow = template_resolver::load_workflow(action, conn, redactor).await?;
            (
                workflow.compensation_operations()?,
                format!("tx_workflow: {}", workflow.name),
            )
        }
    };

    let steps = operations.into_iter().map(TxStep::new).collect::<Vec<_>>();
    let tx_block = TxBlock {
        name: format!("rollback::{}::{}", stage_name, job_name),
        rollback_policy: RollbackPolicy::None,
        steps,
        fail_fast: true,
    };
    if !tx_block.steps.is_empty() {
        tx_block.validate()?;
    }
    Ok((tx_block, source_operation))
}

#[allow(clippy::too_many_arguments)]
async fn execute_tx_workflow_action(
    context: &PlanContext,
    plan: &OrchestrationPlan,
    stage_name: &str,
    job_name: &str,
    action: &TxWorkflowAction,
    conn: &EffectiveConnection,
    record_level: RecordLevel,
    redactor: &mut Redactor,
) -> Result<ActionExecutionOutcome> {
    let workflow = template_resolver::load_workflow(action, conn, redactor).await?;
    let workflow_name = redactor.masked(workflow.name.clone());
    let operation_name = redactor.masked(format!(
        "{}::{}::{}::{}",
        plan.name, stage_name, job_name, workflow_name
    ));
    command_blacklist::ensure_tx_workflow_allowed(
        &workflow,
        &format!("orchestration tx workflow '{}'", workflow_name),
    )
    .await?;
    let (workflow_result, recorder) =
        execute_recorded(context, conn, workflow, record_level, redactor, false).await?;
    let jsonl = normalize_recording_jsonl_for_web_level(Some(record_level), &recorder.to_jsonl()?);
    persist_auto_recording_history_jsonl(
        &jsonl,
        conn,
        "orchestrate_tx_workflow",
        &operation_name,
        None,
        record_level,
    )
    .await;
    let recording_jsonl = Some(jsonl);
    let result_value = redacted_tx_result(
        &workflow_result,
        redactor,
        &conn.auth,
        conn.enable_password.as_deref(),
    )?;

    Ok(ActionExecutionOutcome {
        operation: format!("tx_workflow: {}", workflow_name),
        success: workflow_result.committed,
        error: if workflow_result.committed {
            None
        } else {
            Some(format!(
                "tx workflow '{}' finished with failure",
                workflow_name
            ))
        },
        tx_result: None,
        workflow_result: Some(result_value),
        recording_jsonl,
    })
}

async fn execute_recorded(
    context: &PlanContext,
    conn: &EffectiveConnection,
    workflow: TxWorkflow,
    record_level: RecordLevel,
    redactor: &Redactor,
    compensation: bool,
) -> Result<(TxWorkflowResult, SessionRecorder)> {
    let level = session_record_level(record_level);
    let recorder = redacting_recorder(level, &conn.auth, conn.enable_password.as_deref());
    let recorder = with_template_redaction(recorder, redactor);
    #[cfg(not(feature = "server"))]
    let _ = (context, compensation);
    #[cfg(feature = "server")]
    if let Some(run) = conn
        .connection_name
        .as_ref()
        .and_then(|name| context.shared.get(name))
    {
        let mut run = run.lock().await;
        let _lease = if compensation {
            conn.engine.acquire(&conn.host, conn.port).await
        } else {
            run.acquire_device(conn)
                .await
                .map_err(|err| anyhow::anyhow!(err.message))?
        };
        run.record_with(recorder.clone());
        let result = run
            .execute_transaction(conn, &workflow, redactor, compensation)
            .await
            .map_err(|err| anyhow::anyhow!(err.message))?;
        return Ok((result, recorder));
    }
    let _lease = conn.engine.acquire(&conn.host, conn.port).await;
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let request = manager_connection_request(
        conn.username.clone(),
        conn.host.clone(),
        conn.port,
        conn.auth.clone(),
        conn.enable_password.clone(),
        handler,
        conn.output_encoding,
    );
    let workflow_result = conn
        .engine
        .manager
        .execute_tx_workflow_with_recorder_and_context(
            request,
            workflow,
            manager_execution_context_with_security(
                None,
                conn.ssh_security,
                conn.connect_timeout_secs,
            ),
            recorder.clone(),
        )
        .await?;
    Ok((workflow_result, recorder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ssh_security::SshSecurityProfile;
    use crate::tx_operation::command;
    use serde_json::json;

    fn sample_plan() -> OrchestrationPlan {
        OrchestrationPlan {
            name: "plan-demo".to_string(),
            fail_fast: true,
            rollback_on_stage_failure: true,
            rollback_completed_stages_on_failure: false,
            stages: Vec::new(),
        }
    }

    fn sample_conn() -> EffectiveConnection {
        EffectiveConnection {
            engine: crate::Engine::default(),
            saved: None,
            connection_name: Some("edge-01".to_string()),
            keep_alive: None,
            credential_id: None,
            host: "192.0.2.10".to_string(),
            username: "admin".to_string(),
            auth: rneter::session::SshAuthMethod::password("secret"),
            password: "secret".to_string(),
            port: 22,
            connect_timeout_secs: None,
            enable_password: None,
            ssh_security: SshSecurityProfile::Balanced,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: "linux".to_string(),
            vars: json!({}),
            force_autodetect: false,
            retry_policy: Default::default(),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn compensation_noop_for_none_rollback_policy() {
        let action = OrchestrationAction::TxWorkflow(TxWorkflowAction {
            workflow: Some(json!({
                "name": "noop-workflow",
                "blocks": [{
                    "name": "noop",
                    "rollback_policy": "none",
                    "steps": [{
                        "run": {
                            "kind": "command",
                            "mode": "User",
                            "command": "echo hello"
                        }
                    }],
                    "fail_fast": true
                }],
                "fail_fast": true
            })),
            workflow_template_name: None,
            workflow_vars: serde_json::Value::Null,
            inline_template_context: None,
        });

        let result = execute_compensation_action(
            "stage_failure",
            &sample_plan(),
            "stage-a",
            "job-a",
            &action,
            &PlanContext::new(&Default::default()),
            &sample_conn(),
            &Redactor::default(),
            RecordLevel::KeyEventsOnly,
        )
        .await
        .expect("compensation action");

        assert!(!result.attempted);
        assert!(result.success);
        assert_eq!(
            result.reason.as_deref(),
            Some("no rollback operations planned")
        );
    }

    #[tokio::test]
    async fn compensation_block_wraps_whole_resource_rollback_as_single_step() {
        let action = OrchestrationAction::TxWorkflow(TxWorkflowAction {
            workflow: Some(json!({
                "name": "whole-resource-workflow",
                "blocks": [{
                    "name": "whole-resource",
                    "rollback_policy": {
                        "whole_resource": {
                            "rollback": {
                                "kind": "command",
                                "mode": "Config",
                                "command": "delete service web"
                            },
                            "trigger_step_index": 0
                        }
                    },
                    "steps": [{
                        "run": {
                            "kind": "command",
                            "mode": "Config",
                            "command": "set service web"
                        }
                    }],
                    "fail_fast": true
                }],
                "fail_fast": true
            })),
            workflow_template_name: None,
            workflow_vars: serde_json::Value::Null,
            inline_template_context: None,
        });

        let (compensation, source_operation) = build_compensation_block(
            "stage-a",
            "job-a",
            &action,
            &sample_conn(),
            &mut Redactor::default(),
        )
        .await
        .expect("compensation block");

        assert_eq!(source_operation, "tx_workflow: whole-resource-workflow");
        assert!(matches!(compensation.rollback_policy, RollbackPolicy::None));
        assert_eq!(compensation.steps.len(), 1);
        let summary = compensation.steps[0]
            .run
            .summary()
            .expect("summary should be available");
        assert_eq!(summary.description, "delete service web");
    }

    #[test]
    fn compensation_block_keeps_per_step_rollback_in_reverse_order() {
        let block = TxBlock {
            name: "per-step".to_string(),
            rollback_policy: RollbackPolicy::PerStep,
            steps: vec![
                TxStep::new(command("Config", "set a", None))
                    .with_rollback(command("Config", "delete a", None)),
                TxStep::new(command("Config", "set b", None))
                    .with_rollback(command("Config", "delete b", None)),
            ],
            fail_fast: true,
        };

        let operations = block.compensation_operations().expect("rollback plan");
        assert_eq!(operations.len(), 2);
        let first = operations[0].summary().expect("summary");
        let second = operations[1].summary().expect("summary");
        assert_eq!(first.description, "delete b");
        assert_eq!(second.description, "delete a");
    }

    #[tokio::test]
    async fn workflow_compensation_reverses_blocks_before_step_rollbacks() {
        let workflow = json!({
            "name": "wf-demo",
            "blocks": [
                {
                    "name": "block-a",
                    "rollback_policy": "per_step",
                    "steps": [
                        {
                            "run": {
                                "kind": "command",
                                "mode": "Config",
                                "command": "set a1"
                            },
                            "rollback": {
                                "kind": "command",
                                "mode": "Config",
                                "command": "delete a1"
                            }
                        }
                    ],
                    "fail_fast": true
                },
                {
                    "name": "block-b",
                    "rollback_policy": {
                        "whole_resource": {
                            "rollback": {
                                "kind": "command",
                                "mode": "Config",
                                "command": "delete service b"
                            },
                            "trigger_step_index": 0
                        }
                    },
                    "steps": [
                        {
                            "run": {
                                "kind": "command",
                                "mode": "Config",
                                "command": "set service b"
                            }
                        }
                    ],
                    "fail_fast": true
                }
            ],
            "fail_fast": true
        });
        let action = OrchestrationAction::TxWorkflow(TxWorkflowAction {
            workflow: Some(workflow),
            workflow_template_name: None,
            workflow_vars: serde_json::Value::Null,
            inline_template_context: None,
        });

        let (compensation, source_operation) = build_compensation_block(
            "stage-a",
            "job-a",
            &action,
            &sample_conn(),
            &mut Redactor::default(),
        )
        .await
        .expect("workflow compensation block");

        assert_eq!(source_operation, "tx_workflow: wf-demo");
        assert_eq!(compensation.steps.len(), 2);
        let first = compensation.steps[0].run.summary().expect("summary");
        let second = compensation.steps[1].run.summary().expect("summary");
        assert_eq!(first.description, "delete service b");
        assert_eq!(second.description, "delete a1");
    }
}
