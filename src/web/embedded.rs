use super::run_web_server;
use crate::application::options::ConnectionDefaults;
use crate::config::paths;
use crate::infrastructure::{db, runtime::RuntimeLock};
use std::future::Future;
use tokio::net::TcpListener;
use tokio::runtime::RuntimeFlavor;
use tokio::sync::oneshot;

/// Optional capabilities for [`serve_with_options`]. All are disabled by default.
#[derive(Default)]
#[non_exhaustive]
pub struct ServeOptions {
    /// Enable the configured gRPC integration endpoints.
    pub integration_grpc: Option<crate::IntegrationGrpcConfig>,
    /// Allow Web managers to export all plaintext device secrets, including unbound credentials.
    /// Enable only on a trusted local connection or behind a trusted HTTPS gateway.
    pub allow_credential_secret_export: bool,
    /// SSH terminal and TCP tunnel policies for native Web clients.
    pub bastion: crate::BastionOptions,
}

/// Startup and runtime failures of the embedded API service.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServeError {
    #[error("a nonempty service password is required")]
    EmptyPassword,
    #[error("rauto service requires a multi-thread Tokio runtime")]
    RuntimeRequired,
    #[error("set RAUTO_HOME before starting the embedded service")]
    HomeRequired,
    #[error("RAUTO_HOME is already in use")]
    HomeInUse,
    #[error(
        "RAUTO_HOME has an active delivery destination. Use a dedicated directory for the embedded service"
    )]
    ActiveDelivery,
    #[error("embedded service initialization failed: {0}")]
    Initialization(#[source] anyhow::Error),
    #[error("embedded service task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("embedded service failed: {0}")]
    Service(#[source] anyhow::Error),
}

/// Serve the authenticated API and scheduler on a caller-bound listener.
/// Set RAUTO_HOME before starting a multi-thread Tokio runtime. The directory
/// is process-wide and exclusively locked until shutdown finishes. The supplied
/// password stays in memory. Dropping the future also requests shutdown.
///
/// # Errors
/// Returns [`ServeError`] if prerequisites, initialization or service execution fail.
pub async fn serve(
    listener: TcpListener,
    password: String,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), ServeError> {
    serve_with_options(listener, password, ServeOptions::default(), shutdown).await
}

/// Serves the authenticated API with optional integration endpoints.
///
/// # Errors
/// Returns [`ServeError`] if prerequisites, initialization, or service execution fail.
pub async fn serve_with_options(
    listener: TcpListener,
    password: String,
    options: ServeOptions,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), ServeError> {
    if password.trim().is_empty() {
        return Err(ServeError::EmptyPassword);
    }
    if !tokio::runtime::Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread)
    {
        return Err(ServeError::RuntimeRequired);
    }
    if std::env::var_os("RAUTO_HOME").is_none_or(|path| path.is_empty()) {
        return Err(ServeError::HomeRequired);
    }
    let home = paths::rauto_home_dir();
    let lock = RuntimeLock::try_acquire(&home)
        .map_err(ServeError::Initialization)?
        .ok_or(ServeError::HomeInUse)?;
    paths::ensure_default_layout().map_err(ServeError::Initialization)?;
    db::init().await.map_err(ServeError::Initialization)?;
    if db::netfact_store::has_enabled_sink()
        .await
        .map_err(ServeError::Initialization)?
    {
        return Err(ServeError::ActiveDelivery);
    }
    supervise(shutdown, |stopped| async move {
        run_web_server(
            listener,
            password,
            ConnectionDefaults::default(),
            None,
            options,
            &lock,
            stopped,
        )
        .await
    })
    .await?
    .map_err(ServeError::Service)
}

pub(crate) async fn supervise<Service>(
    shutdown: impl Future<Output = ()> + Send,
    start: impl FnOnce(oneshot::Receiver<()>) -> Service,
) -> Result<anyhow::Result<()>, tokio::task::JoinError>
where
    Service: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let (stop, stopped) = oneshot::channel();
    let mut service = tokio::spawn(start(stopped));
    tokio::select! {
        result = &mut service => result,
        () = shutdown => {
            drop(stop);
            service.await
        }
    }
}
