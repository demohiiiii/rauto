use super::shared_sessions::{Binding, Selection, SharedError};
use super::{inventory_sync::SCOPE, options::ConnectionDefaults};
use crate::domain::task::workflow::{WorkflowProgress, WorkflowReason, WorkflowStatus};
use crate::domain::task::{AsyncTaskAcceptedResponse, TaskOperation, TaskStatus};
use crate::infrastructure::db::{
    self, command_blacklist,
    inventory_catalog::{self, Catalog},
    keyring_store,
    task_store::workflow_runs as store,
    workflow_catalog::read::{self, PublishedWorkflow, Target},
};
use crate::interfaces::api::models::integrations::{Cancellation, TargetResult, WorkflowTaskView};
use anyhow::{Context, ensure};
use rneter::session::TxWorkflow;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

mod worker;
#[cfg(test)]
pub(crate) use worker::process_next;
pub(crate) use worker::{recover, run};

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    #[error("Cannot acquire shared terminal")]
    Shared(SharedError),
    #[error("Invalid Idempotency-Key")]
    Key,
    #[error("Request was not found")]
    Missing,
    #[error("Workflow task was not found")]
    TaskMissing,
    #[error("Invalid event sequence")]
    InvalidSequence,
    #[error("Idempotency key already used for a different plan")]
    Conflict,
    #[error("Plan expired, consumed or changed; preview again")]
    Stale,
    #[error("Cannot access workflow queue")]
    Storage(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SnapshotSaveError {
    #[error("Cannot serialize workflow plan")]
    Serialization,
    #[error(transparent)]
    Key(keyring_store::MasterKeyError),
    #[error("Cannot encrypt workflow plan")]
    Encryption,
    #[error("Cannot save workflow plan")]
    Database(#[source] store::SnapshotWriteIssue),
}

impl From<keyring_store::EncryptError> for SnapshotSaveError {
    fn from(error: keyring_store::EncryptError) -> Self {
        match error {
            keyring_store::EncryptError::Key(error) => Self::Key(error),
            keyring_store::EncryptError::Encryption => Self::Encryption,
        }
    }
}

pub(super) fn principal(catalog: &Catalog) -> String {
    format!("{}:{SCOPE}", catalog.instance_id)
}

pub(super) fn binding(
    catalog: &Catalog,
    workflow: &PublishedWorkflow,
    source: &str,
    target: &Target,
    patterns: &[String],
    defaults: &ConnectionDefaults,
) -> anyhow::Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(&(
        &catalog.instance_id,
        &catalog.catalog_epoch,
        &workflow.workflow_id,
        workflow.revision,
        &workflow.publication,
        source,
        target,
        patterns,
        defaults.ssh_security,
        defaults.linux_shell_flavor,
    ))?)
    .into())
}

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Binding>,
    #[serde(default)]
    pub allow_live_output: bool,
    pub plan_id: String,
    pub workflow_id: String,
    pub connection_id: String,
    pub fingerprint: [u8; 32],
    pub workflow: TxWorkflow,
    pub host: String,
    pub port: u16,
}

impl Snapshot {
    pub async fn save(
        &self,
        principal: &str,
        session: &[u8],
        expires_at: i64,
    ) -> Result<(), SnapshotSaveError> {
        let encrypted = self.encrypt().await?;
        store::save_preview(&self.plan_id, principal, session, expires_at, &encrypted)
            .await
            .map_err(SnapshotSaveError::Database)
    }

    async fn encrypt(&self) -> Result<String, SnapshotSaveError> {
        let serialized =
            serde_json::to_string(self).map_err(|_| SnapshotSaveError::Serialization)?;
        keyring_store::store_secret(Some(&serialized))
            .await?
            .ok_or(SnapshotSaveError::Encryption)
    }

    async fn open(plan_id: &str, encrypted: &str) -> anyhow::Result<Self> {
        let plaintext = keyring_store::load_secret(Some(encrypted))
            .await?
            .context("empty snapshot")?;
        let snapshot: Self = serde_json::from_str(&plaintext)?;
        ensure!(snapshot.plan_id == plan_id, "mismatched workflow snapshot");
        Ok(snapshot)
    }

    async fn recheck(
        &self,
        connection: &mut SqliteConnection,
        catalog: &Catalog,
        defaults: &ConnectionDefaults,
    ) -> Result<Target, RunError> {
        let (workflow, source) = read::with_source(connection, &self.workflow_id)
            .await?
            .ok_or(RunError::Stale)?;
        let target = read::target(connection, &self.connection_id)
            .await?
            .ok_or(RunError::Stale)?;
        let patterns = command_blacklist::read_patterns(connection).await?;
        if !workflow.publication.allow_submit
            || !target.enabled
            || !target.credential_ready
            || target.host.as_ref() != Some(&self.host)
            || target.port != Some(self.port)
            || binding(catalog, &workflow, &source, &target, &patterns, defaults)?
                != self.fingerprint
            || self.workflow.validate().is_err()
            || command_blacklist::check_workflow(&self.workflow, "workflow", &patterns).is_err()
        {
            return Err(RunError::Stale);
        }
        Ok(target)
    }
}

fn validate_key(key: &str) -> Result<(), RunError> {
    if !(1..=128).contains(&key.len())
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(RunError::Key);
    }
    Ok(())
}

