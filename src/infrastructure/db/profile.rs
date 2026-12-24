use crate::domain::device::{DeviceProfile, canonical_builtin_profile_name};
use crate::infrastructure::db::content_store;
use anyhow::{Context, Result, anyhow};

pub fn canonical_profile_name(name: &str) -> String {
    canonical_builtin_profile_name(name)
        .unwrap_or_else(|| name.trim())
        .to_string()
}

pub fn resolve_profile_mode(profile_name: &str, requested_mode: Option<&str>) -> Result<String> {
    Ok(load_profile(profile_name)?.resolve_mode(profile_name, requested_mode)?)
}

fn load_profile(name: &str) -> Result<DeviceProfile> {
    if let Some(canonical) = canonical_builtin_profile_name(name) {
        return Ok(DeviceProfile::from_handler_config(
            canonical.to_string(),
            rneter::templates::by_name_config(canonical)?,
        ));
    }
    let stored = content_store::Content::Profile
        .load_sync(name)?
        .ok_or_else(|| anyhow!("device profile '{}' not found", name))?;
    toml::from_str(&stored.content)
        .with_context(|| format!("failed to parse device profile from {}", stored.locator))
}
