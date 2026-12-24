use super::*;
use crate::application::execution::PersistenceOutcome;
use crate::domain::task::TaskOperation;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

const MAX_PENDING_EVENTS: usize = 32;

enum Report {
    Event(TaskEvent),
    Callback(Box<TaskCallback>, PersistenceOutcome),
}

#[derive(Debug, Clone)]
pub(crate) struct TaskReporter {
    sender: Arc<std::sync::Mutex<Option<mpsc::Sender<Report>>>>,
}

impl TaskReporter {
    fn channel() -> (Self, mpsc::Receiver<Report>) {
        let (sender, receiver) = mpsc::channel(MAX_PENDING_EVENTS + 1);
        (
            Self {
                sender: Arc::new(std::sync::Mutex::new(Some(sender))),
            },
            receiver,
        )
    }

    pub(crate) fn event(&self, event: TaskEvent) {
        let sender = self.sender.lock().expect("task reporter poisoned");
        if let Some(sender) = sender.as_ref()
            && sender.capacity() > 1
        {
            let _ = sender.try_send(Report::Event(event));
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.sender
            .lock()
            .expect("task reporter poisoned")
            .is_none()
    }

    pub(crate) fn finish(&self, callback: TaskCallback, outcome: PersistenceOutcome) {
        let sender = self.sender.lock().expect("task reporter poisoned").take();
        if let Some(sender) = sender
            && sender
                .try_send(Report::Callback(Box::new(callback), outcome))
                .is_err()
        {
            warn!("Agent task reporter stopped before callback");
        }
    }
}

impl AgentRegistrar {
    pub(crate) fn start_task_reporter(
        self: Arc<Self>,
        operation: TaskOperation,
        workers: &mut JoinSet<()>,
    ) -> TaskReporter {
        let (reporter, mut reports) = TaskReporter::channel();
        workers.spawn(async move {
            while let Some(report) = reports.recv().await {
                match report {
                    Report::Event(event) => self.report_task_event_best_effort(event).await,
                    Report::Callback(callback, outcome) => {
                        if outcome != PersistenceOutcome::Complete {
                            self.report_async_error_best_effort(
                                AsyncErrorReportInput::new("task_persistence_failed", "Task result could not be fully stored; verify device state before retrying")
                                    .with_task_id(Some(callback.task_id.clone()))
                                    .with_operation(Some(operation.to_string()))
                                    .with_details(Some(json!({"summary_saved":outcome == PersistenceOutcome::SummaryOnly,"execution_status":callback.status}))),
                            ).await;
                            if outcome == PersistenceOutcome::Unavailable {
                                break;
                            }
                        }
                        if self.send_task_callback(&callback).await.is_err() {
                            warn!(%operation, "Agent task callback failed");
                            self.report_async_error_best_effort(
                                AsyncErrorReportInput::new(
                                    "task_callback_failed",
                                    "Agent task callback failed",
                                )
                                .with_task_id(Some(callback.task_id))
                                .with_operation(Some(operation.to_string()))
                                .with_target_url(Some(self.task_callback_report_target()))
                                .with_http_method(Some(
                                    self.report_transport_method_name().to_string(),
                                ))
                                .with_details(Some(json!({
                                    "task_status": callback.status,
                                    "started_at": callback.started_at,
                                    "completed_at": callback.completed_at,
                                    "execution_time_ms": callback.execution_time_ms
                                }))),
                            )
                            .await;
                        }
                        break;
                    }
                }
            }
        });
        reporter
    }

    pub async fn send_task_callback(&self, callback: &TaskCallback) -> Result<()> {
        let payload = GrpcTaskCallbackRequest {
            agent_name: self.config.agent.name.clone(),
            task_id: callback.task_id.clone(),
            status: callback.status.to_string(),
            started_at: callback.started_at.clone(),
            completed_at: callback.completed_at.clone(),
            execution_time_ms: callback.execution_time_ms,
            result_json: callback
                .result
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            error: callback.error.clone(),
            result_summary_json: callback
                .result_summary
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        };
        self.grpc
            .report_task_callback(payload)
            .await
            .with_context(|| {
                format!(
                    "failed to send task callback to netfact-db over gRPC (task_id={}, status={})",
                    callback.task_id, callback.status
                )
            })?;

        Ok(())
    }

