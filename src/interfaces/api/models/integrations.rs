use crate::domain::connection::InventoryItem;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct Capabilities {
    pub api_version: u8,
    pub instance_id: String,
    pub catalog_epoch: String,
    pub capabilities: &'static [&'static str],
    pub limits: Limits,
}

#[derive(Serialize)]
pub struct Limits {
    pub max_page_size: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    pub limit: Option<u16>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct InventoryPage {
    pub instance_id: String,
    pub catalog_epoch: String,
    pub catalog_revision: i64,
    pub scope_id: &'static str,
    pub items: Vec<InventoryItem>,
    pub next_cursor: Option<String>,
    pub complete: bool,
}

#[derive(Serialize)]
pub struct IntegrationError {
    pub code: &'static str,
    pub message: &'static str,
    pub trace_id: String,
}
