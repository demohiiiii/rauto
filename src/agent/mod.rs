pub mod config;
pub mod grpc_client;
pub mod registration;
pub mod task_grpc_server;

pub use crate::application::state::default_agent_name;
pub(crate) use crate::config::template_loader::list_available_profiles as list_agent_capabilities;
pub(crate) use crate::infrastructure::db::inventory_catalog::agent_counts;
