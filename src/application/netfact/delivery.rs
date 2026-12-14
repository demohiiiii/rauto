//! Application operations for inspecting and recovering durable Netfact deliveries.

use crate::domain::netfact::{Delivery, DeliveryRecoveryAction, SinkStatus};
use crate::infrastructure::db::netfact_store;
use anyhow::Result;

pub async fn statuses() -> Result<Vec<SinkStatus>> {
    netfact_store::statuses()
        .await
        .inspect_err(|error| super::log_storage_error("read_statuses", error))
}

#[derive(Debug)]
pub enum RecoveryError {
    InvalidReason(String),
    NotBlocked,
    Storage(anyhow::Error),
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidReason(message) => formatter.write_str(message),
            Self::NotBlocked => formatter.write_str("delivery is not blocked in the active sink"),
            Self::Storage(_) => formatter.write_str("failed to update delivery and audit record"),
        }
    }
}

impl std::error::Error for RecoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

pub async fn list(sink_id: Option<&str>, limit: u32, blocked_only: bool) -> Result<Vec<Delivery>> {
    netfact_store::recent_deliveries(sink_id, limit, blocked_only)
        .await
        .inspect_err(|error| super::log_storage_error("list_deliveries", error))
}

pub async fn retry(sink_id: &str, delivery_id: i64) -> Result<Delivery, RecoveryError> {
    recover(sink_id, delivery_id, DeliveryRecoveryAction::Retry).await
}

pub async fn discard(
    sink_id: &str,
    delivery_id: i64,
    reason: &str,
) -> Result<Delivery, RecoveryError> {
    let action = DeliveryRecoveryAction::discard(reason)
        .map_err(|error| RecoveryError::InvalidReason(error.to_string()))?;
    recover(sink_id, delivery_id, action).await
}

async fn recover(
    sink_id: &str,
    delivery_id: i64,
    action: DeliveryRecoveryAction<'_>,
) -> Result<Delivery, RecoveryError> {
    netfact_store::recover_delivery(sink_id, delivery_id, action)
        .await
        .map_err(|error| {
            let operation = match action {
                DeliveryRecoveryAction::Retry => "retry_delivery",
                DeliveryRecoveryAction::Discard(_) => "discard_delivery",
            };
            super::log_storage_error(operation, &error);
            RecoveryError::Storage(error)
        })?
        .ok_or(RecoveryError::NotBlocked)
}
