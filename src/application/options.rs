use crate::domain::connection::SshSecurityProfile;
use crate::domain::device::LinuxShellFlavor;

#[derive(Clone)]
pub struct ConnectionDefaults {
    pub(crate) engine: crate::Engine,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub ssh_security: Option<SshSecurityProfile>,
    pub linux_shell_flavor: Option<LinuxShellFlavor>,
    pub device_profile: Option<String>,
    pub force_autodetect: bool,
    pub session_retries: usize,
    pub retry_initial_backoff_ms: u64,
    pub retry_max_backoff_ms: u64,
    pub retry_authentication_errors: bool,
    pub connection: Option<String>,
    pub credential: Option<String>,
    pub save_connection: Option<String>,
}

impl Default for ConnectionDefaults {
    fn default() -> Self {
        Self::with_engine(crate::Engine::default())
    }
}

impl ConnectionDefaults {
    pub(crate) fn with_engine(engine: crate::Engine) -> Self {
        Self {
            engine,
            host: None,
            port: None,
            ssh_security: None,
            linux_shell_flavor: None,
            device_profile: None,
            force_autodetect: false,
            session_retries: 0,
            retry_initial_backoff_ms: 200,
            retry_max_backoff_ms: 2000,
            retry_authentication_errors: false,
            connection: None,
            credential: None,
            save_connection: None,
        }
    }
}
