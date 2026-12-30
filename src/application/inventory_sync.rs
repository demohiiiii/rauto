use crate::infrastructure::db::{
    self, device_credential_store,
    inventory_catalog::{self, Catalog},
};
use crate::interfaces::api::models::integrations::{
    BoundConnection, Capabilities, CapabilityInclude, InventoryItems, InventoryPage, Limits,
    PageQuery,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub(crate) mod export;

pub async fn preview_connections(
    include_credentials: bool,
    visit: impl FnMut(inventory_catalog::SshPreview) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    inventory_catalog::visit_ssh_preview(include_credentials, visit).await
}

pub async fn preview_credentials(
    visit: impl FnMut(crate::domain::credential::CredentialInventoryItem) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    inventory_catalog::visit_ssh_credentials(visit).await
}

pub(crate) struct CredentialCatalog {
    pub instance_id: String,
    pub catalog_epoch: String,
    pub revision: i64,
    pub items: Vec<crate::domain::credential::DeviceCredentialMeta>,
}

pub(crate) async fn credential_catalog(
    expected_revision: Option<u64>,
) -> Result<CredentialCatalog, SyncError> {
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    if !matches_credential_revision(&catalog, expected_revision) {
        return Err(SyncError::SnapshotChanged);
    }
    let items = device_credential_store::list_credentials_on(&mut transaction).await?;
    transaction.commit().await.map_err(anyhow::Error::from)?;
    Ok(CredentialCatalog {
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        revision: catalog.credential_catalog_revision,
        items,
    })
}

fn matches_credential_revision(catalog: &Catalog, expected: Option<u64>) -> bool {
    expected
        .is_none_or(|value| i64::try_from(value).ok() == Some(catalog.credential_catalog_revision))
}

pub(super) const SCOPE: &str = "web_inventory_v1";
const CREDENTIAL_SCOPE: &str = "web_inventory_credentials_v1";
const MAX_PAGE_SIZE: u16 = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InventoryAccess {
    #[default]
    InventoryOnly,
    WebManager,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Connections,
    Credentials,
}

#[derive(Clone, Copy)]
pub enum Listing {
    Inventory,
    Extended(Resource),
}

impl Listing {
    fn scope(self) -> &'static str {
        match self {
            Self::Inventory => SCOPE,
            Self::Extended(_) => CREDENTIAL_SCOPE,
        }
    }

    fn resource(self) -> Option<Resource> {
        match self {
            Self::Inventory => None,
            Self::Extended(resource) => Some(resource),
        }
    }

    fn credential_revision(self, catalog: &Catalog) -> Option<i64> {
        self.resource().map(|_| catalog.credential_catalog_revision)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("Invalid inventory query")]
    InvalidQuery,
    #[error("Credential metadata access required")]
    Forbidden,
    #[error("Invalid inventory page limit")]
    InvalidLimit,
    #[error("Invalid inventory cursor")]
    InvalidCursor,
    #[error("Inventory changed during pagination")]
    SnapshotChanged,
    #[error("Cannot read inventory")]
    Read(#[from] anyhow::Error),
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    instance: String,
    epoch: String,
    scope: String,
    revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource: Option<Resource>,
    after: String,
}

impl Cursor {
    fn encode(catalog: &Catalog, listing: Listing, after: String) -> Result<String, SyncError> {
        let cursor = Self {
            instance: catalog.instance_id.clone(),
            epoch: catalog.catalog_epoch.clone(),
            scope: listing.scope().into(),
            revision: catalog.catalog_revision,
            credential_revision: listing.credential_revision(catalog),
            resource: listing.resource(),
            after,
        };
        let mut payload = serde_json::to_vec(&cursor).map_err(anyhow::Error::from)?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&catalog.cursor_key).map_err(anyhow::Error::from)?;
        mac.update(&payload);
        payload.extend_from_slice(&mac.finalize().into_bytes());
        Ok(URL_SAFE_NO_PAD.encode(payload))
    }

    fn position(catalog: &Catalog, listing: Listing, token: &str) -> Result<String, SyncError> {
        if token.len() > 1024 {
            return Err(SyncError::InvalidCursor);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| SyncError::InvalidCursor)?;
        let (payload, tag) = bytes
            .split_last_chunk::<32>()
            .ok_or(SyncError::InvalidCursor)?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&catalog.cursor_key).map_err(anyhow::Error::from)?;
        mac.update(payload);
        mac.verify_slice(tag)
            .map_err(|_| SyncError::InvalidCursor)?;
        let cursor: Self = serde_json::from_slice(payload).map_err(|_| SyncError::InvalidCursor)?;
        if cursor.scope != listing.scope() || cursor.resource != listing.resource() {
            return Err(SyncError::InvalidCursor);
        }
        if cursor.instance != catalog.instance_id
            || cursor.epoch != catalog.catalog_epoch
            || cursor.revision != catalog.catalog_revision
            || cursor.credential_revision != listing.credential_revision(catalog)
        {
            return Err(SyncError::SnapshotChanged);
        }
        Ok(cursor.after)
    }
}

