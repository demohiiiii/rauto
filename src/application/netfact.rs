//! Background delivery is independent of Agent control and device execution.
pub mod bindings;
pub mod collect;
pub mod delivery;
pub mod normalizers;

use crate::application::error::ApiError;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, Weak},
};
use tokio::sync::Mutex;

#[cfg(feature = "server")]
mod worker;
#[cfg(feature = "agent")]
pub(crate) use worker::connect_client;
#[cfg(feature = "server")]
pub use worker::start_with_sink;

pub async fn collection_lane(name: &str) -> Arc<Mutex<()>> {
    static LANES: OnceLock<Mutex<HashMap<String, Weak<Mutex<()>>>>> = OnceLock::new();
    let mut lanes = LANES.get_or_init(Mutex::default).lock().await;
    lanes.retain(|_, lane| lane.strong_count() > 0);
    if let Some(lane) = lanes.get(name).and_then(Weak::upgrade) {
        return lane;
    }
    let lane = Arc::new(Mutex::new(()));
    lanes.insert(name.into(), Arc::downgrade(&lane));
    lane
}

fn storage_category(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::PoolTimedOut) => "pool_timeout",
        Some(sqlx::Error::PoolClosed) => "pool_closed",
        Some(sqlx::Error::RowNotFound) => "row_not_found",
        Some(sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_)) => "decode",
        Some(_) => "database",
        None if error.is::<serde_json::Error>() => "serialization",
        None => "storage",
    }
}

fn log_storage_error(operation: &'static str, error: &anyhow::Error) {
    tracing::warn!(
        category = storage_category(error),
        operation,
        "netfact delivery storage operation failed"
    );
}

pub(crate) fn management_failure(error: anyhow::Error) -> ApiError {
    log_storage_error("netfact_management", &error);
    ApiError::internal("netfact storage operation failed")
}

pub(crate) fn request_error(error: anyhow::Error) -> ApiError {
    if error.is::<sqlx::Error>()
        || error.is::<serde_json::Error>()
        || error.is::<std::io::Error>()
        || error.is::<tokio::task::JoinError>()
    {
        return management_failure(error);
    }
    ApiError::bad_request(error.to_string())
}
