use super::bastion::Mode;
use super::state::ResolvedConnection;
use crate::application::error::ApiError;
use crate::domain::connection::SshSecurityProfile;
use crate::domain::device::{DeviceEncoding, LinuxShellFlavor};
use crate::domain::template::redaction::Redactor;
use crate::infrastructure::{db::inventory_catalog::BastionTarget, runtime::new_id};
use crate::interfaces::api::models::{PreExecPolicy, SharedExecutionOptions, SharedSessionPolicy};
use rneter::session::live::{AutomationLease, LiveError, LiveSharedSession, Registration};
use rneter::session::{
    AuthenticationRedactor, CommandFlow, CommandFlowOutput, TxWorkflow, TxWorkflowResult,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, broadcast};
use tokio::time::Instant;

#[derive(Default)]
pub(crate) struct SharedSessionRegistry {
    entries: Mutex<HashMap<String, Arc<SharedSession>>>,
    reserved: Mutex<HashSet<([u8; 32], String)>>,
}

pub(crate) struct Reservation {
    registry: Arc<SharedSessionRegistry>,
    key: ([u8; 32], String),
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.registry
            .reserved
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.key);
    }
}

pub(crate) struct SharedSession {
    pub id: String,
    pub target: BastionTarget,
    pub profile: TerminalProfile,
    pub live: Registration,
    owner: [u8; 32],
    activity: Mutex<Activity>,
    changed: Notify,
    cancel_requested: Notify,
    pub traffic: Notify,
    events: broadcast::Sender<ControlChange>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct TerminalProfile {
    pub name: String,
    security: SshSecurityProfile,
    shell: Option<LinuxShellFlavor>,
    encoding: DeviceEncoding,
}

impl TerminalProfile {
    pub fn resolve(target: &BastionTarget, conn: &ResolvedConnection) -> Result<Self, SharedError> {
        if target.host != conn.host
            || target.port != conn.port
            || target.output_encoding != conn.output_encoding
            || target
                .device_profile
                .as_ref()
                .is_some_and(|profile| profile != &conn.device_profile)
            || target
                .linux_shell_flavor
                .is_some_and(|shell| Some(shell) != conn.linux_shell_flavor)
            || target
                .security
                .is_some_and(|security| security != conn.ssh_security)
            || conn.connection_name.as_deref() != Some(&target.name)
            || target.login.as_ref().is_none_or(|login| {
                Some(&login.id) != conn.credential_id.as_ref() || login.username != conn.username
            })
        {
            return Err(SharedError::Unavailable);
        }
        Ok(Self {
            name: conn.device_profile.clone(),
            security: conn.ssh_security,
            shell: conn.linux_shell_flavor,
            encoding: conn.output_encoding,
        })
    }
}

struct Activity {
    detached: Option<Instant>,
    running: Option<ControlChange>,
    cancelled: bool,
    closed: Option<&'static str>,
}

#[derive(Clone)]
pub(crate) struct ControlChange {
    pub position: u64,
    pub run_id: String,
    pub operation: &'static str,
    pub mode: String,
    pub status: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharedError {
    Forbidden,
    Unavailable,
    Dirty,
    Busy,
    Prompt,
}

impl From<SharedError> for ApiError {
    fn from(error: SharedError) -> Self {
        Self {
            kind: super::error::ErrorKind::Shared(error),
            message: "Cannot acquire shared terminal".into(),
        }
    }
}

pub(crate) struct Selection {
    owner: [u8; 32],
    id: Option<String>,
    clear: bool,
}

impl Selection {
    pub fn new(
        owner: Option<[u8; 32]>,
        options: SharedExecutionOptions,
    ) -> Result<Option<Self>, SharedError> {
        let id = options.shared_session_id;
        let clear = matches!(options.pre_exec_policy, Some(PreExecPolicy::ClearLine));
        if clear && id.is_none() {
            return Err(SharedError::Unavailable);
        }
        match options.shared_session_policy {
            Some(SharedSessionPolicy::Isolated) => return Ok(None),
            None if id.is_none() => return Ok(None),
            Some(SharedSessionPolicy::RequireShared) if id.is_none() => {
                return Err(SharedError::Unavailable);
            }
            _ => (),
        }
        Ok(Some(Self {
            clear,
            owner: owner.ok_or(SharedError::Forbidden)?,
            id,
        }))
    }

