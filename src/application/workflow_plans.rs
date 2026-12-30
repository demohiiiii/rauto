use super::{
    options::ConnectionDefaults,
    workflow_runs::{Snapshot, binding, principal},
};
use crate::application::{execution::validated_workflow, runtime::build_json_template_context};
use crate::domain::template::workflow_publication::{ParameterError, PlanBlocker, Risk};
use crate::infrastructure::db::{
    self, command_blacklist, inventory_catalog,
    workflow_catalog::read::{self, PublishedWorkflow, Target},
};
use crate::interfaces::api::models::integrations::{
    PlanBlock, PlanRequest, PlannedTarget, WorkflowDetail, WorkflowPlan, WorkflowSummary,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{SecondsFormat, TimeDelta, Utc};
use hmac::{Hmac, KeyInit, Mac};
use rneter::session::{RollbackPolicy, TxWorkflow};
use serde_json::{Value, json};
use sha2::Sha256;

#[derive(Debug, thiserror::Error)]
pub(crate) enum PlanError {
    #[error("Workflow not found")]
    Missing,
    #[error("Target not found")]
    TargetMissing,
    #[error("Select exactly one saved connection")]
    Targets,
    #[error(transparent)]
    Parameters(#[from] ParameterError),
    #[error("Workflow or target changed; refresh before planning")]
    Stale,
    #[error("Cannot read workflow catalog")]
    Read(#[from] anyhow::Error),
    #[error(transparent)]
    Snapshot(#[from] super::workflow_runs::SnapshotSaveError),
}

impl From<PublishedWorkflow> for WorkflowDetail {
    fn from(item: PublishedWorkflow) -> Self {
        Self {
            summary: WorkflowSummary {
                allow_submit: item.publication.allow_submit,
                workflow_id: item.workflow_id,
                workflow_revision: item.revision,
                name: item.name,
                description: item.publication.description,
                risk: item.publication.risk,
            },
            parameters: item.publication.parameters,
            min_targets: 1,
            max_targets: 1,
        }
    }
}

pub(crate) async fn list() -> Result<Vec<WorkflowSummary>, PlanError> {
    Ok(read::list()
        .await?
        .into_iter()
        .map(|item| WorkflowDetail::from(item).summary)
        .collect())
}

pub(crate) async fn detail(id: &str) -> Result<WorkflowDetail, PlanError> {
    let workflow = read::metadata(id).await?.ok_or(PlanError::Missing)?;
    Ok(workflow.into())
}

fn render(source: &str, parameters: Value, target: &Target) -> Result<TxWorkflow, PlanBlocker> {
    let source = serde_json::from_str(source).map_err(|_| PlanBlocker::InvalidWorkflow)?;
    let mut context = build_json_template_context(parameters, None);
    context["connection"] = json!({
        "name": target.name, "host": target.host, "port": target.port,
        "device_profile": target.device_profile,
    });
    for key in ["name", "host", "port", "device_profile"] {
        context[key] = context["connection"][key].clone();
    }
    context["connection_name"] = json!(target.name);
    let rendered = crate::Renderer::new().render_json_value(&source, &context)?;
    validated_workflow(rendered).map_err(|_| PlanBlocker::InvalidWorkflow)
}

fn steps(workflow: &TxWorkflow) -> Vec<PlanBlock> {
    workflow
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| PlanBlock {
            block: index + 1,
            step_count: block.steps.len(),
            fail_fast: block.fail_fast,
            rollback_policy: match block.rollback_policy {
                RollbackPolicy::None => "none",
                RollbackPolicy::PerStep => "per_step",
                RollbackPolicy::WholeResource { .. } => "whole_resource",
            },
        })
        .collect()
}

fn preview_id(
    key: &[u8],
    subject: &[u8; 32],
    binding: &impl serde::Serialize,
) -> anyhow::Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)?;
    mac.update(b"rauto/workflow-preview/v1\0");
    mac.update(subject);
    mac.update(&serde_json::to_vec(binding)?);
    Ok(format!(
        "plan_{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    ))
}

pub(crate) async fn preview(
    defaults: &ConnectionDefaults,
    subject: [u8; 32],
    request: PlanRequest,
) -> Result<WorkflowPlan, PlanError> {
    let [requested] = request.targets.try_into().map_err(|_| PlanError::Targets)?;
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let (workflow, source) = read::with_source(&mut transaction, &request.workflow_id)
        .await?
        .ok_or(PlanError::Missing)?;
    let target = read::target(&mut transaction, &requested.connection_id)
        .await?
        .ok_or(PlanError::TargetMissing)?;
    if workflow.revision != request.workflow_revision || target.revision != requested.revision {
        return Err(PlanError::Stale);
    }
    let patterns = command_blacklist::read_patterns(&mut transaction).await?;
    transaction.commit().await.map_err(anyhow::Error::from)?;
    let parameters = workflow.publication.resolve(request.parameters)?;
    let executable = workflow.publication.allow_submit;
    let mut warnings = Vec::new();
    if !executable {
        warnings.push("preview_only");
    }
    match workflow.publication.risk {
        Risk::ReadOnly => (),
        Risk::Change => warnings.push("configuration_change"),
        Risk::High => warnings.push("high_risk"),
    }
    let mut blockers = Vec::new();
    if !target.enabled {
        blockers.push(PlanBlocker::TargetDisabled);
    }
    if target.host.is_none() || target.port.is_none_or(|port| port == 0) {
        blockers.push(PlanBlocker::IncompleteEndpoint);
    }
    if !target.credential_ready {
        blockers.push(PlanBlocker::CredentialUnavailable);
    }
    if executable
        && target
            .device_profile
            .as_deref()
            .and_then(crate::domain::device::canonical_builtin_profile_name)
            .is_none()
    {
        blockers.push(PlanBlocker::UnsupportedProfile);
    }
    let mut plan_id = None;
    let mut expires_at = None;
    let mut blocks = Vec::new();
    if blockers.is_empty() {
        match render(&source, json!(parameters), &target) {
            Err(reason) => blockers.push(reason),
            Ok(rendered)
                if command_blacklist::check_workflow(&rendered, "preview", &patterns).is_err() =>
            {
                blockers.push(PlanBlocker::ExecutionPolicyDenied);
            }
            Ok(rendered) => {
                let deadline = Utc::now() + TimeDelta::minutes(5);
                let expiry = deadline.to_rfc3339_opts(SecondsFormat::Secs, true);
                let fingerprint =
                    binding(&catalog, &workflow, &source, &target, &patterns, defaults)?;
                let id = preview_id(
                    &catalog.cursor_key,
                    &subject,
                    &(
                        fingerprint,
                        &requested,
                        &parameters,
                        &rendered,
                        &expiry,
                        crate::infrastructure::runtime::new_id(),
                    ),
                )?;
                expires_at = Some(expiry);
                blocks = steps(&rendered);
                if executable {
                    let mut redactor = crate::domain::template::redaction::Redactor::default();
                    redactor.include(&json!(parameters));
                    let snapshot = Snapshot {
                        shared: None,
                        allow_live_output: redactor.is_empty(),
                        plan_id: id.clone(),
                        workflow_id: workflow.workflow_id.clone(),
                        connection_id: requested.connection_id.clone(),
                        fingerprint,
                        workflow: rendered,
                        host: target.host.clone().ok_or(PlanError::Stale)?,
                        port: target.port.ok_or(PlanError::Stale)?,
                    };
                    snapshot
                        .save(&principal(&catalog), &subject, deadline.timestamp())
                        .await?;
                }
                plan_id = Some(id);
            }
        }
    }
    Ok(WorkflowPlan {
        can_submit: executable && plan_id.is_some(),
        plan_id,
        expires_at,
        workflow_id: workflow.workflow_id,
        workflow_revision: workflow.revision,
        targets: [PlannedTarget {
            target: requested,
            name: target.name,
            host: target.host,
            port: target.port,
        }],
        steps: blocks,
        warnings,
        blockers,
        trace_id: None,
    })
}
