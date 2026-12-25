#[cfg(feature = "agent")]
use crate::agent::registration::AgentRegistrar;
pub use crate::application::connection::EffectiveConnection as ResolvedConnection;
use crate::application::error::ApiError;
use crate::application::options::ConnectionDefaults;
#[cfg(feature = "agent")]
use crate::application::{async_tasks::AgentTasks, task_events::TaskReportContext};
use crate::config::connection_store;
use crate::config::template_loader::DEFAULT_DEVICE_PROFILE;
use crate::interfaces::api::models::{ConnectionRequest, SessionRetryOptions};
use std::collections::HashMap;
use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(feature = "agent")]
use std::time::Instant;
#[cfg(feature = "server")]
use tokio::sync::Notify;
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct AppState {
    pub defaults: ConnectionDefaults,
    #[cfg(feature = "server")]
    pub(crate) bastion: super::bastion::Bastion,
    #[cfg(feature = "server")]
    pub(crate) credential_exports: Option<Arc<tokio::sync::Semaphore>>,
    pub(crate) connection_overrides: Option<ConnectionRequest>,
    #[cfg(feature = "agent")]
    pub api_token: Option<String>,
    #[cfg(feature = "agent")]
    registrar: Option<Arc<AgentRegistrar>>,
    #[cfg(feature = "agent")]
    pub(crate) accepted_task: Option<TaskReportContext>,
    runtime: Arc<RuntimeState>,
}

struct DiscoveryTask {
    cancel: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

struct RuntimeState {
    #[cfg(feature = "agent")]
    probes: tokio::sync::Semaphore,
    #[cfg(feature = "agent")]
    agent_tasks: AgentTasks,
    #[cfg(feature = "agent")]
    started_at: Instant,
    netfact: OnceLock<Option<crate::domain::netfact::Sink>>,
    running_tasks: AtomicU32,
    discovery_tasks: Mutex<HashMap<String, DiscoveryTask>>,
    #[cfg(feature = "server")]
    schedule_changed: Notify,
    #[cfg(feature = "server")]
    workflow_queue: Notify,
    shutdown_tx: watch::Sender<bool>,
}

pub fn default_agent_name() -> String {
    hostname::get()
        .ok()
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "rauto-agent".to_string())
}

pub fn current_agent_name(state: &AppState) -> String {
    state.agent_name().unwrap_or_else(default_agent_name)
}

impl AppState {
    #[allow(dead_code)]
    pub fn new(defaults: ConnectionDefaults) -> Arc<Self> {
        Arc::new(Self::local(defaults))
    }

