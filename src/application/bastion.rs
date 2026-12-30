use crate::domain::connection::SshSecurityProfile;
use crate::infrastructure::db::{
    self, device_credential_store,
    inventory_catalog::{self, BastionTarget},
};
use rneter::error::ConnectError;
use rneter::session::SshAuthMethod;
use rneter::session::interactive::{
    HostKeyAcceptance, HostKeyStatus, InteractiveAlgorithms, InteractiveConnection,
    InteractiveOptions, InteractiveShell, KeyAuthOutcome, KnownHosts, PtySize, SshEndpoint,
};
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Host key verification for managed SSH terminals. Both policies reject changed keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostKeyPolicy {
    /// Pin unknown keys before login. The first connection must use a trusted network.
    #[default]
    TrustOnFirstUse,
    /// Require the operator to preconfigure a matching fingerprint in `bastion_known_hosts`.
    Strict,
}

/// Proxy capabilities for Web managers. Both modes are disabled by default.
/// Use a trusted transport and restrict outbound access to managed devices.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct BastionOptions {
    /// Open SSH terminals using server credentials and pinned host keys.
    pub enable_terminal_proxy: bool,
    /// Applies to isolated and shared terminals, not TCP tunnels. Defaults to first-use trust.
    pub host_key_policy: HostKeyPolicy,
    pub enable_shared_terminal_session: bool,
    pub shared_session_detach_grace_secs: u32,
    /// Forward raw TCP to enabled inventory endpoints. Clients verify host keys.
    pub enable_connection_tunnel: bool,
    /// Shared session limit, including pending connections. Defaults to 32.
    pub max_proxy_sessions: NonZeroU16,
    /// Idle limit in seconds, excluding heartbeat and resize events. Defaults to 1800.
    pub proxy_idle_timeout_secs: NonZeroU32,
    /// Absolute session lifetime in seconds, including setup. Defaults to 28800.
    pub proxy_max_lifetime_secs: NonZeroU32,
}

impl Default for BastionOptions {
    fn default() -> Self {
        Self {
            enable_terminal_proxy: false,
            host_key_policy: HostKeyPolicy::default(),
            enable_shared_terminal_session: false,
            shared_session_detach_grace_secs: 30,
            enable_connection_tunnel: false,
            max_proxy_sessions: NonZeroU16::new(32).unwrap(),
            proxy_idle_timeout_secs: NonZeroU32::new(1800).unwrap(),
            proxy_max_lifetime_secs: NonZeroU32::new(28800).unwrap(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Bastion {
    pub options: BastionOptions,
    pub sessions: Arc<super::shared_sessions::SharedSessionRegistry>,
    slots: Arc<Semaphore>,
}

impl Bastion {
    pub fn new(options: BastionOptions) -> Self {
        Self {
            sessions: Arc::default(),
            slots: Arc::new(Semaphore::new(options.max_proxy_sessions.get().into())),
            options,
        }
    }

    pub fn reserve(&self) -> Option<OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().ok()
    }

    pub async fn drain(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(4),
            self.slots
                .acquire_many(self.options.max_proxy_sessions.get().into()),
        )
        .await;
    }
}

pub(crate) enum Mode {
    Terminal { term: String, size: PtySize },
    Tunnel,
}

impl Mode {
    pub async fn terminal_target(id: &str) -> anyhow::Result<Option<BastionTarget>> {
        inventory_catalog::bastion_target(&mut *db::pool().acquire().await?, id, true).await
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Terminal { .. } => "terminal_proxy",
            Self::Tunnel => "connection_tunnel",
        }
    }
    pub async fn target(&self, id: &str) -> anyhow::Result<Option<BastionTarget>> {
        inventory_catalog::bastion_target(
            &mut *db::pool().acquire().await?,
            id,
            matches!(self, Self::Terminal { .. }),
        )
        .await
    }

    async fn ensure_current(&self, target: &BastionTarget) -> Result<(), Failure> {
        let current = self
            .target(&target.id)
            .await
            .map_err(|_| Failure::Changed)?;
        if current.as_ref() != Some(target) {
            return Err(Failure::Changed);
        }
        Ok(())
    }
}

pub(crate) enum Upstream {
    Terminal(Box<InteractiveShell>),
    Tunnel(TcpStream),
}

#[derive(Clone, Copy)]
pub(crate) enum Failure {
    Unreachable,
    HostKey,
    Credentials,
    Changed,
    Authentication,
    Unsupported,
    SecurityProfile,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unreachable => "upstream_connect_failed",
            Self::HostKey => "host_key_untrusted",
            Self::Credentials => "credential_unavailable",
            Self::Changed => "snapshot_changed",
            Self::Authentication => "authentication_failed",
            Self::Unsupported => "unsupported_authentication",
            Self::SecurityProfile => "unsupported_security_profile",
        }
    }
}

