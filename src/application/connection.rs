use crate::application::autodetect::{ProfileResolution, resolve_connection_profile};
use crate::application::options::ConnectionDefaults;
use crate::config::linux_shell::LinuxShellFlavor;
use crate::config::ssh_security::{SshSecurityProfile, connection_security_options};
use crate::domain::device::DeviceEncoding;
use anyhow::{Result, anyhow};
use rneter::device::DeviceHandler;
use rneter::session::{
    ConnectionMode, ConnectionRequest as ManagerConnectionRequest, ExecutionContext, RetryPolicy,
    SshAuthMethod,
};
use std::time::Duration;

pub(crate) fn manager_connection_request(
    username: String,
    host: String,
    port: u16,
    auth: SshAuthMethod,
    enable_password: Option<String>,
    handler: DeviceHandler,
    output_encoding: DeviceEncoding,
) -> ManagerConnectionRequest {
    ManagerConnectionRequest::new_with_auth(username, host, port, auth, enable_password, handler)
        .with_output_encoding(output_encoding.to_text_encoding())
}

pub(crate) fn manager_execution_context_with_security(
    sys: Option<String>,
    ssh_security: SshSecurityProfile,
    connect_timeout_secs: Option<u64>,
) -> ExecutionContext {
    let context = ExecutionContext::new()
        .with_security_options(connection_security_options(ssh_security))
        .with_sys(sys);
    match connect_timeout_secs {
        Some(timeout_secs) => context.with_connect_timeout_secs(timeout_secs),
        None => context,
    }
}

pub(crate) fn manager_retry_policy(opts: &ConnectionDefaults) -> RetryPolicy {
    RetryPolicy::new(opts.session_retries)
        .with_backoff(
            Duration::from_millis(opts.retry_initial_backoff_ms),
            Duration::from_millis(opts.retry_max_backoff_ms),
        )
        .with_authentication_retries(opts.retry_authentication_errors)
}

#[derive(Clone)]
pub struct EffectiveConnection {
    pub(crate) engine: crate::Engine,
    pub(crate) saved: Option<Box<crate::config::connection_store::SavedConnection>>,
    pub(crate) connection_name: Option<String>,
    pub(crate) keep_alive: Option<crate::domain::connection::ConnectionKeepAlive>,
    pub(crate) credential_id: Option<String>,
    pub(crate) host: String,
    pub(crate) username: String,
    pub(crate) auth: SshAuthMethod,
    pub(crate) password: String,
    pub(crate) port: u16,
    pub(crate) connect_timeout_secs: Option<u64>,
    pub(crate) enable_password: Option<String>,
    pub(crate) ssh_security: SshSecurityProfile,
    pub(crate) linux_shell_flavor: Option<LinuxShellFlavor>,
    pub(crate) output_encoding: DeviceEncoding,
    pub(crate) device_profile: String,
    pub(crate) vars: serde_json::Value,
    pub(crate) force_autodetect: bool,
    pub(crate) retry_policy: RetryPolicy,
}

impl EffectiveConnection {
    pub(crate) fn execution_context(&self) -> ExecutionContext {
        crate::device::configure_keep_alive(
            manager_execution_context_with_security(
                None,
                self.ssh_security,
                self.connect_timeout_secs,
            ),
            self.keep_alive,
        )
    }
}

pub(crate) async fn resolve_autodetect_connection(
    mut conn: EffectiveConnection,
) -> Result<EffectiveConnection> {
    let context = conn.execution_context();
    resolve_connection_profile(&mut conn, context).await?;
    Ok(conn)
}

pub(crate) async fn test_connection(mut conn: EffectiveConnection) -> Result<EffectiveConnection> {
    let context = conn
        .execution_context()
        .with_connection_mode(ConnectionMode::OneShot)
        .with_keep_alive(false)
        .with_retry_policy(conn.retry_policy);
    if let ProfileResolution::Known = resolve_connection_profile(&mut conn, context.clone()).await?
    {
        let mut profile =
            crate::config::template_loader::load_device_profile_form(&conn.device_profile)?;
        profile.hooks = Default::default();
        let request = manager_connection_request(
            conn.username.clone(),
            conn.host.clone(),
            conn.port,
            conn.auth.clone(),
            None,
            profile.to_device_handler()?,
            conn.output_encoding,
        );
        conn.engine
            .connect(request, context, None)
            .await
            .map_err(|error| anyhow!("Failed to connect: {error}"))?;
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::{manager_execution_context_with_security, manager_retry_policy};
    use crate::application::options::ConnectionDefaults;
    use crate::config::ssh_security::SshSecurityProfile;
    use std::time::Duration;

    #[test]
    fn manager_execution_context_applies_optional_connect_timeout() {
        let default_context =
            manager_execution_context_with_security(None, SshSecurityProfile::default(), None);
        assert_eq!(default_context.connect_timeout, Duration::from_secs(60));

        let custom_context =
            manager_execution_context_with_security(None, SshSecurityProfile::default(), Some(23));
        assert_eq!(custom_context.connect_timeout, Duration::from_secs(23));
    }

    #[test]
    fn manager_retry_policy_maps_global_execution_options() {
        let opts = ConnectionDefaults {
            engine: crate::Engine::default(),
            host: None,
            port: None,
            ssh_security: None,
            linux_shell_flavor: None,
            device_profile: None,
            force_autodetect: false,
            session_retries: 3,
            retry_initial_backoff_ms: 25,
            retry_max_backoff_ms: 400,
            retry_authentication_errors: true,
            connection: None,
            credential: None,
            save_connection: None,
        };

        let policy = manager_retry_policy(&opts);
        assert_eq!(policy.max_retries, 3);
        assert_eq!(policy.initial_backoff, Duration::from_millis(25));
        assert_eq!(policy.max_backoff, Duration::from_millis(400));
        assert!(policy.retry_authentication_errors);
    }
}
