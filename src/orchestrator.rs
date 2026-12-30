use crate::application::options::ConnectionDefaults;
use crate::config::linux_shell::LinuxShellFlavor;
use crate::config::ssh_security::SshSecurityProfile;
use crate::domain::orchestration::{
    action_kind_name, build_job_result, build_stage_result, job_name,
};
use crate::domain::template::redaction::Redactor;
use crate::interfaces::api::models::RecordLevel;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

mod execution;
mod execution_actions;
mod preview;
#[cfg(any(feature = "cli", test))]
mod render;
mod targets;
mod template_resolver;
mod validation;
pub(crate) use self::preview::preview_plan_commands;
pub(crate) use self::validation::{ResolvedPlan, resolve_plan};
pub use crate::domain::orchestration::{
    CompensationExecutionResult, JobExecutionResult, OrchestrationAction,
    OrchestrationExecutionResult, OrchestrationJob, OrchestrationPlan, OrchestrationRuntimeEvent,
    OrchestrationStage, StageExecutionResult, StageStatus, StageStrategy, TargetExecutionResult,
    TargetStatus, TxWorkflowAction,
};
#[cfg(feature = "cli")]
pub(crate) use render::{render_execution_result, render_plan};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrchestrationTarget {
    pub name: Option<String>,
    pub connection: Option<String>,
    #[serde(default)]
    pub credential_id: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub ssh_security: Option<SshSecurityProfile>,
    pub linux_shell_flavor: Option<LinuxShellFlavor>,
    pub device_profile: Option<String>,
    #[serde(default)]
    pub vars: Value,
}

#[derive(Debug, Clone)]
struct ActionExecutionOutcome {
    operation: String,
    success: bool,
    error: Option<String>,
    tx_result: Option<Value>,
    workflow_result: Option<Value>,
    recording_jsonl: Option<String>,
}

pub type OrchestrationEventHook = Arc<
    dyn Fn(OrchestrationRuntimeEvent) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync,
>;

#[derive(Clone)]
pub(crate) struct PlanContext {
    defaults: ConnectionDefaults,
    #[cfg(feature = "server")]
    shared: Arc<
        std::collections::HashMap<
            String,
            tokio::sync::Mutex<crate::application::shared_sessions::SharedRun>,
        >,
    >,
}

impl PlanContext {
    pub(crate) fn new(defaults: &ConnectionDefaults) -> Self {
        Self {
            defaults: defaults.clone(),
            #[cfg(feature = "server")]
            shared: Arc::default(),
        }
    }

    #[cfg(feature = "server")]
    pub(crate) fn bind(mut self, batch: crate::application::shared_sessions::SharedBatch) -> Self {
        self.shared = Arc::new(
            batch
                .into_iter()
                .map(|(name, run)| (name, tokio::sync::Mutex::new(run)))
                .collect(),
        );
        self
    }

    async fn resolve(
        &self,
        conn: crate::EffectiveConnection,
    ) -> Result<crate::EffectiveConnection> {
        #[cfg(feature = "server")]
        if conn
            .connection_name
            .as_ref()
            .is_some_and(|name| self.shared.contains_key(name))
        {
            return Ok(conn);
        }
        crate::resolve_autodetect_connection(conn).await
    }
}

pub(crate) async fn execute_loaded_plan_with_events(
    plan: &ResolvedPlan,
    redactor: &Redactor,
    opts: &PlanContext,
    record_level: RecordLevel,
    event_hook: Option<OrchestrationEventHook>,
) -> Result<OrchestrationExecutionResult> {
    let result = execution::execute_plan(&plan.0, redactor, opts, record_level, event_hook).await;
    #[cfg(feature = "server")]
    for run in opts.shared.values() {
        run.lock()
            .await
            .finish(result.as_ref().is_ok_and(|plan| plan.success));
    }
    result
}

fn build_skipped_stage(
    stage: &OrchestrationStage,
    fail_fast: bool,
    jobs: Vec<JobExecutionResult>,
) -> StageExecutionResult {
    let mut stage_result = build_stage_result(stage, fail_fast, jobs);
    stage_result.status = StageStatus::Skipped;
    stage_result
}

fn build_skipped_job(
    job: &OrchestrationJob,
    idx: usize,
    fail_fast: bool,
    targets: &[OrchestrationTarget],
) -> JobExecutionResult {
    let results = targets
        .iter()
        .enumerate()
        .map(|(target_idx, target)| build_skipped_target(target, target_idx))
        .collect::<Vec<_>>();
    let mut job_result = build_job_result(job, idx, fail_fast, results);
    job_result.status = StageStatus::Skipped;
    job_result
}

fn build_skipped_target(target: &OrchestrationTarget, idx: usize) -> TargetExecutionResult {
    TargetExecutionResult {
        label: target_label(target, idx),
        connection_name: target.connection.clone(),
        host: target.host.clone(),
        status: TargetStatus::Skipped,
        operation: "skipped".to_string(),
        duration_ms: 0,
        error: Some("skipped due to fail_fast".to_string()),
        tx_result: None,
        workflow_result: None,
        recording_jsonl: None,
        compensation: None,
    }
}

fn target_label(target: &OrchestrationTarget, idx: usize) -> String {
    target
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| target.connection.clone())
        .or_else(|| target.host.clone())
        .unwrap_or_else(|| format!("target-{}", idx + 1))
}

#[cfg(test)]
mod tests;