pub async fn capabilities(
    access: InventoryAccess,
    include: Option<CapabilityInclude>,
    bastion: &crate::BastionOptions,
    allow_credential_secret_export: bool,
) -> Result<Capabilities, SyncError> {
    let mut connection = db::pool().acquire().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut connection).await?;
    let proxy = (access == InventoryAccess::WebManager
        && matches!(include, Some(CapabilityInclude::Bastion))
        && (bastion.enable_terminal_proxy || bastion.enable_connection_tunnel))
        .then_some(bastion);
    Ok(Capabilities {
        api_version: 1,
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        capabilities: match (access, include) {
            (InventoryAccess::WebManager, Some(CapabilityInclude::Bastion)) => match (
                bastion.enable_terminal_proxy,
                bastion.enable_connection_tunnel,
            ) {
                (true, true) if bastion.enable_shared_terminal_session => &[
                    "inventory.read",
                    "terminal.proxy",
                    "terminal.shared_session",
                    "tunnel.connect",
                ],
                (true, false) if bastion.enable_shared_terminal_session => &[
                    "inventory.read",
                    "terminal.proxy",
                    "terminal.shared_session",
                ],
                (true, true) => &["inventory.read", "terminal.proxy", "tunnel.connect"],
                (true, false) => &["inventory.read", "terminal.proxy"],
                (false, true) => &["inventory.read", "tunnel.connect"],
                (false, false) => &["inventory.read"],
            },
            (InventoryAccess::WebManager, Some(CapabilityInclude::Credentials)) => {
                if allow_credential_secret_export {
                    &[
                        "inventory.read",
                        "credentials.metadata.read",
                        "credentials.secrets.read",
                    ]
                } else {
                    &["inventory.read", "credentials.metadata.read"]
                }
            }
            (InventoryAccess::WebManager, Some(CapabilityInclude::Workflows)) => &[
                "inventory.read",
                "workflow.plan",
                "workflow.submit",
                "tasks.read",
                "tasks.cancel",
            ],
            _ => &["inventory.read"],
        },
        limits: Limits {
            max_page_size: MAX_PAGE_SIZE,
            max_proxy_sessions: proxy.map(|config| config.max_proxy_sessions.get()),
            proxy_idle_timeout_secs: proxy.map(|config| config.proxy_idle_timeout_secs.get()),
            proxy_max_lifetime_secs: proxy.map(|config| config.proxy_max_lifetime_secs.get()),
            shared_session_detach_grace_secs: proxy
                .filter(|config| {
                    config.enable_terminal_proxy && config.enable_shared_terminal_session
                })
                .map(|config| config.shared_session_detach_grace_secs),
        },
    })
}

pub async fn page(
    access: InventoryAccess,
    listing: Listing,
    query: PageQuery,
) -> Result<InventoryPage, SyncError> {
    if matches!(listing, Listing::Extended(_)) && access != InventoryAccess::WebManager {
        return Err(SyncError::Forbidden);
    }
    let limit = query.limit.unwrap_or(100);
    if !(1..=MAX_PAGE_SIZE).contains(&limit) {
        return Err(SyncError::InvalidLimit);
    }
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let after = query
        .cursor
        .as_deref()
        .map(|token| Cursor::position(&catalog, listing, token))
        .transpose()?;
    if matches!(listing, Listing::Extended(_)) {
        inventory_catalog::check_bindings(&mut transaction).await?;
    }
    let (items, next_id) = match listing {
        Listing::Extended(Resource::Credentials) => {
            let mut rows =
                inventory_catalog::credentials(&mut transaction, after.as_deref(), limit + 1)
                    .await?;
            let next = truncate_page(&mut rows, limit, |item| &item.credential_id);
            (InventoryItems::Credentials(rows), next)
        }
        Listing::Inventory | Listing::Extended(Resource::Connections) => {
            let extended = listing.resource().is_some();
            let mut rows =
                inventory_catalog::items(&mut transaction, after.as_deref(), limit + 1, extended)
                    .await?;
            let next = truncate_page(&mut rows, limit, |(item, _)| &item.connection_id);
            let items = if extended {
                InventoryItems::BoundConnections(
                    rows.into_iter()
                        .map(|(connection, credential_id)| BoundConnection {
                            connection,
                            credential_id,
                        })
                        .collect(),
                )
            } else {
                InventoryItems::Connections(rows.into_iter().map(|(item, _)| item).collect())
            };
            (items, next)
        }
    };
    transaction.commit().await.map_err(anyhow::Error::from)?;
    let next_cursor = next_id
        .map(|id| Cursor::encode(&catalog, listing, id))
        .transpose()?;
    Ok(InventoryPage {
        credential_catalog_revision: listing.credential_revision(&catalog),
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        catalog_revision: catalog.catalog_revision,
        scope_id: listing.scope(),
        items,
        complete: next_cursor.is_none(),
        next_cursor,
    })
}

fn truncate_page<Item>(
    items: &mut Vec<Item>,
    limit: u16,
    id: impl Fn(&Item) -> &str,
) -> Option<String> {
    if items.len() <= usize::from(limit) {
        return None;
    }
    items.truncate(usize::from(limit));
    items.last().map(|item| id(item).to_owned())
}