    pub async fn acquire(
        &self,
        registry: &SharedSessionRegistry,
        names: &[String],
        operation: &'static str,
    ) -> Result<SharedBatch, SharedError> {
        if self.id.is_some() && names.len() != 1 {
            return Err(SharedError::Unavailable);
        }
        let mut batch = SharedBatch::new();
        for name in names {
            if let Some(session) = registry.lookup(&self.owner, self.id.as_deref(), name)? {
                if !session.is_current().await {
                    return Err(SharedError::Unavailable);
                }
                batch.insert(name.clone(), session.acquire(operation, self.clear).await?);
            }
        }
        Ok(batch)
    }

    pub async fn bind(
        &self,
        registry: &SharedSessionRegistry,
        name: &str,
        connection_id: &str,
    ) -> Result<Option<Binding>, SharedError> {
        let Some(session) = registry.lookup(&self.owner, self.id.as_deref(), name)? else {
            return Ok(None);
        };
        if session.target.id != connection_id || !session.is_current().await {
            return Err(SharedError::Unavailable);
        }
        session.ensure_attached()?;
        if session.live.has_dirty_input() {
            if !self.clear {
                return Err(SharedError::Dirty);
            }
            let mut run = session.acquire("clear_line", true).await?;
            run.finish(true);
        }
        Ok(Some(Binding {
            owner: self.owner,
            id: session.id.clone(),
        }))
    }