    #[cfg(feature = "server")]
    pub(crate) fn for_web(
        defaults: ConnectionDefaults,
        bastion: crate::BastionOptions,
        allow_credential_secret_export: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            bastion: super::bastion::Bastion::new(bastion),
            credential_exports: allow_credential_secret_export.then(|| {
                Arc::new(tokio::sync::Semaphore::new(
                    super::inventory_sync::export::MAX_CONCURRENT_EXPORTS,
                ))
            }),
            ..Self::local(defaults)
        })
    }

    #[cfg(feature = "agent")]
    pub fn managed(
        defaults: ConnectionDefaults,
        registrar: Arc<AgentRegistrar>,
        api_token: Option<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            registrar: Some(registrar),
            api_token,
            ..Self::local(defaults)
        })
    }

    fn local(defaults: ConnectionDefaults) -> Self {
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            defaults,
            #[cfg(feature = "server")]
            bastion: super::bastion::Bastion::new(Default::default()),
            #[cfg(feature = "server")]
            credential_exports: None,
            connection_overrides: None,
            #[cfg(feature = "agent")]
            registrar: None,
            #[cfg(feature = "agent")]
            accepted_task: None,
            #[cfg(feature = "agent")]
            api_token: None,
            runtime: Arc::new(RuntimeState {
                #[cfg(feature = "agent")]
                probes: tokio::sync::Semaphore::new(super::device_probe::MAX_MANUAL_PROBES),
                #[cfg(feature = "agent")]
                agent_tasks: AgentTasks::default(),
                #[cfg(feature = "agent")]
                started_at: Instant::now(),
                netfact: OnceLock::new(),
                running_tasks: AtomicU32::new(0),
                discovery_tasks: Mutex::new(HashMap::new()),
                #[cfg(feature = "server")]
                schedule_changed: Notify::new(),
                #[cfg(feature = "server")]
                workflow_queue: Notify::new(),
                shutdown_tx,
            }),
        }
    }

    pub(crate) fn bind_netfact(
        &self,
        sink: Option<crate::domain::netfact::Sink>,
    ) -> anyhow::Result<()> {
        self.runtime
            .netfact
            .set(sink)
            .map_err(|_| anyhow::anyhow!("netfact is already bound for this runtime"))
    }

    pub fn netfact_is_bound(&self) -> bool {
        self.netfact_sink().is_some()
    }

    pub fn netfact_sink(&self) -> Option<&crate::domain::netfact::Sink> {
        self.runtime.netfact.get().and_then(Option::as_ref)
    }

    pub fn agent_name(&self) -> Option<String> {
        #[cfg(not(feature = "agent"))]
        {
            None
        }
        #[cfg(feature = "agent")]
        {
            self.registrar
                .as_ref()
                .map(|registrar| registrar.agent_name().to_owned())
        }
    }

    #[cfg(feature = "agent")]
    pub fn uptime_seconds(&self) -> u64 {
        self.runtime.started_at.elapsed().as_secs()
    }

    #[cfg(feature = "agent")]
    pub fn running_task_count(&self) -> u32 {
        self.runtime.running_tasks.load(Ordering::Relaxed)
    }

    pub fn inc_running_tasks(&self) {
        self.runtime.running_tasks.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_running_tasks(&self) {
        self.runtime.running_tasks.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn inventory_changed(&self) {
        #[cfg(feature = "agent")]
        if let Some(registrar) = &self.registrar {
            registrar.inventory_changed();
        }
    }

    pub fn is_managed(&self) -> bool {
        #[cfg(feature = "agent")]
        {
            self.registrar.is_some()
        }
        #[cfg(not(feature = "agent"))]
        {
            false
        }
    }

    #[cfg(any(test, feature = "server"))]
    pub fn begin_shutdown(&self) {
        self.runtime.shutdown_tx.send_replace(true);
        for task in self.discovery_tasks().values() {
            task.cancel.send_replace(true);
        }
    }

    #[cfg(feature = "server")]
    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.runtime.shutdown_tx.subscribe()
    }

    pub async fn resolve_connection(
        &self,
        incoming: Option<ConnectionRequest>,
    ) -> Result<ResolvedConnection, ApiError> {
        let mut incoming = incoming.unwrap_or_default();
        // Explicit CLI overrides outrank saved-device fields. Web requests keep
        // their existing precedence over service defaults.
        if let Some(overrides) = &self.connection_overrides {
            incoming.connection_name = incoming
                .connection_name
                .or_else(|| overrides.connection_name.clone());
            incoming.host = overrides.host.clone().or(incoming.host);
            incoming.credential_id = overrides.credential_id.clone().or(incoming.credential_id);
            incoming.port = overrides.port.or(incoming.port);
            incoming.connect_timeout_secs = overrides
                .connect_timeout_secs
                .or(incoming.connect_timeout_secs);
            incoming.ssh_security = overrides.ssh_security.or(incoming.ssh_security);
            incoming.linux_shell_flavor =
                overrides.linux_shell_flavor.or(incoming.linux_shell_flavor);
            incoming.output_encoding = overrides.output_encoding.or(incoming.output_encoding);
            incoming.device_profile = overrides.device_profile.clone().or(incoming.device_profile);
            incoming.keep_alive = overrides.keep_alive.or(incoming.keep_alive);
            if has_non_empty_json_object(&overrides.vars) {
                incoming.vars = overrides.vars.clone();
            }
        }
        merge_connection_options(&self.defaults, Some(incoming)).await
    }

    #[cfg(feature = "server")]
    pub fn notify_schedule_changed(&self) {
        self.runtime.schedule_changed.notify_one();
    }

    #[cfg(feature = "server")]
    pub(crate) fn workflow_queue(&self) -> &Notify {
        &self.runtime.workflow_queue
    }

    #[cfg(feature = "server")]
    pub async fn wait_for_schedule_change(&self) {
        self.runtime.schedule_changed.notified().await;
    }

    pub fn run_until_shutdown<T, F>(&self, future: F) -> impl Future<Output = Result<T, ApiError>>
    where
        F: Future<Output = Result<T, ApiError>>,
    {
        let mut shutdown_rx = self.runtime.shutdown_tx.subscribe();
        let future = Box::pin(future);
        async move {
            tokio::select! {
                biased;
                _ = shutdown_rx.wait_for(|shutdown| *shutdown) => Err(ApiError::service_unavailable(
                    "server is shutting down; cancelled in-flight request",
                )),
                result = future => result,
            }
        }
    }

    #[cfg(feature = "agent")]
    pub fn registrar(&self) -> Option<Arc<AgentRegistrar>> {
        self.registrar.clone()
    }

    #[cfg(feature = "agent")]
    pub(super) fn probe_slots(&self) -> &tokio::sync::Semaphore {
        &self.runtime.probes
    }

    #[cfg(feature = "agent")]
    pub(crate) fn agent_tasks(&self) -> &AgentTasks {
        &self.runtime.agent_tasks
    }

    pub fn acquire_task_guard(self: &Arc<Self>, enabled: bool) -> Option<RunningTaskGuard> {
        if !enabled {
            return None;
        }
        self.inc_running_tasks();
        Some(RunningTaskGuard {
            state: self.clone(),
            #[cfg(feature = "agent")]
            interrupted: None,
        })
    }

    fn discovery_tasks(&self) -> std::sync::MutexGuard<'_, HashMap<String, DiscoveryTask>> {
        self.runtime
            .discovery_tasks
            .lock()
            .expect("discovery task registry poisoned")
    }

    pub(crate) fn spawn_discovery_run<Task>(
        &self,
        run_id: String,
        start: impl FnOnce(watch::Receiver<bool>) -> Task,
    ) where
        Task: Future<Output = ()> + Send + 'static,
    {
        let (cancel, receiver) = watch::channel(false);
        let future = start(receiver);
        let mut tasks = self.discovery_tasks();
        tasks.retain(|_, task| !task.handle.is_finished());
        if *self.runtime.shutdown_tx.borrow() {
            cancel.send_replace(true);
        }
        let handle = tokio::spawn(future);
        tasks.insert(run_id, DiscoveryTask { cancel, handle });
    }

    pub fn cancel_discovery_run(&self, run_id: &str) -> bool {
        self.discovery_tasks()
            .get(run_id)
            .is_some_and(|task| task.cancel.send(true).is_ok())
    }

    #[cfg(feature = "server")]
    pub(crate) async fn finish_discovery_runs(&self) {
        let tasks = std::mem::take(&mut *self.discovery_tasks());
        for (_, task) in tasks {
            if let Err(error) = task.handle.await {
                tracing::warn!("discovery task failed to join: {error}");
            }
        }
    }
}