impl Upstream {
    pub async fn connect(
        target: &BastionTarget,
        mode: &Mode,
        default_security: Option<SshSecurityProfile>,
        host_key_policy: HostKeyPolicy,
        trace_id: &str,
    ) -> Result<Self, Failure> {
        let timeout = Duration::from_secs(target.timeout.unwrap_or(60).min(300));
        tokio::time::timeout(timeout, async {
            mode.ensure_current(target).await?;
            match mode {
                Mode::Tunnel => {
                    let stream = TcpStream::connect((target.host.as_str(), target.port))
                        .await
                        .map_err(|_| Failure::Unreachable)?;
                    mode.ensure_current(target).await?;
                    Ok(Self::Tunnel(stream))
                }
                Mode::Terminal { term, size } => {
                    let login = target.login.as_ref().ok_or(Failure::Credentials)?;
                    let mut ssh = terminal_transport(
                        target,
                        &login.username,
                        timeout,
                        default_security,
                        trace_id,
                    )
                    .await?;
                    verify_host_key(&mut ssh, target, mode, host_key_policy, trace_id).await?;
                    let auth = device_credential_store::terminal_auth(login)
                        .await
                        .map_err(|_| Failure::Credentials)?
                        .ok_or(Failure::Changed)?;
                    mode.ensure_current(target).await?;
                    authenticate(&mut ssh, auth).await?;
                    let shell = ssh
                        .open_shell(term, *size)
                        .await
                        .map_err(|_| Failure::Unreachable)?;
                    mode.ensure_current(target).await?;
                    Ok(Self::Terminal(Box::new(shell)))
                }
            }
        })
        .await
        .unwrap_or(Err(Failure::Unreachable))
    }

    pub async fn close(self) {
        if let Self::Terminal(shell) = self {
            let _ = tokio::time::timeout(Duration::from_secs(1), shell.close()).await;
        }
    }
}

async fn terminal_transport(
    target: &BastionTarget,
    username: &str,
    timeout: Duration,
    default_security: Option<SshSecurityProfile>,
    trace_id: &str,
) -> Result<InteractiveConnection, Failure> {
    let algorithms = match target.security.or(default_security).unwrap_or_default() {
        SshSecurityProfile::Secure => return Err(Failure::SecurityProfile),
        SshSecurityProfile::LegacyCompatible => InteractiveAlgorithms::ModernWithLegacyFallback,
        SshSecurityProfile::Balanced => InteractiveAlgorithms::Modern,
        #[cfg(test)]
        SshSecurityProfile::TestNoCheck => return Err(Failure::SecurityProfile),
    };
    let endpoint = SshEndpoint {
        user: username.to_owned(),
        host: target.host.clone(),
        port: target.port,
    };
    let store = KnownHosts::new(db::db_path().with_file_name("bastion_known_hosts"));
    let options = InteractiveOptions {
        algorithms,
        connect_timeout: timeout,
        ..Default::default()
    };
    InteractiveConnection::connect(endpoint, store, options)
        .await
        .map_err(|error| match error {
            ConnectError::HostKeyChanged { .. } | ConnectError::HostKeyStore { .. } => {
                host_key_failure(target, trace_id, "verify", error)
            }
            _ => Failure::Unreachable,
        })
}

fn host_key_failure(
    target: &BastionTarget,
    trace_id: &str,
    stage: &str,
    error: ConnectError,
) -> Failure {
    match error {
        ConnectError::HostKeyChanged { .. } => tracing::warn!(
            action = "host_key_changed", trace_id, connection_id = %target.id,
            host = %target.host, port = target.port, stage, "bastion host key rejected"
        ),
        ConnectError::HostKeyStore { source, .. } => tracing::warn!(
            action = "host_key_store_failed", trace_id, connection_id = %target.id,
            stage, error_kind = ?source.kind(), "bastion host key store unavailable"
        ),
        _ => tracing::warn!(action = "host_key_accept_failed", trace_id,
            connection_id = %target.id, stage, "bastion host key acceptance failed"),
    }
    Failure::HostKey
}