    pub async fn acquire_transaction(
        &self,
        registry: &SharedSessionRegistry,
        conn: &ResolvedConnection,
    ) -> Result<Option<SharedRun>, SharedError> {
        let name = conn
            .connection_name
            .as_deref()
            .ok_or(SharedError::Unavailable)?;
        let Some(session) = registry.lookup(&self.owner, self.id.as_deref(), name)? else {
            return Ok(None);
        };
        session.validate(conn).await?;
        session.acquire("tx_workflow", self.clear).await.map(Some)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Binding {
    owner: [u8; 32],
    id: String,
}

impl Binding {
    pub async fn acquire(
        &self,
        registry: &SharedSessionRegistry,
        connection_id: &str,
    ) -> Result<SharedRun, SharedError> {
        let session = registry
            .entries()
            .get(&self.id)
            .cloned()
            .ok_or(SharedError::Unavailable)?;
        if session.owner != self.owner
            || session.target.id != connection_id
            || !session.is_current().await
        {
            return Err(SharedError::Unavailable);
        }
        session.acquire("workflow", false).await
    }
}

impl SharedError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::Unavailable => "shared_session_unavailable",
            Self::Dirty => "terminal_input_dirty",
            Self::Busy => "automated_running",
            Self::Prompt => "terminal_prompt_unavailable",
        }
    }
}

impl SharedSessionRegistry {
    pub fn reserve(self: &Arc<Self>, owner: [u8; 32], id: &str) -> Option<Reservation> {
        let key = (owner, id.to_owned());
        self.reserved
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key.clone())
            .then(|| Reservation {
                registry: self.clone(),
                key,
            })
    }
    fn entries(&self) -> MutexGuard<'_, HashMap<String, Arc<SharedSession>>> {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn register(
        &self,
        engine: &crate::Engine,
        reservation: &Reservation,
        target: BastionTarget,
        profile: TerminalProfile,
        live: LiveSharedSession,
        output: broadcast::Receiver<bytes::Bytes>,
    ) -> Result<Attachment, SharedError> {
        let id = format!("shs_{}", new_id());
        let live = engine
            .manager
            .attach_live_session(&id, live)
            .map_err(|_| SharedError::Unavailable)?;
        let mut entries = self.entries();
        let session = Arc::new(SharedSession {
            id,
            owner: reservation.key.0,
            target,
            profile,
            live,
            activity: Mutex::new(Activity {
                detached: None,
                running: None,
                cancelled: false,
                closed: None,
            }),
            changed: Notify::new(),
            cancel_requested: Notify::new(),
            traffic: Notify::new(),
            events: broadcast::channel(16).0,
        });
        let stream = TerminalStream {
            running: None,
            changes: session.events.subscribe(),
            position: 0,
            output,
        };
        entries.insert(session.id.clone(), session.clone());
        Ok(Attachment { session, stream })
    }

    pub fn remove(&self, id: &str, reason: &'static str) {
        if let Some(session) = self.entries().remove(id) {
            session.activity().closed = Some(reason);
            session.cancel_requested.notify_waiters();
        }
    }

    pub fn lookup(
        &self,
        owner: &[u8; 32],
        id: Option<&str>,
        name: &str,
    ) -> Result<Option<Arc<SharedSession>>, SharedError> {
        let entries = self.entries();
        let Some(id) = id else {
            return Ok(entries
                .values()
                .find(|entry| &entry.owner == owner && entry.target.name == name)
                .cloned());
        };
        let entry = entries.get(id).ok_or(SharedError::Unavailable)?;
        if &entry.owner != owner {
            return Err(SharedError::Forbidden);
        }
        if entry.target.name != name {
            return Err(SharedError::Unavailable);
        }
        Ok(Some(entry.clone()))
    }

    pub fn resume(
        &self,
        owner: &[u8; 32],
        id: &str,
        target: &BastionTarget,
        grace: Duration,
    ) -> Result<Attachment, SharedError> {
        let session = self
            .lookup(owner, Some(id), &target.name)?
            .ok_or(SharedError::Unavailable)?;
        let stream = {
            let mut activity = session.activity();
            if activity.closed.is_some()
                || session.target != *target
                || activity
                    .detached
                    .is_none_or(|since| since.elapsed() >= grace)
            {
                return Err(SharedError::Unavailable);
            }
            let (position, output) = session
                .live
                .subscribe_at_tail()
                .map_err(|_| SharedError::Unavailable)?;
            activity.detached = None;
            TerminalStream {
                running: activity.running.clone(),
                changes: session.events.subscribe(),
                position,
                output,
            }
        };
        session.changed.notify_one();
        Ok(Attachment { session, stream })
    }
}

pub(crate) struct Attachment {
    pub session: Arc<SharedSession>,
    pub stream: TerminalStream,
}

pub(crate) struct TerminalStream {
    pub running: Option<ControlChange>,
    pub changes: broadcast::Receiver<ControlChange>,
    pub position: u64,
    pub output: broadcast::Receiver<bytes::Bytes>,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.session.activity().detached = Some(Instant::now());
        self.session.changed.notify_one();
    }
}

impl SharedSession {
    async fn validate(&self, conn: &ResolvedConnection) -> Result<(), SharedError> {
        if self.profile != TerminalProfile::resolve(&self.target, conn)? || !self.is_current().await
        {
            return Err(SharedError::Unavailable);
        }
        Ok(())
    }

    fn ensure_attached(&self) -> Result<(), SharedError> {
        let activity = self.activity();
        if activity.detached.is_some() || activity.closed.is_some() {
            return Err(SharedError::Unavailable);
        }
        if activity.running.is_some() {
            return Err(SharedError::Busy);
        }
        Ok(())
    }

