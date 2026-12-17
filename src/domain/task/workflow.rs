use super::{
    TaskEventType, TaskOperation, TaskResultOutcome, TaskResultSummary, TaskStatus,
    build_result_summary, result_counts_with_skipped, task_result_with_counts,
    task_result_with_details,
};
use rneter::session::{TxResult, TxStepExecutionState, TxStepRollbackState};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkflowStatus {
    Queued,
    Running,
    Cancelling,
    Cancelled,
    Success,
    Failed,
    Interrupted,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkflowReason {
    PlanStale,
    SnapshotUnavailable,
    PreparationFailed,
    ExecutionFailed,
    BlockFailed,
    Interrupted,
    Cancelled,
}

impl WorkflowReason {
    pub fn summary(self, succeeded: u64) -> TaskResultSummary {
        let message = match self {
            Self::PlanStale => "Workflow authorization, policy or target changed",
            Self::SnapshotUnavailable => "Cannot load queued workflow. Preview again.",
            Self::PreparationFailed => "Cannot prepare workflow execution",
            Self::ExecutionFailed => {
                "Workflow execution failed. Verify device state before retrying."
            }
            Self::BlockFailed => "Workflow block failed. Verify device state.",
            Self::Interrupted => {
                "Workflow interrupted. Verify device state manually before retrying."
            }
            Self::Cancelled => "Workflow cancelled. Verify any completed changes.",
        };
        let outcome = if succeeded > 0 {
            TaskResultOutcome::PartialSuccess
        } else {
            TaskResultOutcome::Failed
        };
        task_result_with_details(
            build_result_summary(TaskOperation::TxWorkflow, outcome, message),
            serde_json::json!({"reason": self}),
        )
    }
}

#[derive(Default)]
pub(crate) struct WorkflowProgress {
    pub succeeded: u64,
    pub failed: u64,
}

impl WorkflowProgress {
    pub fn record(&mut self, result: &TxResult) -> BlockProgress {
        if result.committed {
            self.succeeded += 1;
        } else {
            self.failed += 1;
        }
        BlockProgress::from_result((self.succeeded + self.failed) as usize, result)
    }

    pub fn summary(&self, total: u64, reason: Option<WorkflowReason>) -> TaskResultSummary {
        let summary = match reason {
            Some(reason) => reason.summary(self.succeeded),
            None if self.failed > 0 => WorkflowReason::BlockFailed.summary(self.succeeded),
            None => build_result_summary(
                TaskOperation::TxWorkflow,
                TaskResultOutcome::Success,
                "Workflow completed",
            ),
        };
        let skipped = if matches!(
            reason,
            Some(WorkflowReason::ExecutionFailed | WorkflowReason::Interrupted)
        ) {
            0
        } else {
            total - self.succeeded - self.failed
        };
        task_result_with_counts(
            summary,
            result_counts_with_skipped(total, self.succeeded, self.failed, skipped),
        )
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct StepProgress {
    pub step: usize,
    pub execution: TxStepExecutionState,
    pub rollback: TxStepRollbackState,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct BlockProgress {
    pub block: usize,
    pub committed: bool,
    pub steps: Vec<StepProgress>,
}

#[derive(Serialize)]
pub(crate) struct WorkflowEvent {
    pub seq: u64,
    pub event_type: TaskEventType,
    pub stage: WorkflowStatus,
    pub occurred_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<BlockProgress>,
}

impl BlockProgress {
    fn from_result(block: usize, result: &TxResult) -> Self {
        Self {
            block,
            committed: result.committed,
            steps: result
                .step_results
                .iter()
                .map(|item| StepProgress {
                    step: item.step_index + 1,
                    execution: item.execution_state,
                    rollback: item.rollback_state,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct BlockCounts {
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub skipped: u64,
    pub pending: u64,
    pub unknown: u64,
}

pub(crate) struct WorkflowTask {
    pub connection_id: String,
    pub status: WorkflowStatus,
    pub outcome: Option<TaskResultOutcome>,
    pub reason: Option<WorkflowReason>,
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
}

impl WorkflowTask {
    pub fn counts(&self) -> BlockCounts {
        let remaining = self.total - self.succeeded - self.failed;
        let (skipped, pending, unknown) = match self.status {
            WorkflowStatus::Queued | WorkflowStatus::Running | WorkflowStatus::Cancelling => {
                (0, remaining, 0)
            }
            WorkflowStatus::Interrupted => (0, 0, remaining),
            WorkflowStatus::Failed if self.reason == Some(WorkflowReason::ExecutionFailed) => {
                (0, 0, remaining)
            }
            _ => (remaining, 0, 0),
        };
        BlockCounts {
            total: self.total,
            succeeded: self.succeeded,
            failed: self.failed,
            skipped,
            pending,
            unknown,
        }
    }
}

impl WorkflowStatus {
    pub fn from_task(status: TaskStatus, cancelling: bool, reason: Option<WorkflowReason>) -> Self {
        match status {
            TaskStatus::Queued => Self::Queued,
            TaskStatus::Running if cancelling => Self::Cancelling,
            TaskStatus::Running => Self::Running,
            TaskStatus::Success => Self::Success,
            TaskStatus::Failed => match reason {
                Some(WorkflowReason::Cancelled) => Self::Cancelled,
                Some(WorkflowReason::Interrupted) => Self::Interrupted,
                _ => Self::Failed,
            },
        }
    }
}

pub(crate) fn summary_reason(summary: &TaskResultSummary) -> Option<WorkflowReason> {
    let reason = summary.details.as_ref()?.get("reason")?;
    WorkflowReason::deserialize(reason).ok()
}