async fn verify_host_key(
    ssh: &mut InteractiveConnection,
    target: &BastionTarget,
    mode: &Mode,
    policy: HostKeyPolicy,
    trace_id: &str,
) -> Result<(), Failure> {
    if ssh.host_identity().status == HostKeyStatus::Known {
        return Ok(());
    }
    if policy == HostKeyPolicy::Strict {
        tracing::warn!(action = "host_key_missing", trace_id, connection_id = %target.id,
            "bastion strict policy requires a trusted key");
        return Err(Failure::HostKey);
    }
    mode.ensure_current(target).await?;
    let pending = ssh
        .prepare_host_key_acceptance()
        .await
        .map_err(|error| host_key_failure(target, trace_id, "prepare", error))?;
    mode.ensure_current(target).await?;
    let commit = || {
        pending
            .commit()
            .map_err(|error| host_key_failure(target, trace_id, "commit", error))
    };
    let accepted = match tokio::runtime::Handle::current().runtime_flavor() {
        tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(commit),
        _ => commit(),
    }?;
    if accepted == HostKeyAcceptance::Pinned {
        let identity = ssh.host_identity();
        tracing::info!(action = "host_key_tofu_pinned", trace_id, connection_id = %target.id,
            host = %target.host, port = target.port,
            algorithm = %identity.algorithm, fingerprint = %identity.fingerprint,
            "bastion host key pinned");
    }
    Ok(())
}

async fn authenticate(ssh: &mut InteractiveConnection, auth: SshAuthMethod) -> Result<(), Failure> {
    let authenticated = match auth {
        SshAuthMethod::Password(password) => ssh.authenticate_password(&password).await,
        SshAuthMethod::PrivateKeyFile { path, passphrase } => ssh
            .authenticate_key_file_with_passphrase(&path, passphrase.as_deref())
            .await
            .map(|outcome| outcome == KeyAuthOutcome::Authenticated),
        #[cfg(target_os = "linux")]
        SshAuthMethod::PrivateKey {
            key_data,
            passphrase,
        } => {
            let key = crate::infrastructure::terminal_key::MemoryKey::new(&key_data)
                .map_err(|_| Failure::Credentials)?;
            ssh.authenticate_key_file_with_passphrase(&key.path(), passphrase.as_deref())
                .await
                .map(|outcome| outcome == KeyAuthOutcome::Authenticated)
        }
        #[cfg(not(target_os = "windows"))]
        SshAuthMethod::Agent => ssh.authenticate_agent().await,
        _ => return Err(Failure::Unsupported),
    }
    .map_err(|_| Failure::Authentication)?;
    if !authenticated {
        return Err(Failure::Authentication);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rneter::testkit::{DevicePersona, FakeSshDevice};

    #[tokio::test]
    async fn first_use_rechecks_inventory_after_lock_wait_and_drops_cancelled_writes()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let _guard = db::override_test_db_path(root.path().join("rauto.db"));
        db::init().await?;
        let device = FakeSshDevice::spawn(DevicePersona::builtin("cisco_ios")?).await?;
        sqlx::query("INSERT INTO connections(name,host,port,created_at_ms,updated_at_ms) VALUES ('edge','127.0.0.1',?,1,1)")
            .bind(device.port()).execute(db::pool()).await?;
        let id: String =
            sqlx::query_scalar("SELECT connection_id FROM connections WHERE name='edge'")
                .fetch_one(db::pool())
                .await?;
        let mode = Mode::Terminal {
            term: "xterm".into(),
            size: PtySize {
                cols: 80,
                rows: 24,
                width: 0,
                height: 0,
            },
        };
        let target = mode.target(&id).await?.unwrap();
        let pins = root.path().join("bastion_known_hosts");
        let mut ssh = InteractiveConnection::connect(
            SshEndpoint {
                host: target.host.clone(),
                port: target.port,
                user: device.persona().username.clone(),
            },
            KnownHosts::new(&pins),
            InteractiveOptions::default(),
        )
        .await?;
        let lock = std::fs::File::create_new(&pins)?;
        lock.lock()?;
        let policy = HostKeyPolicy::TrustOnFirstUse;
        let wait = Duration::from_millis(80);
        assert!(
            tokio::time::timeout(
                wait,
                verify_host_key(&mut ssh, &target, &mode, policy, "trace_cancelled")
            )
            .await
            .is_err()
        );
        {
            let pending = verify_host_key(&mut ssh, &target, &mode, policy, "trace_disabled");
            tokio::pin!(pending);
            assert!(tokio::time::timeout(wait, &mut pending).await.is_err());
            sqlx::query("UPDATE connections SET enabled=0")
                .execute(db::pool())
                .await?;
            drop(lock);
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(3), pending).await?,
                Err(Failure::Changed)
            ));
        }
        assert_eq!(ssh.host_identity().status, HostKeyStatus::FirstUse);
        assert!(std::fs::read(pins)?.is_empty());
        db::close_test_db(&db::db_path()).await;
        Ok(())
    }
}