    async fn is_current(&self) -> bool {
        Mode::terminal_target(&self.target.id)
            .await
            .ok()
            .flatten()
            .as_ref()
            == Some(&self.target)
    }
    fn activity(&self) -> MutexGuard<'_, Activity> {
        self.activity
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn close_reason(&self) -> &'static str {
        self.activity().closed.unwrap_or("eof")
    }

    pub fn current(&self) -> Option<ControlChange> {
        self.activity().running.clone()
    }

    pub fn cancel(&self, id: &str) -> bool {
        let mut activity = self.activity();
        if activity
            .running
            .as_ref()
            .is_some_and(|run| run.run_id == id)
        {
            activity.cancelled = true;
            self.cancel_requested.notify_waiters();
            return true;
        }
        false
    }

    pub async fn wait_detached(&self, grace: Duration) {
        loop {
            let deadline = {
                let mut activity = self.activity();
                let deadline = activity
                    .detached
                    .filter(|_| activity.running.is_none())
                    .map(|since| since + grace);
                if deadline.is_some_and(|deadline| deadline <= Instant::now()) {
                    activity.closed = Some("detach_timeout");
                    return;
                }
                deadline
            };
            if let Some(deadline) = deadline {
                let _ = tokio::time::timeout_at(deadline, self.changed.notified()).await;
            } else {
                self.changed.notified().await;
            }
        }
    }

    pub async fn acquire(
        self: &Arc<Self>,
        operation: &'static str,
        clear: bool,
    ) -> Result<SharedRun, SharedError> {
        self.ensure_attached()?;
        let lease = if clear {
            self.live.acquire_after_clear_line().await
        } else {
            self.live.acquire_automation_lease().await
        }
        .map_err(|error| match error {
            LiveError::DirtyInput => SharedError::Dirty,
            LiveError::AutomatedRunning => SharedError::Busy,
            LiveError::PromptUnavailable => SharedError::Prompt,
            LiveError::AlreadyAttached | LiveError::Closed => SharedError::Unavailable,
        })?;
        let trace_id = format!("trace_{}", new_id());
        let run = ControlChange {
            position: self.live.output_position(),
            run_id: format!("run_{}", new_id()),
            operation,
            mode: lease.device_mode().to_owned(),
            status: None,
        };
        let mut activity = self.activity();
        if activity.closed.is_some() || activity.detached.is_some() || activity.running.is_some() {
            return Err(SharedError::Unavailable);
        }
        activity.running = Some(run.clone());
        activity.cancelled = false;
        let _ = self.events.send(run.clone());
        self.traffic.notify_one();
        tracing::info!(%trace_id, shared_session_id=%self.id, connection_id=%self.target.id, run_id=%run.run_id, operation, owner="automated", "shared terminal control");
        Ok(SharedRun {
            session: self.clone(),
            lease: Some(lease),
            status: "failed",
            trace_id,
        })
    }
}

pub(crate) type SharedBatch = HashMap<String, SharedRun>;

pub(crate) fn needs_private_output(
    operation: &impl serde::Serialize,
    redactor: &Redactor,
    auth: &rneter::session::SshAuthMethod,
    enable_password: Option<&str>,
) -> bool {
    let Ok(raw) = serde_json::to_value(operation) else {
        return true;
    };
    let mut masked = raw.clone();
    redactor.redact_data(&mut masked);
    crate::config::session_recording::redact_authentication_json(
        &mut masked,
        auth,
        enable_password,
    );
    raw != masked
}

pub(crate) struct SharedRun {
    session: Arc<SharedSession>,
    lease: Option<AutomationLease>,
    status: &'static str,
    trace_id: String,
}

impl SharedRun {
    pub fn record_with(&mut self, recorder: rneter::session::SessionRecorder) {
        let recorder = recorder.with_source(
            rneter::session::SessionSource::Automated,
            self.session.current().map(|run| run.run_id),
        );
        self.lease
            .as_mut()
            .expect("active lease")
            .record_with(recorder);
    }

    pub fn mark_cancelled(&mut self) {
        self.status = "cancelled";
    }

    pub fn cancelled(&self) -> bool {
        let activity = self.session.activity();
        activity.cancelled || activity.closed.is_some()
    }

