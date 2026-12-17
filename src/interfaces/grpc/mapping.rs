use super::{MAX_MESSAGE_BYTES, auth::Principal};
use crate::application::inventory_sync;
use crate::infrastructure::db::inventory_catalog::InventoryReadIssue;
use netfact_protocol::agent::v1::{
    AgentInfoResponse, ConnectionMeta, DeviceCredential, ListConnectionsResponse,
    ListCredentialsResponse,
};
use tonic::Status;

pub(super) fn info(principal: &Principal) -> AgentInfoResponse {
    let mut capabilities = vec!["inventory.read".into()];
    if principal.credentials {
        capabilities.push("credentials.metadata.read".into());
    }
    AgentInfoResponse {
        name: env!("CARGO_PKG_NAME").into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities,
        managed: false,
        ..Default::default()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("preview too large")]
struct TooLarge;

fn read_error(error: &anyhow::Error) -> Status {
    if error.is::<TooLarge>() {
        return Status::resource_exhausted("Preview exceeds message limit");
    }
    match InventoryReadIssue::classify(error) {
        InventoryReadIssue::Unavailable => Status::unavailable("Inventory unavailable"),
        InventoryReadIssue::Query | InventoryReadIssue::Internal => {
            Status::internal("Inventory read failed")
        }
        _ => Status::data_loss("Invalid inventory data"),
    }
}

fn append<Item: prost::Message>(
    items: &mut Vec<Item>,
    remaining: &mut usize,
    item: Item,
) -> anyhow::Result<()> {
    *remaining = remaining
        .checked_sub(prost::encoding::message::encoded_len(1, &item))
        .ok_or(TooLarge)?;
    items.push(item);
    Ok(())
}

pub(super) async fn connections(
    include_credentials: bool,
) -> Result<ListConnectionsResponse, Status> {
    let mut remaining = MAX_MESSAGE_BYTES;
    let mut connections = Vec::new();
    inventory_sync::preview_connections(include_credentials, |connection| {
        let (credential_id, credential_name) = connection
            .credential
            .map(|item| (item.credential_id, item.name))
            .unwrap_or_default();
        append(
            &mut connections,
            &mut remaining,
            ConnectionMeta {
                name: connection.name,
                host: connection.host,
                port: u32::from(connection.port),
                device_profile: connection.device_profile.unwrap_or_default(),
                device_model: connection.device_model.unwrap_or_default(),
                software_version: connection.software_version.unwrap_or_default(),
                credential_id,
                credential_name,
                ..Default::default()
            },
        )
    })
    .await
    .map_err(|error| read_error(&error))?;
    Ok(ListConnectionsResponse { connections })
}

pub(super) async fn credentials() -> Result<ListCredentialsResponse, Status> {
    let mut remaining = MAX_MESSAGE_BYTES;
    let mut credentials = Vec::new();
    inventory_sync::preview_credentials(|credential| {
        append(
            &mut credentials,
            &mut remaining,
            DeviceCredential {
                id: credential.credential_id,
                name: credential.name,
                username: credential.username,
                auth_type: credential.auth_type.as_str().into(),
                has_auth_secret: credential.has_auth_secret,
                ..Default::default()
            },
        )
    })
    .await
    .map_err(|error| read_error(&error))?;
    Ok(ListCredentialsResponse { credentials })
}
