use super::{RunError, Snapshot, db, inventory_catalog, store};
use crate::application::{
    options::ConnectionDefaults,
    shared_sessions::{SharedRun, needs_private_output},
    state::AppState,
};
use crate::domain::task::workflow::{WorkflowProgress, WorkflowReason};
use anyhow::Result;
use db::keyring_store::MasterKeyError;
use rneter::session::{ConnectionRequest, ExecutionContext, RollbackPolicy, TxWorkflow};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

pub(crate) async fn recover() -> Result<()> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    for (task_id, succeeded) in store::running(&mut transaction).await? {
        let summary = WorkflowReason::Interrupted.summary(succeeded);
        store::finish(&mut transaction, &task_id, &summary, true).await?;
    }
    transaction.commit().await?;
    Ok(())
}

async fn prepare(
    snapshot: &Snapshot,
    connection: &mut sqlx::SqliteConnection,
    defaults: &ConnectionDefaults,
) -> Result<(ConnectionRequest, ExecutionContext), RunError> {
    let catalog = inventory_catalog::read(connection).await?;
    let target = snapshot.recheck(connection, &catalog, defaults).await?;
    let profile = target
        .device_profile
        .as_deref()
        .and_then(crate::domain::device::canonical_builtin_profile_name)
        .ok_or(RunError::Stale)?;
    let handler = crate::config::template_loader::load_device_profile_for_connection(
        profile,
        target.linux_shell_flavor.or(defaults.linux_shell_flavor),
    )?;
    let credential = db::device_credential_store::resolve_credential_on(
        connection,
        target.credential_id.as_deref().ok_or(RunError::Stale)?,
    )
    .await?;
    let enable_password = credential.runtime_enable_password();
    let request = crate::manager_connection_request(
        credential.username,
        snapshot.host.clone(),
        snapshot.port,
        credential.auth,
        enable_password,
        handler,
        target.output_encoding,
    );
    let context = crate::manager_execution_context_with_security(
        None,
        target
            .ssh_security
            .or(defaults.ssh_security)
            .unwrap_or_default(),
        target.connect_timeout_secs,
    );
    Ok((request, context))
}

pub(crate) async fn process_next(state: &Arc<AppState>) -> Result<bool> {
    let Some((plan_id, task_id, encrypted)) = store::next().await? else {
        return Ok(false);
    };
    let snapshot = match Snapshot::open(&plan_id, &encrypted).await {
        Ok(snapshot) => snapshot,
        Err(error) if error.is::<MasterKeyError>() => return Err(error),
        Err(_) => {
            let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
            let summary = WorkflowReason::SnapshotUnavailable.summary(0);
            store::finish(&mut transaction, &task_id, &summary, false).await?;
            transaction.commit().await?;
            return Ok(true);
        }
    };
    let engine = &state.defaults.engine;
    let mut shutdown = state.subscribe_shutdown();
    let lease = engine.acquire(&snapshot.host, snapshot.port);
    tokio::pin!(lease);
    let _lease = loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return Ok(false),
            acquired = &mut lease => break acquired,
            _ = state.workflow_queue().notified() => (),
        }
        if !store::queued(&task_id).await? {
            return Ok(true);
        }
    };
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let (request, context) = match prepare(&snapshot, &mut transaction, &state.defaults).await {
        Ok(inputs) => inputs,
        Err(error) => {
            let reason = match error {
                RunError::Stale => WorkflowReason::PlanStale,
                _ => WorkflowReason::PreparationFailed,
            };
            store::finish(&mut transaction, &task_id, &reason.summary(0), false).await?;
            transaction.commit().await?;
            return Ok(true);
        }
    };
    if *shutdown.borrow() || !store::claim(&mut transaction, &task_id).await? {
        return Ok(false);
    }
    transaction.commit().await?;
    let _guard = state.acquire_task_guard(true);
    let shared = if let Some(binding) = snapshot.shared {
        match binding
            .acquire(&state.bastion.sessions, &snapshot.connection_id)
            .await
        {
            Ok(mut run) => {
                if !snapshot.allow_live_output
                    || needs_private_output(
                        &snapshot.workflow,
                        &Default::default(),
                        &request.auth,
                        request.enable_password.as_deref(),
                    )
                {
                    run.suppress_output();
                }
                Some(run)
            }
            Err(reason) => {
                tracing::warn!(%task_id, code=reason.code(), "shared workflow terminal unavailable");
                connection_failed(
                    &task_id,
                    &WorkflowProgress::default(),
                    snapshot.workflow.blocks.len() as u64,
                )
                .await?;
                return Ok(true);
            }
        }
    } else {
        None
    };
    execute(
        state,
        &task_id,
        request,
        context,
        snapshot.workflow,
        shared,
        shutdown,
    )
    .await?;
    Ok(true)
}

fn execution_units(workflow: TxWorkflow) -> Vec<TxWorkflow> {
    if workflow
        .blocks
        .iter()
        .any(|block| !matches!(block.rollback_policy, RollbackPolicy::None))
    {
        return vec![workflow];
    }
    workflow
        .blocks
        .into_iter()
        .map(|block| TxWorkflow {
            name: workflow.name.clone(),
            fail_fast: workflow.fail_fast,
            blocks: vec![block],
        })
        .collect()
}

