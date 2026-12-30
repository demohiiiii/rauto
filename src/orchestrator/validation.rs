use super::OrchestrationPlan;
#[cfg(test)]
use super::TxWorkflowAction;
use super::targets as orchestrator_targets;
use anyhow::{Result, anyhow};
use std::sync::Arc;

pub(crate) struct ResolvedPlan(pub(super) Arc<OrchestrationPlan>);

#[cfg(feature = "server")]
impl ResolvedPlan {
    pub(crate) fn target_names(&self) -> Vec<String> {
        self.0
            .stages
            .iter()
            .flat_map(|stage| &stage.jobs)
            .flat_map(|job| job.targets.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

pub(crate) async fn resolve_plan(mut plan: OrchestrationPlan) -> Result<ResolvedPlan> {
    crate::domain::orchestration::validate_plan(&plan)?;
    for stage in &mut plan.stages {
        for (job_idx, job) in stage.jobs.iter_mut().enumerate() {
            let resolved_targets =
                orchestrator_targets::resolve_job_targets(&stage.name, job).await?;
            if resolved_targets.is_empty() {
                return Err(anyhow!(
                    "stage '{}' job {} resolved no targets",
                    stage.name,
                    job_idx + 1
                ));
            }
            job.targets = resolved_targets;
            job.target_groups.clear();
            job.target_tags.clear();
        }
    }
    Ok(ResolvedPlan(Arc::new(plan)))
}

#[cfg(test)]
pub(super) fn validate_tx_workflow_action(scope: &str, action: &TxWorkflowAction) -> Result<()> {
    crate::domain::orchestration::validate_tx_workflow_action(scope, action).map_err(Into::into)
}
