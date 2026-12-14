use crate::domain::netfact::Binding;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverNetfactDeliveryRequest {
    pub reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetfactDeliveryListQuery {
    pub sink_id: Option<String>,
    pub limit: Option<u32>,
    #[serde(default)]
    pub blocked_only: bool,
}

#[derive(Debug, Serialize)]
pub struct NetfactNormalizerCatalog {
    pub normalizers: Vec<crate::domain::netfact::normalization::Normalizer>,
    pub bindings: Vec<crate::domain::netfact::normalization::NormalizerBinding>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsertNetfactBindingRequest {
    #[serde(default)]
    pub timer_id: Option<String>,
    pub sink_id: String,
    pub connection_name: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub connection_id: Option<String>,
    pub format: String,
    #[serde(default = "running")]
    pub kind: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteNetfactBindingRequest {
    pub sink_id: String,
    pub connection_name: String,
    #[serde(default = "running")]
    pub kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteNetfactBindingRuleRequest {
    pub sink_id: String,
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct NetfactBindingView {
    pub dataset_id: Option<String>,
    #[serde(flatten)]
    pub binding: Binding,
    pub profile: Option<String>,
    pub command: Option<String>,
    pub mode: Option<String>,
}

fn running() -> String {
    "running".into()
}

fn enabled() -> bool {
    true
}
