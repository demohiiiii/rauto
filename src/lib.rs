#![forbid(unsafe_code)]
//! Render automation templates in memory and run device operations with `Engine`.
//! Rendering and device execution are independent of the application database.
//! Enable `server` to explicitly start the persistent API and scheduler with `rauto::serve`.
//!
//! ```
//! use rauto::Renderer;
//! use serde_json::json;
//!
//! let rendered = Renderer::new().render_string("show {{ item }}", json!({"item": "version"}))?;
//! assert_eq!(rendered, "show version");
//! # Ok::<(), anyhow::Error>(())
//! ```

#[path = "domain/execution/command_policy.rs"]
pub mod command_policy;
#[path = "domain/template/renderer.rs"]
pub mod renderer;
#[path = "domain/template/variables.rs"]
mod variables;
#[path = "domain/execution/workflow_template.rs"]
pub mod workflow_template;

pub use renderer::{RenderError, Renderer};

mod engine;
#[path = "application/limits.rs"]
mod limits;
#[path = "domain/device/profile.rs"]
pub mod profile;
#[path = "domain/execution/tx_operation.rs"]
pub mod tx_operation;

pub use engine::{Engine, EngineBuilder, InvalidConcurrency, RecordingError, Session};
pub use limits::{DEFAULT_EXECUTION_CONCURRENCY, ExecutionLease};
pub use profile::ProfileError;
pub use rneter::error::ConnectError;
pub use rneter::{session, templates};
pub use tx_operation::TransactionError;
pub use workflow_template::WorkflowError;

/// Common SDK types for rendering and executing commands without application state.
pub mod prelude {
    pub use crate::session::{
        Command, CommandFlow, ConnectionRequest, ExecutionContext, SessionOperationExecutionError,
        SessionRecordLevel, TxWorkflow,
    };
    pub use crate::tx_operation::command;
    pub use crate::{ConnectError, Engine, RecordingError, RenderError, Renderer, Session};
}

#[cfg(feature = "cli")]
mod cli;
#[cfg(feature = "cli")]
pub use cli::{run_cli, run_cli_from};
#[cfg(feature = "agent")]
mod agent;
#[cfg(feature = "server")]
mod web;
#[cfg(feature = "server")]
pub use application::bastion::{BastionOptions, HostKeyPolicy};
#[cfg(feature = "server")]
pub use interfaces::grpc::{IntegrationGrpcConfig, IntegrationGrpcConfigError};
#[cfg(feature = "server")]
pub use web::{ServeError, ServeOptions, serve, serve_with_options};
#[cfg(any(feature = "cli", feature = "server"))]
mod application;
#[cfg(any(feature = "cli", feature = "server"))]
mod config;
#[cfg(any(feature = "cli", feature = "server"))]
mod device;
#[cfg(any(feature = "cli", feature = "server"))]
pub mod domain;
#[cfg(any(feature = "cli", feature = "server"))]
mod infrastructure;
#[cfg(any(feature = "cli", feature = "server"))]
pub mod interfaces;
#[cfg(any(feature = "cli", feature = "server"))]
mod orchestrator;
#[cfg(any(feature = "cli", feature = "server"))]
mod scheduler;
#[cfg(any(feature = "cli", feature = "server"))]
mod template;
#[cfg(any(feature = "cli", feature = "server"))]
pub(crate) use application::connection::{
    EffectiveConnection, manager_connection_request, manager_execution_context_with_security,
    manager_retry_policy, resolve_autodetect_connection,
};
#[cfg(feature = "cli")]
pub(crate) use cli::runtime::{
    maybe_save_connection_profile, read_required_text_input, resolve_effective_connection,
    save_named_connection,
};
#[cfg(any(feature = "cli", feature = "server"))]
use domain::task;
#[cfg(all(test, any(feature = "cli", feature = "server")))]
use infrastructure::db;