pub struct RunningTaskGuard {
    state: Arc<AppState>,
    #[cfg(feature = "agent")]
    pub(crate) interrupted: Option<TaskReportContext>,
}

impl Drop for RunningTaskGuard {
    fn drop(&mut self) {
        self.state.dec_running_tasks();
        #[cfg(feature = "agent")]
        if let Some(context) = self.interrupted.take()
            && !context.is_finished()
        {
            self.state
                .agent_tasks()
                .interrupt(self.state.clone(), context);
        }
    }
}

const MAX_SESSION_RETRIES: usize = 20;
const MAX_SESSION_RETRY_BACKOFF_MS: u64 = 300_000;

pub fn apply_session_retry_options(
    mut conn: ResolvedConnection,
    options: Option<&SessionRetryOptions>,
) -> Result<ResolvedConnection, ApiError> {
    conn.retry_policy = resolve_session_retry_policy(conn.retry_policy, options)?;
    Ok(conn)
}

fn resolve_session_retry_policy(
    current: rneter::session::RetryPolicy,
    options: Option<&SessionRetryOptions>,
) -> Result<rneter::session::RetryPolicy, ApiError> {
    let Some(options) = options else {
        return Ok(current);
    };

    if options
        .max_retries
        .is_some_and(|value| value > MAX_SESSION_RETRIES)
    {
        return Err(ApiError::bad_request(format!(
            "retry.max_retries must not exceed {MAX_SESSION_RETRIES}"
        )));
    }
    if options
        .initial_backoff_ms
        .is_some_and(|value| value > MAX_SESSION_RETRY_BACKOFF_MS)
    {
        return Err(ApiError::bad_request(format!(
            "retry.initial_backoff_ms must not exceed {MAX_SESSION_RETRY_BACKOFF_MS}"
        )));
    }
    if options
        .max_backoff_ms
        .is_some_and(|value| value > MAX_SESSION_RETRY_BACKOFF_MS)
    {
        return Err(ApiError::bad_request(format!(
            "retry.max_backoff_ms must not exceed {MAX_SESSION_RETRY_BACKOFF_MS}"
        )));
    }

    let max_retries = options.max_retries.unwrap_or(current.max_retries);
    let initial_backoff = options
        .initial_backoff_ms
        .map(Duration::from_millis)
        .unwrap_or(current.initial_backoff);
    let max_backoff = options
        .max_backoff_ms
        .map(Duration::from_millis)
        .unwrap_or(current.max_backoff);
    let policy = rneter::session::RetryPolicy::new(max_retries)
        .with_backoff(initial_backoff, max_backoff)
        .with_authentication_retries(
            options
                .retry_authentication_errors
                .unwrap_or(current.retry_authentication_errors),
        );
    policy.validate().map_err(|_| ApiError::bad_request(
        "retry.initial_backoff_ms must not exceed retry.max_backoff_ms when retries are enabled",
    ))?;
    Ok(policy)
}

