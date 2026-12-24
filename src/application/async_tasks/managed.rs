use super::*;
use crate::agent::registration::TaskReporter;
use crate::infrastructure::db::task_store::AgentTaskSource;
use crate::interfaces::api::models::AsyncTaskAcceptedResponse;
use futures_util::FutureExt;
use netfact_protocol::control::MAX_CONTROL_INFLIGHT;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;
use std::time::Duration;
use tokio::task::JoinSet;

#[derive(Default)]
pub(crate) struct AgentTasks {
    admissions: task_store::AgentAdmissions,
    executions: Mutex<JoinSet<()>>,
    finalizers: Mutex<JoinSet<()>>,
    reports: Mutex<JoinSet<()>>,
}

impl AgentTasks {
    pub(crate) fn start_reporting(
        &self,
        state: &AppState,
        operation: TaskOperation,
    ) -> Result<TaskReporter, ApiError> {
        let registrar = state
            .registrar()
            .ok_or_else(|| ApiError::service_unavailable("Agent is unavailable"))?;
        let mut reports = self.reports.lock().expect("task report registry poisoned");
        reap(&mut reports);
        if reports.len() >= MAX_CONTROL_INFLIGHT * 2 {
            warn!(%operation, "Agent task reporting capacity exhausted");
            return Err(ApiError::service_unavailable(
                "Agent reporting capacity exhausted",
            ));
        }
        Ok(registrar.start_task_reporter(operation, &mut reports))
    }

    pub(crate) fn finalize(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut finalizers = self
            .finalizers
            .lock()
            .expect("task finalizer registry poisoned");
        reap(&mut finalizers);
        finalizers.spawn(task);
    }

    pub(crate) fn interrupt(&self, state: Arc<AppState>, context: TaskReportContext) {
        self.finalize(async move {
            fail_unfinished_task(
                &state,
                context,
                "Task interrupted; verify device state before retrying",
            )
            .await;
        });
    }

    pub(crate) async fn drain(&self) {
        let mut executions =
            std::mem::take(&mut *self.executions.lock().expect("task registry poisoned"));
        join_tasks(&mut executions).await;
        loop {
            let mut finalizers = std::mem::take(
                &mut *self
                    .finalizers
                    .lock()
                    .expect("task finalizer registry poisoned"),
            );
            if finalizers.is_empty() {
                break;
            }
            join_tasks(&mut finalizers).await;
        }
        let mut reports =
            std::mem::take(&mut *self.reports.lock().expect("task report registry poisoned"));
        if tokio::time::timeout(Duration::from_secs(3), join_tasks(&mut reports))
            .await
            .is_err()
        {
            warn!(
                remaining = reports.len(),
                "timed out draining Agent task reports"
            );
            reports.shutdown().await;
        }
    }
}

async fn prepare_task(
    state: &AppState,
    context: &mut TaskReportContext,
    source: AgentTaskSource,
) -> Result<task_store::PendingAgentTask, ApiError> {
    state
        .run_until_shutdown(async {
            let pending = state
                .agent_tasks()
                .admissions
                .prepare(&context.task_id, context.operation, source)
                .await
                .map_err(|_| admission_error(context.operation))?
                .ok_or_else(|| ApiError::conflict("task_id already exists"))?;
            context.reporter = Some(
                state
                    .agent_tasks()
                    .start_reporting(state, context.operation)?,
            );
            Ok(pending)
        })
        .await
}

fn admission_error(operation: TaskOperation) -> ApiError {
    warn!(%operation, "failed to persist Agent task acceptance");
    ApiError::service_unavailable("Unable to accept task")
}

pub(crate) async fn start_inline_task(
    state: &Arc<AppState>,
    context: &mut TaskReportContext,
) -> Result<Option<RunningTaskGuard>, ApiError> {
    let pending = prepare_task(state, context, AgentTaskSource::Inline).await?;
    if *state.subscribe_shutdown().borrow() {
        return Err(ApiError::service_unavailable("Agent is shutting down"));
    }
    let (reply, receipt) = oneshot::channel();
    let owner = state.clone();
    let context = context.clone();
    state.agent_tasks().finalize(async move {
        let result = pending
            .commit()
            .await
            .map_err(|_| admission_error(context.operation))
            .map(|()| {
                owner.acquire_task_guard(true).map(|mut guard| {
                    guard.interrupted = Some(context);
                    guard
                })
            });
        let _ = reply.send(result);
    });
    receipt
        .await
        .map_err(|_| ApiError::service_unavailable("Unable to start task"))?
}

async fn fail_unfinished_task(state: &Arc<AppState>, context: TaskReportContext, message: &str) {
    let callback =
        build_task_callback::<()>(state, &context, &Err(ApiError::internal(message)), None);
    let event = TaskEventInput::new("failed", message)
        .with_stage(context.operation.as_str())
        .with_level("error")
        .with_progress(Some(100));
    emit_task_event(state, &Some(context.clone()), event).await;
    let _ = finish_task_callback(&context, callback).await;
}

