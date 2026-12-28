use super::targets as orchestrator_targets;
use super::validation::validate_tx_workflow_action;
use super::*;
use crate::config::connection_store::{SavedConnection, save_connection};
use crate::db;
use serde_json::json;

fn saved_connection(host: &str, groups: Vec<&str>, labels: Vec<&str>) -> SavedConnection {
    SavedConnection {
        credential_id: None,
        host: Some(host.to_string()),
        port: Some(22),
        connect_timeout_secs: None,
        device_model: None,
        software_version: None,
        serial_number: None,
        ssh_security: None,
        linux_shell_flavor: None,
        output_encoding: Default::default(),
        device_profile: Some("linux".to_string()),
        enabled: true,
        labels: labels.into_iter().map(str::to_string).collect(),
        vars: json!({}),
        groups: groups.into_iter().map(str::to_string).collect(),
    }
}

fn sample_tx_workflow_action() -> TxWorkflowAction {
    TxWorkflowAction {
        workflow: Some(json!({"name": "workflow", "blocks": []})),
        workflow_template_name: None,
        workflow_vars: Value::Null,
        inline_template_context: None,
    }
}

fn sample_stage_with_job(job: OrchestrationJob) -> OrchestrationStage {
    OrchestrationStage {
        name: "stage-1".to_string(),
        strategy: StageStrategy::Serial,
        max_parallel: None,
        fail_fast: None,
        jobs: vec![job],
    }
}

fn sample_job_with_targets() -> OrchestrationJob {
    OrchestrationJob {
        name: Some("job-1".to_string()),
        strategy: StageStrategy::Serial,
        max_parallel: None,
        fail_fast: None,
        target_groups: Vec::new(),
        target_tags: Vec::new(),
        targets: vec!["sw-01".to_string()],
        action: OrchestrationAction::TxWorkflow(sample_tx_workflow_action()),
    }
}