pub async fn merge_connection_options(
    defaults: &ConnectionDefaults,
    incoming: Option<ConnectionRequest>,
) -> Result<ResolvedConnection, ApiError> {
    let incoming = incoming.unwrap_or(ConnectionRequest {
        keep_alive: None,
        connection_name: None,
        host: None,
        credential_id: None,
        port: None,
        connect_timeout_secs: None,
        device_model: None,
        software_version: None,
        ssh_security: None,
        linux_shell_flavor: None,
        output_encoding: None,
        device_profile: None,
        enabled: true,
        labels: vec![],
        groups: vec![],
        vars: serde_json::json!({}),
    });
    let connection_name = incoming
        .connection_name
        .clone()
        .or_else(|| defaults.connection.clone());
    let saved = if let Some(name) = connection_name.as_ref() {
        connection_store::safe_connection_name(name)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        Some(
            connection_store::find_connection_raw(name)
                .await
                .map_err(|_| ApiError::internal("Unable to load saved connection"))?
                .ok_or_else(|| {
                    ApiError::bad_request(format!("saved connection '{name}' not found"))
                })?,
        )
    } else {
        None
    };

    merge_connection_sources(defaults, incoming, saved, connection_name).await
}

pub async fn resolve_autodetect_connection(
    conn: ResolvedConnection,
) -> Result<ResolvedConnection, ApiError> {
    resolve_autodetect_connection_with_mode(conn, rneter::session::ConnectionMode::Pooled).await
}

pub async fn resolve_autodetect_connection_with_mode(
    mut conn: ResolvedConnection,
    connection_mode: rneter::session::ConnectionMode,
) -> Result<ResolvedConnection, ApiError> {
    let context = conn
        .execution_context()
        .with_connection_mode(connection_mode);
    conn.autodetect(context).await?;
    Ok(conn)
}

