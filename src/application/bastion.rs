use crate::domain::connection::SshSecurityProfile;
use crate::infrastructure::db::{
    self, device_credential_store,
    inventory_catalog::{self, BastionTarget},
};
use rneter::session::SshAuthMethod;
use rneter::session::interactive::{
    HostKeyStatus, InteractiveAlgorithms, InteractiveConnection, InteractiveOptions,
    InteractiveShell, KeyAuthOutcome, KnownHosts, PtySize, SshEndpoint,
};
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Proxy capabilities for Web managers. Both modes are disabled by default.
/// Use a trusted transport and restrict outbound access to managed devices.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct BastionOptions {
    /// Open SSH terminals using server credentials and pinned host keys.
    pub enable_terminal_proxy: bool,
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
                    let mut ssh =
                        verified_transport(target, &login.username, timeout, default_security)
                            .await?;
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

async fn verified_transport(
    target: &BastionTarget,
    username: &str,
    timeout: Duration,
    default_security: Option<SshSecurityProfile>,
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
    let ssh = InteractiveConnection::connect(endpoint, store, options)
        .await
        .map_err(|error| match error {
            rneter::error::ConnectError::HostKeyChanged { .. }
            | rneter::error::ConnectError::HostKeyStore { .. } => Failure::HostKey,
            _ => Failure::Unreachable,
        })?;
    if ssh.host_identity().status != HostKeyStatus::Known {
        return Err(Failure::HostKey);
    }
    Ok(ssh)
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
