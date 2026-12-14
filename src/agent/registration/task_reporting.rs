use super::*;

impl AgentRegistrar {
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
        if let Err(err) = self.send_task_event(&event).await {
            warn!("task event report failed: {}", err);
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