async fn merge_connection_sources(
    defaults: &ConnectionDefaults,
    incoming: ConnectionRequest,
    snapshot: Option<connection_store::SavedConnection>,
    connection_name: Option<String>,
) -> Result<ResolvedConnection, ApiError> {
    if incoming.connect_timeout_secs == Some(0) {
        return Err(ApiError::bad_request(
            "connect_timeout_secs must be a positive integer",
        ));
    }
    if let Some(options) = incoming.keep_alive {
        options.validate().map_err(ApiError::bad_request)?;
    }
    let saved = snapshot.as_ref();
    let incoming_vars = incoming.vars;
    let credential = crate::config::connection_resolver::resolve_authentication(
        incoming.credential_id.as_deref(),
        defaults.credential.as_deref(),
        saved,
    )
    .await
    .map_err(ApiError::credential)?;

    let host = incoming
        .host
        .or_else(|| saved.and_then(|s| s.host.clone()))
        .or_else(|| defaults.host.clone())
        .ok_or_else(|| ApiError::bad_request("host is required"))?;

    let port = incoming
        .port
        .or_else(|| saved.and_then(|s| s.port))
        .or(defaults.port)
        .unwrap_or(22);
    let connect_timeout_secs = incoming
        .connect_timeout_secs
        .or_else(|| saved.and_then(|s| s.connect_timeout_secs));
    let vars = if has_non_empty_json_object(&incoming_vars) {
        incoming_vars
    } else {
        saved
            .map(|s| s.vars.clone())
            .filter(has_non_empty_json_object)
            .unwrap_or_else(|| serde_json::json!({}))
    };
    let enable_password = credential.runtime_enable_password();
    let ssh_security = incoming
        .ssh_security
        .or_else(|| saved.and_then(|s| s.ssh_security))
        .or(defaults.ssh_security)
        .unwrap_or_default();
    let linux_shell_flavor = incoming
        .linux_shell_flavor
        .or_else(|| saved.and_then(|s| s.linux_shell_flavor))
        .or(defaults.linux_shell_flavor);
    let output_encoding = incoming
        .output_encoding
        .or_else(|| saved.map(|connection| connection.output_encoding))
        .unwrap_or_default();
    let device_profile = incoming
        .device_profile
        .or_else(|| saved.and_then(|s| s.device_profile.clone()))
        .or_else(|| defaults.device_profile.clone())
        .unwrap_or_else(|| DEFAULT_DEVICE_PROFILE.to_string());
    Ok(ResolvedConnection {
        engine: defaults.engine.clone(),
        saved: snapshot.map(Box::new),
        credential_id: Some(credential.id),
        keep_alive: incoming.keep_alive,
        connection_name,
        host,
        username: credential.username,
        auth: credential.auth,
        password: credential.password,
        port,
        connect_timeout_secs,
        enable_password,
        ssh_security,
        linux_shell_flavor,
        output_encoding,
        device_profile,
        vars,
        force_autodetect: defaults.force_autodetect,
        retry_policy: crate::manager_retry_policy(defaults),
    })
}