#[test]
fn legacy_inventory_fields_are_ignored() -> anyhow::Result<()> {
    let plan: OrchestrationPlan = serde_json::from_value(json!({
        "name": "legacy",
        "inventory_file": "./inventory.json",
        "inventory": {"groups": {"edge": ["edge-01"]}},
        "stages": []
    }))?;
    let value = serde_json::to_value(plan)?;

    assert!(value.get("inventory_file").is_none());
    assert!(value.get("inventory").is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolve_job_targets_uses_saved_groups_and_deduplicates_connections() -> anyhow::Result<()>
{
    let _env_guard = db::isolated_test_db();
    db::init_sync()?;
    save_connection(
        "orchestration-edge-a",
        &saved_connection("192.0.2.11", vec!["edge"], vec!["prod"]),
    )?;
    save_connection(
        "orchestration-edge-b",
        &saved_connection("192.0.2.12", vec!["core"], vec!["edge"]),
    )?;
    let mut job = sample_job_with_targets();
    job.target_groups = vec!["edge".to_string(), "core".to_string()];
    job.target_tags = vec!["prod".to_string()];
    job.targets = vec!["orchestration-edge-a".to_string()];

    let labels = orchestrator_targets::resolve_job_targets("stage-1", &job).await?;

    assert_eq!(labels, vec!["orchestration-edge-a", "orchestration-edge-b"]);
    Ok(())
}

#[test]
fn orchestration_plan_rejects_custom_target_objects() {
    let plan = json!({
        "name": "saved-connections-only",
        "stages": [{
            "name": "stage-1",
            "strategy": "serial",
            "jobs": [{
                "strategy": "serial",
                "targets": [{"host": "192.0.2.10", "username": "admin"}],
                "action": {
                    "kind": "tx_workflow",
                    "workflow": {"name": "workflow", "blocks": []}
                }
            }]
        }]
    });

    let error = serde_json::from_value::<OrchestrationPlan>(plan)
        .expect_err("custom target objects must be rejected");
    assert!(error.to_string().contains("invalid type: map"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolved_plan_keeps_execution_and_compensation_targets_after_group_changes()
-> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    save_connection(
        "before",
        &saved_connection("192.0.2.1", vec!["lab"], vec![]),
    )?;
    save_connection("after", &saved_connection("192.0.2.2", vec![], vec![]))?;
    let mut job = sample_job_with_targets();
    job.target_groups = vec!["lab".into()];
    let plan = OrchestrationPlan {
        name: "test".into(),
        fail_fast: true,
        rollback_on_stage_failure: true,
        rollback_completed_stages_on_failure: true,
        stages: vec![sample_stage_with_job(job.clone())],
    };
    let resolved = resolve_plan(plan).await?;
    db::inventory_store::upsert_group(
        "lab",
        &db::inventory_store::InventoryGroup {
            name: "lab".into(),
            description: None,
            hosts: vec!["after".into()],
        },
    )
    .await?;
    assert_eq!(
        orchestrator_targets::resolve_job_targets("stage-1", &job).await?,
        ["after", "sw-01"]
    );
    let targets = orchestrator_targets::job_targets(&resolved.0.stages[0].jobs[0]);
    assert_eq!(targets[0].connection.as_deref(), Some("before"));
    assert_eq!(targets[1].connection.as_deref(), Some("sw-01"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolve_job_targets_rejects_unknown_saved_group() -> anyhow::Result<()> {
    let _env_guard = db::isolated_test_db();
    db::init_sync()?;
    let mut job = sample_job_with_targets();
    job.name = Some("deploy".to_string());
    job.target_groups = vec!["missing-group".to_string()];
    job.targets.clear();

    let error = orchestrator_targets::resolve_job_targets("release", &job)
        .await
        .expect_err("unknown groups must fail");

    assert!(
        error.to_string().contains(
            "stage 'release' job 'deploy' references unknown device group 'missing-group'"
        )
    );
    Ok(())
}

#[tokio::test]
async fn plan_validation_rejects_empty_stage_jobs() {
    let plan = OrchestrationPlan {
        name: "demo".to_string(),
        fail_fast: true,
        rollback_on_stage_failure: false,
        rollback_completed_stages_on_failure: false,
        stages: vec![OrchestrationStage {
            name: "stage-1".to_string(),
            strategy: StageStrategy::Serial,
            max_parallel: None,
            fail_fast: None,
            jobs: Vec::new(),
        }],
    };

    assert!(resolve_plan(plan).await.is_err());
}

#[tokio::test]
async fn plan_accepts_compensation_switches() {
    let plan = OrchestrationPlan {
        name: "demo".to_string(),
        fail_fast: true,
        rollback_on_stage_failure: true,
        rollback_completed_stages_on_failure: true,
        stages: vec![sample_stage_with_job(sample_job_with_targets())],
    };

    resolve_plan(plan.clone())
        .await
        .expect("plan should validate");
    let rendered = render::render_plan(&plan, None)
        .await
        .expect("plan should render");
    assert!(rendered.contains("rollback_on_stage_failure=true"));
    assert!(rendered.contains("rollback_completed_stages_on_failure=true"));
}

#[tokio::test]
async fn plan_validation_rejects_job_without_targets() {
    let mut job = sample_job_with_targets();
    job.targets = Vec::new();
    let plan = OrchestrationPlan {
        name: "demo".to_string(),
        fail_fast: true,
        rollback_on_stage_failure: false,
        rollback_completed_stages_on_failure: false,
        stages: vec![sample_stage_with_job(job)],
    };

    assert!(resolve_plan(plan).await.is_err());
}

#[tokio::test]
async fn plan_validation_rejects_parallel_max_parallel_zero_for_stage_and_job() {
    let mut job = sample_job_with_targets();
    job.strategy = StageStrategy::Parallel;
    job.max_parallel = Some(0);
    let stage_with_bad_job = sample_stage_with_job(job);
    let plan_bad_job = OrchestrationPlan {
        name: "demo".to_string(),
        fail_fast: true,
        rollback_on_stage_failure: false,
        rollback_completed_stages_on_failure: false,
        stages: vec![stage_with_bad_job],
    };
    assert!(resolve_plan(plan_bad_job).await.is_err());

    let mut stage_bad_parallel = sample_stage_with_job(sample_job_with_targets());
    stage_bad_parallel.strategy = StageStrategy::Parallel;
    stage_bad_parallel.max_parallel = Some(0);
    let plan_bad_stage = OrchestrationPlan {
        name: "demo".to_string(),
        fail_fast: true,
        rollback_on_stage_failure: false,
        rollback_completed_stages_on_failure: false,
        stages: vec![stage_bad_parallel],
    };
    assert!(resolve_plan(plan_bad_stage).await.is_err());
}

#[test]
fn validate_tx_workflow_action_requires_single_source() {
    let action = TxWorkflowAction {
        workflow: None,
        workflow_template_name: None,
        workflow_vars: Value::Null,
        inline_template_context: None,
    };
    assert!(validate_tx_workflow_action("stage 'demo' job 1", &action).is_err());
}

#[test]
fn orchestration_action_accepts_inline_workflow() {
    let action: OrchestrationAction = serde_json::from_value(json!({
        "kind": "tx_workflow",
        "workflow": {"name": "inline", "blocks": []}
    }))
    .expect("inline workflow action");

    assert!(matches!(action, OrchestrationAction::TxWorkflow(_)));
}

#[test]
fn orchestration_action_accepts_saved_workflow_template() {
    let action: OrchestrationAction = serde_json::from_value(json!({
        "kind": "tx_workflow",
        "workflow_template_name": "campus-upgrade",
        "workflow_vars": {"version": "17.9"}
    }))
    .expect("saved workflow template action");

    assert!(matches!(action, OrchestrationAction::TxWorkflow(_)));
}

#[test]
fn orchestration_action_rejects_removed_kinds_and_fields() {
    for value in [
        json!({"kind": "tx_block", "commands": ["show version"]}),
        json!({"kind": "tx_workflow", "workflow_file": "workflow.json"}),
        json!({"kind": "tx_workflow", "workflow_template_content": "{}"}),
        json!({
            "kind": "tx_workflow",
            "name": "redundant",
            "workflow": {"name": "inline", "blocks": []}
        }),
    ] {
        assert!(
            serde_json::from_value::<OrchestrationAction>(value).is_err(),
            "removed orchestration action shape must be rejected"
        );
    }
}

#[test]
fn validate_tx_workflow_action_rejects_mixed_sources_and_inline_vars() {
    let mixed = TxWorkflowAction {
        workflow: Some(json!({"name": "inline", "blocks": []})),
        workflow_template_name: Some("campus-upgrade".to_string()),
        workflow_vars: Value::Null,
        inline_template_context: None,
    };
    assert!(validate_tx_workflow_action("stage 'demo' job 1", &mixed).is_err());

    let inline_with_vars = TxWorkflowAction {
        workflow: Some(json!({"name": "inline", "blocks": []})),
        workflow_template_name: None,
        workflow_vars: json!({"version": "17.9"}),
        inline_template_context: None,
    };
    assert!(validate_tx_workflow_action("stage 'demo' job 1", &inline_with_vars).is_err());
}

#[test]
fn orchestration_plan_rejects_legacy_stage_action_shape() {
    let legacy_plan = json!({
        "name": "legacy-shape",
        "fail_fast": true,
        "stages": [
            {
                "name": "phase-1",
                "strategy": "serial",
                "targets": ["edge-01"],
                "action": {
                    "kind": "tx_block",
                    "commands": ["show version"]
                }
            }
        ]
    });

    let err = serde_json::from_value::<OrchestrationPlan>(legacy_plan)
        .expect_err("legacy stage.action shape must be rejected");
    assert!(
        err.to_string().contains("missing field `jobs`"),
        "unexpected parse error: {err}"
    );
}