    pub async fn send_task_event(&self, event: &TaskEvent) -> Result<()> {
        let payload = GrpcTaskEventRequest {
            task_id: event.task_id.clone(),
            agent_name: event.agent_name.clone(),
            event_type: event.event_type.to_string(),
            message: event.message.clone(),
            level: event.level.to_string(),
            stage: event.stage.clone(),
            progress: event.progress.map(u32::from),
            details_json: event
                .details
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            occurred_at: event.occurred_at.clone(),
        };
        self.grpc.report_task_event(payload).await.with_context(|| {
                    format!(
                        "failed to send task event to netfact-db over gRPC (task_id={}, event_type={}, stage={:?})",
                        event.task_id, event.event_type, event.stage
                    )
                })?;

        Ok(())
    }

    pub async fn report_task_event_best_effort(&self, event: TaskEvent) {
        if self.send_task_event(&event).await.is_err() {
            warn!(event_type = %event.event_type, "task event report failed");
        }
    }

    pub async fn report_async_error(&self, input: AsyncErrorReportInput) -> Result<()> {
        let payload = GrpcReportErrorRequest {
            name: self.config.agent.name.clone(),
            category: input.category,
            kind: input.kind,
            severity: input.severity,
            occurred_at: Utc::now().to_rfc3339(),
            task_id: input.task_id,
            operation: input.operation,
            target_url: input.target_url,
            http_method: input.http_method,
            http_status: input.http_status.map(u32::from),
            retryable: input.retryable,
            message: input.message,
            details_json: input.details.map(|value| value.to_string()),
        };
        self.grpc
            .report_error(payload)
            .await
            .context("failed to send async error report to netfact-db")?;

        Ok(())
    }

    pub async fn report_async_error_best_effort(&self, input: AsyncErrorReportInput) {
        if let Err(err) = self.report_async_error(input).await {
            warn!("netfact async error report failed: {}", err);
        }
    }

    pub(super) fn reporting_target(&self, grpc_method: &str) -> String {
        format!(
            "{}{grpc_method}",
            self.config.netfact.endpoint.trim_end_matches('/')
        )
    }

    pub(super) fn reporting_http_method(&self) -> &'static str {
        "GRPC"
    }

    pub fn task_callback_report_target(&self) -> String {
        self.reporting_target("/netfact.agent.v1.AgentReportingService/ReportTaskCallback")
    }

    #[allow(dead_code)]
    pub fn task_event_report_target(&self) -> String {
        self.reporting_target("/netfact.agent.v1.AgentReportingService/ReportTaskEvent")
    }

    pub fn report_transport_method_name(&self) -> &'static str {
        "GRPC"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::task::{TaskEventLevel, TaskEventType, TaskStatus};

    #[test]
    fn agent_tasks_preserve_report_order_and_reserve_the_callback_slot() {
        let (reporter, mut reports) = TaskReporter::channel();
        let event = |index: usize| TaskEvent {
            task_id: "id".into(),
            agent_name: "fixture".into(),
            event_type: TaskEventType::Progress,
            level: TaskEventLevel::Info,
            stage: None,
            message: index.to_string(),
            progress: None,
            details: None,
            occurred_at: Utc::now().to_rfc3339(),
        };
        for index in 0..MAX_PENDING_EVENTS + 5 {
            reporter.event(event(index));
        }
        let callback = TaskCallback {
            task_id: "id".into(),
            agent_name: "fixture".into(),
            status: TaskStatus::Success,
            started_at: Utc::now().to_rfc3339(),
            completed_at: Utc::now().to_rfc3339(),
            execution_time_ms: 1,
            result_summary: None,
            error: None,
            result: None,
        };
        reporter.finish(callback.clone(), PersistenceOutcome::Complete);
        for index in 0..MAX_PENDING_EVENTS {
            let Report::Event(received) = reports.try_recv().unwrap() else {
                panic!("callback overtook an event");
            };
            assert_eq!(received.message, index.to_string());
        }
        reporter.event(event(100));
        reporter.finish(callback, PersistenceOutcome::Unavailable);
        assert!(matches!(
            reports.try_recv(),
            Ok(Report::Callback(_, PersistenceOutcome::Complete))
        ));
        assert!(matches!(
            reports.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }
}