fn has_non_empty_json_object(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .map(|map| !map.is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::AppState;
    use super::merge_connection_sources;
    use crate::application::error::ApiError;
    use crate::application::error::ErrorKind;
    use crate::application::options::ConnectionDefaults;
    use crate::config::connection_store::SavedConnection;
    use crate::config::ssh_security::SshSecurityProfile;
    use crate::domain::device::DeviceEncoding;
    use crate::interfaces::api::models::ConnectionRequest;
    use crate::interfaces::api::models::SessionRetryOptions;
    use rneter::session::RetryPolicy;
    use rneter::templates::{
        DetectFactKind, DetectFactSource, TemplateDetectFact, TemplateDetectReport,
    };
    use tokio::time::{Duration, sleep};

    #[test]
    fn infers_fish_from_linux_shell_probe_fact() {
        let report = TemplateDetectReport::from_parts(
            Vec::new(),
            vec![TemplateDetectFact {
                kind: DetectFactKind::PositiveMatch,
                source: DetectFactSource::ProbeOutput,
                command: "echo $status".to_string(),
                pattern: "(?m)^\\s*0\\s*$".to_string(),
                sample: "0".to_string(),
                weight: 25,
            }],
        );

        assert_eq!(
            report.linux_shell_flavor,
            Some(rneter::device::DeviceShellFlavor::Fish)
        );
    }

    #[test]
    fn leaves_linux_shell_flavor_unknown_without_probe_fact() {
        let report = TemplateDetectReport::from_parts(Vec::new(), Vec::new());

        assert_eq!(report.linux_shell_flavor, None);
    }

    #[test]
    fn session_retry_options_preserve_server_policy_when_absent() {
        let current = RetryPolicy::new(3)
            .with_backoff(Duration::from_millis(150), Duration::from_millis(2500))
            .with_authentication_retries(true);

        assert_eq!(
            super::resolve_session_retry_policy(current, None).unwrap(),
            current
        );
    }

    #[test]
    fn session_retry_options_override_server_policy() {
        let options = SessionRetryOptions {
            max_retries: Some(4),
            initial_backoff_ms: Some(300),
            max_backoff_ms: Some(5000),
            retry_authentication_errors: Some(true),
        };

        let policy =
            super::resolve_session_retry_policy(RetryPolicy::default(), Some(&options)).unwrap();
        assert_eq!(policy.max_retries, 4);
        assert_eq!(policy.initial_backoff, Duration::from_millis(300));
        assert_eq!(policy.max_backoff, Duration::from_millis(5000));
        assert!(policy.retry_authentication_errors);
    }

    #[test]
    fn session_retry_options_reject_invalid_backoff_order() {
        let options = SessionRetryOptions {
            max_retries: Some(1),
            initial_backoff_ms: Some(2001),
            max_backoff_ms: Some(2000),
            retry_authentication_errors: None,
        };

        let error = super::resolve_session_retry_policy(RetryPolicy::default(), Some(&options))
            .expect_err("invalid retry backoff must fail");
        assert_eq!(error.kind, ErrorKind::InvalidRequest);
    }

    fn defaults() -> ConnectionDefaults {
        ConnectionDefaults {
            engine: crate::Engine::default(),
            credential: None,
            host: Some("default-host".to_string()),
            port: Some(22),
            ssh_security: Some(SshSecurityProfile::Balanced),
            linux_shell_flavor: None,
            device_profile: Some("default-profile".to_string()),
            force_autodetect: false,
            session_retries: 0,
            retry_initial_backoff_ms: 200,
            retry_max_backoff_ms: 2000,
            retry_authentication_errors: false,
            connection: Some("lab1".to_string()),
            save_connection: None,
        }
    }

    fn saved_connection(enable_password: Option<&str>) -> SavedConnection {
        use crate::config::device_credential_store::{DeviceCredentialInput, create_credential};
        let credential = create_credential(&DeviceCredentialInput {
            name: "saved".into(),
            username: "saved-user".into(),
            password: Some("saved-pass".into()),
            enable_enabled: true,
            enable_password: enable_password.map(ToOwned::to_owned),
            ..Default::default()
        })
        .unwrap();
        SavedConnection {
            credential_id: Some(credential.id),
            host: Some("saved-host".to_string()),
            port: Some(2022),
            connect_timeout_secs: Some(45),
            device_model: None,
            software_version: None,
            ssh_security: Some(SshSecurityProfile::Secure),
            linux_shell_flavor: None,
            output_encoding: DeviceEncoding::Gbk,
            device_profile: Some("saved-profile".to_string()),
            enabled: true,
            labels: vec!["core".to_string()],
            groups: vec!["access".to_string()],
            vars: serde_json::json!({"site":"lab-a"}),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn merge_connection_sources_uses_saved_runtime_credential_and_explicit_connection_fields()
    {
        let _guard = crate::db::isolated_test_db();
        crate::db::init_sync().unwrap();
        let incoming = ConnectionRequest {
            keep_alive: None,
            connection_name: Some("lab1".to_string()),
            host: Some("explicit-host".to_string()),
            credential_id: None,
            port: None,
            connect_timeout_secs: None,
            device_model: None,
            software_version: None,
            ssh_security: Some(SshSecurityProfile::LegacyCompatible),
            linux_shell_flavor: None,
            output_encoding: None,
            device_profile: None,
            enabled: true,
            labels: vec![],
            groups: vec![],
            vars: serde_json::json!({}),
        };
        let resolved = merge_connection_sources(
            &defaults(),
            incoming,
            Some(saved_connection(Some("saved-enable"))),
            Some("lab1".to_string()),
        )
        .await
        .expect("resolved connection");

        assert_eq!(resolved.connection_name.as_deref(), Some("lab1"));
        assert_eq!(resolved.host, "explicit-host");
        assert_eq!(resolved.username, "saved-user");
        assert_eq!(resolved.password, "saved-pass");
        assert_eq!(resolved.port, 2022);
        assert_eq!(resolved.connect_timeout_secs, Some(45));
        assert_eq!(resolved.enable_password.as_deref(), Some("saved-enable"));
        assert_eq!(resolved.ssh_security, SshSecurityProfile::LegacyCompatible);
        assert_eq!(resolved.output_encoding, DeviceEncoding::Gbk);
        assert_eq!(resolved.device_profile, "saved-profile");
        assert_eq!(resolved.vars, serde_json::json!({"site":"lab-a"}));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn credential_override_never_inherits_saved_enable_secret() -> anyhow::Result<()> {
        use crate::config::device_credential_store::{DeviceCredentialInput, create_credential};
        let _guard = crate::db::isolated_test_db();
        crate::db::init_sync()?;
        let saved = saved_connection(Some("fixture-enable"));
        let selected = create_credential(&DeviceCredentialInput {
            name: "selected".into(),
            username: "other-user".into(),
            password: Some("fixture-other".into()),
            ..Default::default()
        })?;
        let mut options = defaults();
        options.credential = Some("missing".into());
        assert!(
            merge_connection_sources(
                &options,
                ConnectionRequest::default(),
                Some(saved.clone()),
                None
            )
            .await
            .is_err()
        );
        let request = ConnectionRequest {
            credential_id: Some(selected.id.clone()),
            ..Default::default()
        };
        let resolved = merge_connection_sources(&options, request, Some(saved.clone()), None)
            .await
            .unwrap();
        assert_eq!(resolved.username, "other-user");
        assert!(resolved.enable_password.is_none());
        assert_eq!(resolved.credential_id, Some(selected.id));
        #[cfg(feature = "cli")]
        {
            use clap::Parser;
            crate::config::connection_store::save_connection("edge", &saved)?;
            let cli = crate::cli::Cli::try_parse_from([
                "rauto",
                "device",
                "test",
                "--device",
                "edge",
                "--credential",
                "selected",
            ])?;
            let resolved =
                crate::cli::runtime::resolve_effective_connection(&cli.global_opts).await?;
            assert_eq!(resolved.username, "other-user");
            assert!(resolved.enable_password.is_none());
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn merge_connection_sources_preserves_enabled_stage_without_password() {
        let _guard = crate::db::isolated_test_db();
        crate::db::init_sync().unwrap();
        let resolved = merge_connection_sources(
            &defaults(),
            ConnectionRequest {
                host: Some("demo-host".to_string()),
                ..ConnectionRequest::default()
            },
            Some(saved_connection(Some(""))),
            Some("lab1".to_string()),
        )
        .await
        .expect("resolved connection");
        assert_eq!(resolved.enable_password, Some(String::new()));
    }

    #[cfg(feature = "server")]
    #[tokio::test]
    async fn shutdown_waits_for_discovery_cleanup_even_for_late_registrations() {
        for late in [false, true] {
            let state = AppState::new(defaults());
            let (cancelled, observed) = tokio::sync::oneshot::channel();
            let (release, cleanup) = tokio::sync::oneshot::channel();
            if late {
                state.begin_shutdown();
            }
            state.spawn_discovery_run("pending".into(), |mut cancel| async move {
                cancel.wait_for(|value| *value).await.unwrap();
                cancelled.send(()).unwrap();
                cleanup.await.unwrap();
            });
            if !late {
                state.begin_shutdown();
            }
            tokio::time::timeout(Duration::from_secs(2), observed)
                .await
                .unwrap()
                .unwrap();
            let mut drain = Box::pin(state.finish_discovery_runs());
            assert!(futures_util::poll!(&mut drain).is_pending());
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), drain)
                .await
                .unwrap();
            assert!(state.discovery_tasks().is_empty());
        }
    }

    #[tokio::test]
    async fn shutdown_cancels_pending_request_future() {
        let state = AppState::new(ConnectionDefaults::default());
        let shutdown_state = state.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(25)).await;
            shutdown_state.begin_shutdown();
        });

        let err = state
            .run_until_shutdown(async {
                sleep(Duration::from_secs(30)).await;
                Ok::<(), ApiError>(())
            })
            .await
            .expect_err("shutdown should cancel the in-flight request");

        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("shutting down"));

        let polled = std::cell::Cell::new(false);
        let error = state
            .run_until_shutdown(async {
                polled.set(true);
                Ok::<(), ApiError>(())
            })
            .await
            .expect_err("shutdown must take priority over a ready execution");
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert!(!polled.get());
    }
}