    pub async fn acquire_device(
        &mut self,
        conn: &ResolvedConnection,
    ) -> Result<crate::ExecutionLease, ApiError> {
        let cancelled = self.session.cancel_requested.notified();
        if !self.cancelled() {
            tokio::select! {
                biased;
                _ = cancelled => (),
                permit = conn.engine.acquire(&conn.host, conn.port) => return Ok(permit),
            }
        }
        self.status = "cancelled";
        Err(ApiError::conflict("Shared execution cancelled"))
    }

    pub fn finish(&mut self, success: bool) {
        self.status = if success {
            "success"
        } else if self.cancelled() {
            "cancelled"
        } else {
            "failed"
        };
    }

    pub async fn validate(&self, conn: &ResolvedConnection) -> Result<(), SharedError> {
        self.session.validate(conn).await
    }

    pub fn suppress_output(&mut self) {
        self.lease.as_mut().expect("active lease").suppress_output();
    }

    pub async fn transaction(
        &mut self,
        workflow: &TxWorkflow,
    ) -> Result<TxWorkflowResult, ApiError> {
        self.lease
            .as_mut()
            .expect("active lease")
            .execute_tx_workflow(workflow)
            .await
            .map_err(|_| ApiError::internal("Shared workflow failed"))
    }

    pub async fn execute_transaction(
        &mut self,
        conn: &ResolvedConnection,
        workflow: &TxWorkflow,
        redactor: &Redactor,
        compensation: bool,
    ) -> Result<TxWorkflowResult, ApiError> {
        self.validate(conn).await?;
        if self.cancelled() && !compensation {
            self.mark_cancelled();
            return Err(ApiError::conflict("Shared execution cancelled"));
        }
        let sensitive = needs_private_output(
            workflow,
            redactor,
            &conn.auth,
            conn.enable_password.as_deref(),
        );
        if sensitive {
            self.suppress_output();
        }
        let result = self.transaction(workflow).await?;
        self.finish(result.committed && !compensation);
        Ok(result)
    }

    pub async fn execute(
        mut self,
        conn: &ResolvedConnection,
        flow: CommandFlow,
        sensitive: bool,
    ) -> Result<CommandFlowOutput, ApiError> {
        let _permit = self.acquire_device(conn).await?;
        self.validate(conn).await?;
        let authentication =
            AuthenticationRedactor::new(&conn.auth, conn.enable_password.as_deref());
        let lease = self.lease.as_mut().expect("active lease");
        if sensitive {
            lease.suppress_output();
        }
        let mut output = CommandFlowOutput {
            success: true,
            outputs: vec![],
        };
        if flow.max_steps.is_some_and(|limit| flow.steps.len() > limit) {
            return Err(ApiError::bad_request("Too many command steps"));
        }
        for step in flow.steps {
            {
                let activity = self.session.activity();
                if activity.cancelled || activity.closed.is_some() {
                    self.status = "cancelled";
                    return Err(ApiError::conflict("Shared execution cancelled"));
                }
            }
            let mut result = lease
                .execute_command(step)
                .await
                .map_err(|_| ApiError::internal("Shared command failed"))?;
            authentication.redact(&mut result.all);
            authentication.redact(&mut result.content);
            output.success &= result.success;
            output.outputs.push(result);
            if !output.success && flow.stop_on_error {
                break;
            }
        }
        if output.success {
            self.status = "success";
        }
        Ok(output)
    }
}

impl Drop for SharedRun {
    fn drop(&mut self) {
        let mut activity = self.session.activity();
        let Some(mut run) = activity.running.take() else {
            return;
        };
        if let Some(mut lease) = self.lease.take() {
            run.mode = lease.refresh_device_mode().unwrap_or("unknown").to_owned();
            run.position = self.session.live.output_position();
            drop(lease);
        }
        run.status = Some(self.status);
        tracing::info!(trace_id=%self.trace_id, shared_session_id=%self.session.id, connection_id=%self.session.target.id, run_id=%run.run_id, status=self.status, owner="interactive", "shared terminal control");
        let _ = self.session.events.send(run);
        self.session.traffic.notify_one();
        self.session.changed.notify_one();
    }
}