fn reap(tasks: &mut JoinSet<()>) {
    while let Some(result) = tasks.try_join_next() {
        if result.is_err() {
            warn!("Agent worker terminated unexpectedly");
        }
    }
}

async fn join_tasks(tasks: &mut JoinSet<()>) {
    while let Some(result) = tasks.join_next().await {
        if result.is_err() {
            warn!("Agent worker terminated unexpectedly during shutdown");
        }
    }
}

pub(crate) fn require_managed_async_task(
    operation: TaskOperation,
    task_id: Option<String>,
    managed: bool,
) -> Result<TaskReportContext, ApiError> {
    if !managed {
        return Err(ApiError::bad_request(format!(
            "{operation} async endpoint requires agent mode"
        )));
    }
    TaskReportContext::from_request(operation, task_id, true).ok_or_else(|| {
        ApiError::bad_request(format!("{operation} async endpoint requires task_id"))
    })
}

async fn queue_task<Response, Task>(
    state: Arc<AppState>,
    operation: TaskOperation,
    task_id: Option<String>,
    execute: impl FnOnce(Arc<AppState>) -> Task + Send + 'static,
) -> Result<AsyncTaskAcceptedResponse, ApiError>
where
    Task: Future<Output = Result<Response, ApiError>> + Send + 'static,
{
    let mut context = require_managed_async_task(operation, task_id, state.is_managed())?;
    let tasks = state.agent_tasks();
    let task_id = context.task_id.clone();
    let (mut reply, receipt) = oneshot::channel();
    let owner = state.clone();
    let worker = async move {
        let pending = tokio::select! {
            biased;
            _ = reply.closed() => return,
            result = prepare_task(&owner, &mut context, AgentTaskSource::Queued) => result,
        };
        let pending = match pending {
            Ok(pending) => pending,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        if *owner.subscribe_shutdown().borrow() || reply.is_closed() {
            let _ = reply.send(Err(ApiError::service_unavailable("Agent is shutting down")));
            return;
        }
        if pending.commit().await.is_err() {
            let _ = reply.send(Err(admission_error(operation)));
            return;
        }
        let _ = reply.send(Ok(()));
        let mut scoped = (*owner).clone();
        scoped.accepted_task = Some(context.clone());
        let scoped = Arc::new(scoped);
        let message = {
            let result = AssertUnwindSafe(async { execute(scoped.clone()).await })
                .catch_unwind()
                .await;
            if context.is_finished() {
                return;
            }
            match result {
                Ok(Err(error)) => error.message,
                Ok(Ok(_)) => {
                    "Task ended without a result; verify device state before retrying".into()
                }
                Err(_) => "Task interrupted; verify device state before retrying".into(),
            }
        };
        fail_unfinished_task(&scoped, context, &message).await;
    };
    {
        let mut executions = tasks.executions.lock().expect("task registry poisoned");
        if *state.subscribe_shutdown().borrow() {
            return Err(ApiError::service_unavailable("Agent is shutting down"));
        }
        reap(&mut executions);
        if executions.len() >= MAX_CONTROL_INFLIGHT {
            return Err(ApiError::service_unavailable(
                "Agent task concurrency limit reached",
            ));
        }
        executions.spawn(worker);
    }
    receipt.await.map_err(|_| admission_error(operation))??;
    Ok(AsyncTaskAcceptedResponse {
        accepted: true,
        task_id,
        operation,
        status: TaskStatus::Queued,
    })
}

pub(crate) async fn queue_exec_async_task(
    state: Arc<AppState>,
    req: ExecRequest,
) -> Result<AsyncTaskAcceptedResponse, ApiError> {
    queue_task(
        state,
        TaskOperation::Exec,
        req.task.task_id.clone(),
        move |state| exec_command(state, req),
    )
    .await
}

pub(crate) async fn queue_template_async_task(
    state: Arc<AppState>,
    req: ExecuteTemplateRequest,
) -> Result<AsyncTaskAcceptedResponse, ApiError> {
    queue_task(
        state,
        TaskOperation::TemplateExecute,
        req.task.task_id.clone(),
        move |state| execute_template(state, req),
    )
    .await
}

pub(crate) async fn queue_tx_workflow_async_task(
    state: Arc<AppState>,
    req: ExecuteTxWorkflowRequest,
) -> Result<AsyncTaskAcceptedResponse, ApiError> {
    queue_task(
        state,
        TaskOperation::TxWorkflow,
        req.task.task_id.clone(),
        move |state| execute_tx_workflow(state, req),
    )
    .await
}

pub(crate) async fn queue_orchestration_async_task(
    state: Arc<AppState>,
    req: ExecuteOrchestrationRequest,
) -> Result<AsyncTaskAcceptedResponse, ApiError> {
    queue_task(
        state,
        TaskOperation::Orchestrate,
        req.task.task_id.clone(),
        move |state| execute_orchestration(state, req),
    )
    .await
}