fn accepted(task_id: String) -> AsyncTaskAcceptedResponse {
    AsyncTaskAcceptedResponse {
        accepted: true,
        task_id,
        operation: TaskOperation::TxWorkflow,
        status: TaskStatus::Queued,
    }
}

pub(crate) async fn lookup(key: &str) -> Result<AsyncTaskAcceptedResponse, RunError> {
    validate_key(key)?;
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let (_, task_id) = store::receipt(&mut transaction, &principal(&catalog), key)
        .await?
        .ok_or(RunError::Missing)?;
    Ok(accepted(task_id))
}

pub(crate) async fn submit(
    state: &super::state::AppState,
    session: &[u8],
    key: &str,
    plan_id: &str,
    selection: Option<Selection>,
) -> Result<AsyncTaskAcceptedResponse, RunError> {
    validate_key(key)?;
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let owner = principal(&catalog);
    if let Some(receipt) = existing_receipt(&mut transaction, &owner, key, plan_id).await? {
        return Ok(receipt);
    }
    let encrypted = store::preview(&mut transaction, &owner, session, plan_id)
        .await?
        .ok_or(RunError::Stale)?;
    transaction.commit().await.map_err(anyhow::Error::from)?;
    let mut snapshot = Snapshot::open(plan_id, &encrypted).await?;
    if let Some(selection) = selection {
        let mut check = db::pool().begin().await.map_err(anyhow::Error::from)?;
        let target = snapshot
            .recheck(&mut check, &catalog, &state.defaults)
            .await?;
        check.commit().await.map_err(anyhow::Error::from)?;
        snapshot.shared = selection
            .bind(
                &state.bastion.sessions,
                &target.name,
                &snapshot.connection_id,
            )
            .await
            .map_err(RunError::Shared)?;
    }
    let sealed = if snapshot.shared.is_some() {
        Some(snapshot.encrypt().await.map_err(anyhow::Error::from)?)
    } else {
        None
    };
    let mut transaction = db::pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    if principal(&catalog) != owner {
        return Err(RunError::Stale);
    }
    if let Some(receipt) = existing_receipt(&mut transaction, &owner, key, plan_id).await? {
        return Ok(receipt);
    }
    if store::preview(&mut transaction, &owner, session, plan_id)
        .await?
        .as_deref()
        != Some(&encrypted)
    {
        return Err(RunError::Stale);
    }
    let target = snapshot
        .recheck(&mut transaction, &catalog, &state.defaults)
        .await?;
    if let Some(sealed) = sealed {
        store::bind_preview(&mut transaction, plan_id, &sealed).await?;
    }
    let task_id = format!("task_{}", crate::infrastructure::runtime::new_id());
    store::enqueue(
        &mut transaction,
        plan_id,
        key,
        &task_id,
        &target.name,
        &snapshot.connection_id,
        snapshot.workflow.blocks.len(),
    )
    .await?;
    transaction.commit().await.map_err(anyhow::Error::from)?;
    Ok(accepted(task_id))
}

async fn existing_receipt(
    connection: &mut SqliteConnection,
    owner: &str,
    key: &str,
    plan_id: &str,
) -> Result<Option<AsyncTaskAcceptedResponse>, RunError> {
    match store::receipt(connection, owner, key).await? {
        Some((original, task_id)) if original == plan_id => Ok(Some(accepted(task_id))),
        Some(_) => Err(RunError::Conflict),
        None => Ok(None),
    }
}

pub(crate) async fn task(task_id: String, after_seq: u64) -> Result<WorkflowTaskView, RunError> {
    const PAGE_SIZE: usize = 100;
    let after = i64::try_from(after_seq).map_err(|_| RunError::InvalidSequence)?;
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let task = store::task(&mut transaction, &principal(&catalog), &task_id)
        .await?
        .ok_or(RunError::TaskMissing)?;
    let mut events = store::events(&mut transaction, &task_id, after, PAGE_SIZE as i64 + 1).await?;
    let has_more = events.len() > PAGE_SIZE;
    events.truncate(PAGE_SIZE);
    Ok(WorkflowTaskView {
        task_id,
        operation: TaskOperation::TxWorkflow,
        status: task.status,
        outcome: task.outcome,
        targets: [TargetResult {
            counts: task.counts(),
            connection_id: task.connection_id,
            reason: task.reason,
        }],
        next_seq: events.last().map_or(after_seq, |event| event.seq),
        events,
        has_more,
    })
}

pub(crate) async fn cancel(task_id: String) -> Result<Cancellation, RunError> {
    let mut transaction = db::pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let task = store::task(&mut transaction, &principal(&catalog), &task_id)
        .await?
        .ok_or(RunError::TaskMissing)?;
    let status = match task.status {
        WorkflowStatus::Queued => {
            let summary =
                WorkflowProgress::default().summary(task.total, Some(WorkflowReason::Cancelled));
            store::finish(&mut transaction, &task_id, &summary, false).await?;
            WorkflowStatus::Cancelled
        }
        WorkflowStatus::Running => {
            store::request_cancel(&mut transaction, &task_id).await?;
            WorkflowStatus::Cancelling
        }
        status => status,
    };
    transaction.commit().await.map_err(anyhow::Error::from)?;
    Ok(Cancellation { task_id, status })
}
