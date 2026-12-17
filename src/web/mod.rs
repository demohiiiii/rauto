#[cfg(feature = "agent")]
pub(crate) mod agent_handlers;
#[cfg(feature = "web")]
mod assets;
pub(crate) mod auth;
pub(crate) mod error;
pub(crate) mod handlers;
pub(crate) mod models;
mod server;
pub(crate) mod state;

#[cfg(feature = "agent")]
pub(crate) use server::run_agent_server;
pub(crate) use server::run_web_server;
mod embedded;
#[cfg(feature = "cli")]
pub(crate) use embedded::supervise;
pub use embedded::{ServeError, ServeOptions, serve, serve_with_options};
