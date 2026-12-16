use crate::infrastructure::db::{
    self,
    inventory_catalog::{self, Catalog},
};
use crate::interfaces::api::models::integrations::{
    Capabilities, InventoryPage, Limits, PageQuery,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

const SCOPE: &str = "web_inventory_v1";
const MAX_PAGE_SIZE: u16 = 200;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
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
    after: String,
}

impl Cursor {
    fn encode(catalog: &Catalog, after: String) -> Result<String, SyncError> {
        let cursor = Self {
            instance: catalog.instance_id.clone(),
            epoch: catalog.catalog_epoch.clone(),
            scope: SCOPE.into(),
            revision: catalog.catalog_revision,
            after,
        };
        let mut payload = serde_json::to_vec(&cursor).map_err(anyhow::Error::from)?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&catalog.cursor_key).map_err(anyhow::Error::from)?;
        mac.update(&payload);
        payload.extend_from_slice(&mac.finalize().into_bytes());
        Ok(URL_SAFE_NO_PAD.encode(payload))
    }

    fn position(catalog: &Catalog, token: &str) -> Result<String, SyncError> {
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
        if cursor.instance != catalog.instance_id
            || cursor.epoch != catalog.catalog_epoch
            || cursor.scope != SCOPE
            || cursor.revision != catalog.catalog_revision
        {
            return Err(SyncError::SnapshotChanged);
        }
        Ok(cursor.after)
    }
}

pub async fn capabilities() -> Result<Capabilities, SyncError> {
    let mut connection = db::pool().acquire().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut connection).await?;
    Ok(Capabilities {
        api_version: 1,
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        capabilities: &["inventory.read"],
        limits: Limits {
            max_page_size: MAX_PAGE_SIZE,
        },
    })
}

pub async fn page(query: PageQuery) -> Result<InventoryPage, SyncError> {
    let limit = query.limit.unwrap_or(100);
    if !(1..=MAX_PAGE_SIZE).contains(&limit) {
        return Err(SyncError::InvalidLimit);
    }
    let mut transaction = db::pool().begin().await.map_err(anyhow::Error::from)?;
    let catalog = inventory_catalog::read(&mut transaction).await?;
    let after = query
        .cursor
        .as_deref()
        .map(|token| Cursor::position(&catalog, token))
        .transpose()?;
    let mut items = inventory_catalog::items(&mut transaction, after.as_deref(), limit + 1).await?;
    transaction.commit().await.map_err(anyhow::Error::from)?;
    let complete = items.len() <= usize::from(limit);
    items.truncate(usize::from(limit));
    let next_cursor = if complete {
        None
    } else {
        Some(Cursor::encode(
            &catalog,
            items[usize::from(limit) - 1].connection_id.clone(),
        )?)
    };
    Ok(InventoryPage {
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        catalog_revision: catalog.catalog_revision,
        scope_id: SCOPE,
        items,
        next_cursor,
        complete,
    })
}
