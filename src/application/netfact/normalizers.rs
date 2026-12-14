use crate::domain::netfact::normalization::{Normalizer, NormalizerBinding};
use crate::infrastructure::db::netfact_normalizer_store as store;
use crate::interfaces::api::models::NetfactNormalizerCatalog;
use anyhow::Result;

pub async fn catalog() -> Result<NetfactNormalizerCatalog> {
    Ok(NetfactNormalizerCatalog {
        normalizers: store::list().await?,
        bindings: store::bindings().await?,
    })
}

pub async fn get(id: &str, version: &str) -> Result<Option<Normalizer>> {
    store::get(id, version).await
}

pub async fn register(definition: Normalizer) -> Result<Normalizer> {
    store::register(definition).await
}

pub async fn bind(binding: NormalizerBinding) -> Result<NormalizerBinding> {
    store::bind(binding).await
}
