use crate::config::content_store;
use crate::config::device_profile::DeviceProfile;
use crate::config::linux_shell::LinuxShellFlavor;
use anyhow::{Context, Result, anyhow};
use rneter::{
    device::DeviceHandler,
    templates::{self, DetectTemplateDefinition, TemplateProbe, TemplateProbeRule},
};
use std::collections::BTreeSet;

pub const AUTODETECT_DEVICE_PROFILE: &str = "autodetect";
pub const DEFAULT_DEVICE_PROFILE: &str = AUTODETECT_DEVICE_PROFILE;
const AUTODETECT_MODE_FALLBACK_PROFILE: &str = "linux";

pub fn is_autodetect_profile_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "auto" | "autodetect" | "detect"
    )
}

pub use crate::domain::device::canonical_builtin_profile_name;

pub fn load_device_profile(name: &str) -> Result<DeviceHandler> {
    Ok(load_device_profile_form(name)?.to_device_handler()?)
}

pub fn load_device_profile_for_connection(
    name: &str,
    linux_shell_flavor: Option<LinuxShellFlavor>,
) -> Result<DeviceHandler> {
    let mut profile = load_device_profile_form(name)?;
    if let Some(flavor) = linux_shell_flavor {
        profile.apply_shell_flavor_override(flavor.to_device_shell_flavor());
    }
    Ok(profile.to_device_handler()?)
}

pub fn load_device_profile_form(name: &str) -> Result<DeviceProfile> {
    if let Some(canonical) = canonical_builtin_profile_name(name) {
        return Ok(DeviceProfile::from_handler_config(
            canonical.to_string(),
            templates::by_name_config(canonical)?,
        ));
    }

    if let Some(stored) = content_store::Content::Profile.load_sync(name)? {
        let profile: DeviceProfile = toml::from_str(&stored.content)
            .with_context(|| format!("Failed to parse device profile from {}", stored.locator))?;
        return Ok(profile);
    }

    Err(anyhow!(
        "Device profile '{}' not found in built-ins or SQLite store",
        name
    ))
}

#[cfg(feature = "server")]
pub fn list_profile_modes(name: &str) -> Result<Vec<String>> {
    if is_autodetect_profile_name(name) {
        return list_profile_modes(AUTODETECT_MODE_FALLBACK_PROFILE);
    }

    Ok(load_device_profile_form(name)?.available_modes())
}

pub fn default_profile_mode(name: &str) -> Result<String> {
    if is_autodetect_profile_name(name) {
        return default_profile_mode(AUTODETECT_MODE_FALLBACK_PROFILE);
    }

    Ok(load_device_profile_form(name)?.default_mode())
}

pub fn default_profile_mode_for_connection(name: &str, username: &str) -> Result<String> {
    if canonical_builtin_profile_name(name) == Some("linux")
        && username.trim().eq_ignore_ascii_case("root")
    {
        return Ok("Root".to_string());
    }
    default_profile_mode(name)
}

pub fn resolve_profile_mode_for_connection(
    name: &str,
    username: &str,
    requested_mode: Option<&str>,
) -> Result<String> {
    if requested_mode.map(str::trim).is_none_or(str::is_empty) {
        return default_profile_mode_for_connection(name, username);
    }
    resolve_profile_mode(name, requested_mode)
}

pub fn resolve_profile_mode(name: &str, requested_mode: Option<&str>) -> Result<String> {
    if is_autodetect_profile_name(name) {
        return resolve_profile_mode(AUTODETECT_MODE_FALLBACK_PROFILE, requested_mode);
    }

    Ok(load_device_profile_form(name)?.resolve_mode(name, requested_mode)?)
}

pub async fn list_available_profiles() -> Result<Vec<String>> {
    Ok(available_profiles(
        content_store::Content::Profile.names().await?,
    ))
}

pub(crate) fn available_profiles(custom: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut profiles = BTreeSet::new();
    profiles.insert(AUTODETECT_DEVICE_PROFILE.to_string());
    for builtin in templates::available_templates() {
        profiles.insert((*builtin).to_string());
    }
    profiles.extend(custom);
    profiles.into_iter().collect()
}

async fn custom_detect_template_definitions() -> Result<Vec<DetectTemplateDefinition>> {
    let mut templates = Vec::new();
    for stored in content_store::list_custom_profiles().await? {
        let profile: DeviceProfile = toml::from_str(&stored.content)
            .with_context(|| format!("Failed to parse device profile from {}", stored.locator))?;
        let Some(detect_profile) = profile.detect_profile.clone() else {
            continue;
        };
        templates.push(DetectTemplateDefinition::new(
            profile.name.clone(),
            profile.to_device_handler_config(),
            detect_profile,
        ));
    }
    Ok(templates)
}

/// Build autodetect definitions with the additional Linux shell probe needed
/// to distinguish fish from POSIX shells when `$SHELL` is not authoritative.
pub async fn autodetect_template_definitions() -> Result<Vec<DetectTemplateDefinition>> {
    let mut definitions =
        templates::merge_with_builtin_detect_templates(custom_detect_template_definitions().await?);
    for definition in &mut definitions {
        if definition.template_name.eq_ignore_ascii_case("linux")
            && !definition
                .detect_profile
                .probes
                .iter()
                .any(|probe| probe.command.trim_start().starts_with("echo $status"))
        {
            definition.detect_profile.probes.push(TemplateProbe {
                command: "echo $status".to_string(),
                rules: vec![TemplateProbeRule {
                    pattern: r"(?m)^\s*0\s*$".to_string(),
                    weight: 25,
                }],
                error_patterns: Vec::new(),
            });
        }
    }
    Ok(definitions)
}

#[cfg(test)]
mod tests {
    use super::{
        default_profile_mode_for_connection, resolve_profile_mode,
        resolve_profile_mode_for_connection,
    };

    #[test]
    fn canonicalizes_mode_case_insensitively() {
        assert_eq!(
            resolve_profile_mode("IOS", Some("enable")).expect("mode"),
            "Enable"
        );
    }

    #[test]
    fn unknown_mode_retains_requested_profile_alias_in_error() {
        let error = resolve_profile_mode("vrp", Some("missing")).expect_err("unknown mode");
        assert!(error.to_string().contains("profile 'vrp'"));
    }

    #[test]
    fn splits_multi_mode_candidates_on_comma_or_pipe() {
        assert_eq!(
            resolve_profile_mode("linux", Some(" Root, User | Root ")).expect("modes"),
            "Root,User,Root"
        );
        assert_eq!(
            resolve_profile_mode("ios", Some(",,Enable||")).expect("mode"),
            "Enable"
        );
    }

    #[test]
    fn resolves_multi_mode_candidates_case_insensitively() {
        let resolved =
            resolve_profile_mode("linux", Some(" root | user ")).expect("resolve multi mode");

        assert_eq!(resolved, "Root,User");
    }

    #[test]
    fn rejects_unknown_multi_mode_candidates() {
        let err = resolve_profile_mode("linux", Some("root,missing"))
            .expect_err("unknown mode should fail");

        assert!(err.to_string().contains("root,missing"));
        assert!(err.to_string().contains("available_modes="));
    }

    #[test]
    fn root_linux_connections_default_to_root_mode() {
        assert_eq!(
            default_profile_mode_for_connection("linux", "ROOT").expect("root mode"),
            "Root"
        );
        assert_eq!(
            resolve_profile_mode_for_connection("linux", "root", None).expect("root mode"),
            "Root"
        );
        assert_eq!(
            default_profile_mode_for_connection("linux", "operator").expect("user mode"),
            "User"
        );
    }
}