async fn execute(
    state: &AppState,
    task_id: &str,
    request: ConnectionRequest,
    context: ExecutionContext,
    workflow: TxWorkflow,
    mut shared: Option<SharedRun>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let manager = &state.defaults.engine.manager;
    let total = workflow.blocks.len() as u64;
    let fail_fast = workflow.fail_fast;
    let mut progress = WorkflowProgress::default();
    let mut units = execution_units(workflow).into_iter().peekable();
    while let Some(unit) = units.next() {
        if shared.as_ref().is_some_and(|run| run.cancelled())
            || store::cancellation_requested(task_id).await?
        {
            if let Some(run) = &mut shared {
                run.mark_cancelled();
            }
            return stop(task_id, &progress, total, WorkflowReason::Cancelled).await;
        }
        let result = if let Some(run) = &mut shared {
            match run.transaction(&unit).await {
                Ok(result) => result,
                Err(_) => {
                    return stop(task_id, &progress, total, WorkflowReason::ExecutionFailed).await;
                }
            }
        } else {
            let connecting = manager.get_with_context(request.clone(), context.clone());
            tokio::pin!(connecting);
            let connected = loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|stop| *stop) => break None,
                    _ = state.workflow_queue().notified() => (),
                    result = &mut connecting => break Some(result),
                }
                if store::cancellation_requested(task_id).await? {
                    return stop(task_id, &progress, total, WorkflowReason::Cancelled).await;
                }
            };
            let _connection_sender = match connected {
                Some(Ok(sender)) => sender,
                Some(Err(_)) => return connection_failed(task_id, &progress, total).await,
                None => return stop(task_id, &progress, total, WorkflowReason::Interrupted).await,
            };
            if store::cancellation_requested(task_id).await? {
                return stop(task_id, &progress, total, WorkflowReason::Cancelled).await;
            }
            let execution =
                manager.execute_tx_workflow_with_context(request.clone(), unit, context.clone());
            let result = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => None,
                result = Box::pin(execution) => Some(result),
            };
            let Some(result) = result else {
                return stop(task_id, &progress, total, WorkflowReason::Interrupted).await;
            };
            let Ok(result) = result else {
                return stop(task_id, &progress, total, WorkflowReason::ExecutionFailed).await;
            };
            result
        };
        let blocks = result
            .block_results
            .iter()
            .map(|block| progress.record(block))
            .collect::<Vec<_>>();
        let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        let cancelling = store::record_blocks(&mut transaction, task_id, &blocks).await?;
        let complete = units.peek().is_none() || (fail_fast && !result.committed);
        if complete || cancelling || shared.as_ref().is_some_and(|run| run.cancelled()) {
            let reason = (!complete).then_some(WorkflowReason::Cancelled);
            let summary = progress.summary(total, reason);
            store::finish(&mut transaction, task_id, &summary, true).await?;
            transaction.commit().await?;
            if let Some(run) = &mut shared {
                if complete {
                    run.finish(summary.success);
                } else {
                    run.mark_cancelled();
                }
            }
            return Ok(());
        }
        transaction.commit().await?;
    }
    Ok(())
}

async fn connection_failed(task_id: &str, progress: &WorkflowProgress, total: u64) -> Result<()> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let reason = if store::cancellation_requested_on(&mut transaction, task_id).await? {
        WorkflowReason::Cancelled
    } else {
        WorkflowReason::ExecutionFailed
    };
    store::finish(
        &mut transaction,
        task_id,
        &progress.summary(total, Some(reason)),
        true,
    )
    .await?;
    transaction.commit().await?;
    Ok(())
}

async fn stop(
    task_id: &str,
    progress: &WorkflowProgress,
    total: u64,
    reason: WorkflowReason,
) -> Result<()> {
    let mut transaction = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let summary = progress.summary(total, Some(reason));
    store::finish(&mut transaction, task_id, &summary, true).await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn run(state: Arc<AppState>) {
    let mut shutdown = state.subscribe_shutdown();
    let mut last_warning = None;
    while !*shutdown.borrow() {
        let delay = match process_next(&state).await {
            Ok(true) => {
                last_warning = None;
                continue;
            }
            Ok(false) => Duration::from_secs(5),
            Err(error) => {
                if let Some(failure) = error.downcast_ref::<MasterKeyError>() {
                    key_retry_delay(failure, &mut last_warning)
                } else {
                    tracing::error!("workflow queue unavailable; checking unfinished tasks");
                    if recover().await.is_err() {
                        tracing::error!("workflow recovery unavailable");
                    }
                    Duration::from_secs(5)
                }
            }
        };
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => break,
            _ = state.workflow_queue().notified() => (),
            _ = tokio::time::sleep(delay) => (),
        }
    }
}

fn key_retry_delay(
    failure: &MasterKeyError,
    last_warning: &mut Option<tokio::time::Instant>,
) -> Duration {
    let slow = Duration::from_secs(60);
    if last_warning.is_none_or(|time| time.elapsed() >= slow) {
        tracing::warn!(stage = "master_key", backend = failure.backend, error_kind = %failure.issue,
            retryable = failure.retryable(), os_status = failure.os_status,
            "workflow queue waiting for master key access");
        *last_warning = Some(tokio::time::Instant::now());
    }
    if failure.retryable() {
        Duration::from_secs(5)
    } else {
        slow
    }
}

#[test]
fn key_retry_uses_longer_delay_for_denials_and_limits_warnings() {
    use db::keyring_store::KeyIssue;
    let mut failure = MasterKeyError {
        backend: "keyring",
        issue: KeyIssue::Denied,
        os_status: None,
    };
    let mut warning = None;
    assert_eq!(
        key_retry_delay(&failure, &mut warning),
        Duration::from_secs(60)
    );
    let first = warning.unwrap();
    failure.issue = KeyIssue::Unavailable;
    assert_eq!(
        key_retry_delay(&failure, &mut warning),
        Duration::from_secs(5)
    );
    assert_eq!(warning, Some(first));
    warning = Some(first - Duration::from_secs(61));
    key_retry_delay(&failure, &mut warning);
    assert!(warning.unwrap() >= first);
}
