use crate::limits::{DEFAULT_EXECUTION_CONCURRENCY, ExecutionLease, Limits};
use crate::session::{
    Command, CommandFlow, CommandFlowOutput, ConnectionRequest, DeviceSession, ExecutionContext,
    Output, SessionEvent, SessionOperationExecutionError, SessionOperationOutput,
    SessionRecordLevel, SshConnectionManager, TxWorkflow, TxWorkflowResult,
};
use crate::{ConnectError, RenderError, Renderer};
use std::sync::Arc;
use tokio::sync::Semaphore;

/// An independent connection pool and execution budget. Clones share both.
/// Create one engine per application or tenant and reuse it across tasks.
/// Calls use the caller's Tokio runtime and supplied connection settings.
#[derive(Clone)]
pub struct Engine {
    pub(crate) manager: SshConnectionManager,
    limits: Arc<Limits>,
}

/// Configure an isolated engine before creating any connections.
pub struct EngineBuilder {
    max_concurrency: usize,
}

/// The requested limit is zero or exceeds Tokio's semaphore capacity.
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidConcurrency(pub usize);

/// A session transcript could not be read or encoded.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RecordingError(#[source] Box<ConnectError>);

impl std::fmt::Display for InvalidConcurrency {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "max_concurrency must be in 1..={}, got {}",
            Semaphore::MAX_PERMITS,
            self.0
        )
    }
}

impl std::error::Error for InvalidConcurrency {}

impl EngineBuilder {
    /// Limit concurrent operations across distinct devices. The default is four.
    #[must_use]
    pub fn max_concurrency(mut self, limit: usize) -> Self {
        self.max_concurrency = limit;
        self
    }

    /// Validate the concurrency limit before allocating the pool.
    ///
    /// # Errors
    /// Returns [`InvalidConcurrency`] for zero or a limit above Tokio's semaphore capacity.
    pub fn build(self) -> Result<Engine, InvalidConcurrency> {
        if !(1..=Semaphore::MAX_PERMITS).contains(&self.max_concurrency) {
            return Err(InvalidConcurrency(self.max_concurrency));
        }
        Ok(Engine::new(
            self.max_concurrency,
            SshConnectionManager::new(),
        ))
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(DEFAULT_EXECUTION_CONCURRENCY, SshConnectionManager::new())
    }
}

impl Engine {
    fn new(capacity: usize, manager: SshConnectionManager) -> Self {
        Self {
            manager,
            limits: Arc::new(Limits::new(capacity)),
        }
    }

    /// Configure an engine with its own pool and device locks.
    pub fn builder() -> EngineBuilder {
        EngineBuilder {
            max_concurrency: DEFAULT_EXECUTION_CONCURRENCY,
        }
    }

    /// Reserve a device for an operation performed directly through rneter.
    /// Drop the lease before calling another engine operation for the same device.
    pub async fn acquire(&self, host: &str, port: u16) -> ExecutionLease {
        self.limits.acquire(host, port).await
    }

    /// Open an exclusive session. The device and concurrency slot remain reserved
    /// until the session is dropped. Pass `None` to disable recording.
    ///
    /// # Errors
    /// Returns validation or connection errors after any configured retries.
    pub async fn connect(
        &self,
        request: ConnectionRequest,
        context: ExecutionContext,
        recording: Option<SessionRecordLevel>,
    ) -> Result<Session, ConnectError> {
        context.retry_policy.validate()?;
        let lease = self.acquire(&request.addr, request.port).await;
        let device = self
            .manager
            .open_session(request, context, recording)
            .await?;
        Ok(Session {
            device,
            recording,
            _lease: lease,
        })
    }

    /// Execute an unrecorded command. Check `Output::success` for device-level failures.
    ///
    /// # Errors
    /// Returns validation, connection or execution errors.
    pub async fn execute(
        &self,
        request: ConnectionRequest,
        context: ExecutionContext,
        command: Command,
    ) -> Result<Output, ConnectError> {
        self.connect(request, context, None)
            .await?
            .execute(command)
            .await
    }

    /// Validate before connecting and hold the device lock through any rollback.
    /// Inspect `TxWorkflowResult::committed` and the rollback results on success.
    ///
    /// # Errors
    /// Returns a validation error or an error preventing workflow execution.
    pub async fn execute_workflow(
        &self,
        request: ConnectionRequest,
        context: ExecutionContext,
        workflow: TxWorkflow,
    ) -> Result<TxWorkflowResult, ConnectError> {
        workflow.validate()?;
        context.retry_policy.validate()?;
        let _lease = self.acquire(&request.addr, request.port).await;
        Box::pin(
            self.manager
                .execute_tx_workflow_with_context(request, workflow, context),
        )
        .await
    }

    /// Close currently pooled connections across all clones. Stop submitting work first.
    ///
    /// # Errors
    /// Returns a connection error if closing the pool fails.
    pub async fn close_all(&self) -> Result<usize, ConnectError> {
        self.manager.close_all().await
    }
}

/// A device operation scoped to a pool, a recording interval and an execution lease.
pub struct Session {
    device: DeviceSession,
    recording: Option<SessionRecordLevel>,
    _lease: ExecutionLease,
}

impl Session {
    /// Execute one structured command with the session's connection settings.
    ///
    /// # Errors
    /// Returns validation, connection or execution errors.
    pub async fn execute(&self, command: Command) -> Result<Output, ConnectError> {
        self.device.execute_command(command).await
    }

    /// Execute a command sequence using the flow's error and step limits.
    ///
    /// # Errors
    /// Returns the underlying error. Use [`Self::execute_flow_detailed`] to retain steps.
    pub async fn execute_flow(&self, flow: CommandFlow) -> Result<CommandFlowOutput, ConnectError> {
        self.device.execute_flow(flow).await
    }

    /// Execute a flow with per-step results across attempts.
    ///
    /// # Errors
    /// Inspect [`SessionOperationExecutionError::partial_output`] for completed steps.
    pub async fn execute_flow_detailed(
        &self,
        flow: CommandFlow,
    ) -> Result<SessionOperationOutput, SessionOperationExecutionError> {
        self.device.execute_flow_detailed(flow).await
    }

    /// Export this session's recording. Key-events mode keeps command output only.
    ///
    /// # Errors
    /// Returns [`RecordingError`] if reading or encoding the transcript fails.
    pub fn recording_jsonl(&self) -> Result<Option<String>, RecordingError> {
        self.device
            .recording_jsonl(|event| {
                self.recording != Some(SessionRecordLevel::KeyEventsOnly)
                    || matches!(event, SessionEvent::CommandOutput { .. })
            })
            .map_err(|error| RecordingError(Box::new(error)))
    }
}

impl Renderer<'_> {
    /// Render the command text and expand multiline input using rneter's delivery rules.
    /// All rendering and expansion completes before the caller opens a connection.
    ///
    /// # Errors
    /// Returns a template error or [`RenderError::Command`] if expansion fails.
    pub fn render_flow(
        &self,
        mut command: Command,
        variables: serde_json::Value,
    ) -> Result<CommandFlow, RenderError> {
        command.command = self.render_string(&command.command, variables)?;
        command
            .into_flow()
            .map_err(|error| RenderError::Command(Box::new(error)))
    }
}
