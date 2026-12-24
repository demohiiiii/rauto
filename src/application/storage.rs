use crate::application::error::ApiError;
#[cfg(feature = "server")]
use crate::config::content_store::{Content, Metadata};
use crate::config::device_profile::DeviceProfile;
#[cfg(feature = "server")]
use crate::config::interactive_template::{InteractiveTemplate, parse_interactive_template};
#[cfg(feature = "server")]
use crate::config::interactive_vars::interactive_runtime_var_names;
use crate::config::template_loader;
use crate::interfaces::api::models::{BuiltinProfileDetail, BuiltinProfileMeta};
#[cfg(feature = "server")]
use crate::interfaces::api::models::{
    CustomProfileMeta, InteractiveTemplateDetail, InteractiveTemplateMeta,
    InteractiveTemplateVarField, TemplateMeta,
};
use rneter::templates::{TemplateCapability, by_name_config, template_catalog, template_metadata};

fn builtin_aliases(name: &str) -> Vec<String> {
    match name {
        "cisco_ios" => vec!["cisco".to_string(), "ios".to_string()],
        "cisco_xe" => vec!["iosxe".to_string(), "cisco_iosxe".to_string()],
        "huawei" => vec!["vrp".to_string()],
        "h3c_comware" => vec!["h3c".to_string(), "comware".to_string()],
        "hp_comware" => vec!["hp".to_string(), "comware".to_string()],
        "hillstone_stoneos" => vec!["hillstone".to_string()],
        "juniper_junos" => vec!["juniper".to_string(), "junos".to_string()],
        "leadsec_powerv" => vec!["leadsec".to_string(), "leadsec_power".to_string()],
        "arista_eos" => vec!["arista".to_string(), "eos".to_string()],
        "fortinet" => vec!["fortigate".to_string(), "fortios".to_string()],
        "paloalto_panos" => vec![
            "paloalto".to_string(),
            "palo-alto".to_string(),
            "panos".to_string(),
        ],
        "chaitin" => vec!["safeline".to_string()],
        "qianxin" => vec!["qax".to_string(), "qian-xin".to_string()],
        "checkpoint_gaia" => vec!["check-point".to_string(), "check_point".to_string()],
        "aruba_aoscx" => vec!["aruba".to_string(), "aoscx".to_string()],
        "cisco_nxos" => vec!["nxos".to_string()],
        "cisco_asa" => vec!["asa".to_string()],
        "dell_os10" => vec!["dell".to_string(), "os10".to_string()],
        "ruijie_os" => vec!["ruijie".to_string()],
        "zte_zxros" => vec!["zte".to_string(), "zxros".to_string()],
        _ => Vec::new(),
    }
}

fn builtin_summary(name: &str, vendor: &str, family: &str) -> String {
    if name == "linux" {
        "Linux server profile".to_string()
    } else if family.is_empty() {
        format!("{vendor} profile")
    } else {
        format!("{vendor} {family} profile")
    }
}

fn capability_label(capability: TemplateCapability) -> &'static str {
    match capability {
        TemplateCapability::LoginMode => "login mode",
        TemplateCapability::EnableMode => "enable mode",
        TemplateCapability::ConfigMode => "config mode",
        TemplateCapability::SysContext => "system context",
        TemplateCapability::InteractiveInput => "interactive input",
    }
}

fn builtin_notes(vendor: &str, family: &str, capabilities: &[TemplateCapability]) -> Vec<String> {
    let mut notes = Vec::new();
    if !family.is_empty() {
        notes.push(format!("Vendor: {vendor}; family: {family}."));
    } else {
        notes.push(format!("Vendor: {vendor}."));
    }
    if !capabilities.is_empty() {
        let caps = capabilities
            .iter()
            .copied()
            .map(capability_label)
            .collect::<Vec<_>>()
            .join(", ");
        notes.push(format!("Capabilities: {caps}."));
    }
    notes
}

pub fn builtin_profiles() -> Vec<BuiltinProfileMeta> {
    template_catalog()
        .into_iter()
        .map(|meta| BuiltinProfileMeta {
            summary: builtin_summary(&meta.name, &meta.vendor, &meta.family),
            aliases: builtin_aliases(&meta.name),
            name: meta.name,
        })
        .collect()
}

pub fn builtin_profile_detail(name: &str) -> Option<BuiltinProfileDetail> {
    let canonical = template_loader::canonical_builtin_profile_name(name)?;
    let meta = template_metadata(canonical).ok()?;
    Some(BuiltinProfileDetail {
        name: meta.name.clone(),
        aliases: builtin_aliases(&meta.name),
        summary: builtin_summary(&meta.name, &meta.vendor, &meta.family),
        source: format!("rneter::templates::{}", meta.name),
        notes: builtin_notes(&meta.vendor, &meta.family, &meta.capabilities),
    })
}

pub fn builtin_profile_form(name: &str) -> Option<DeviceProfile> {
    let canonical = template_loader::canonical_builtin_profile_name(name)?;
    let config = by_name_config(canonical).ok()?;
    Some(DeviceProfile::from_handler_config(
        canonical.to_string(),
        config,
    ))
}

#[cfg(feature = "server")]
pub async fn list_custom_profiles() -> Result<Vec<CustomProfileMeta>, ApiError> {
    Ok(Content::Profile
        .names()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|name| CustomProfileMeta {
            path: Content::Profile.locator(&name),
            name,
        })
        .collect())
}

#[cfg(feature = "server")]
pub async fn list_templates() -> Result<Vec<TemplateMeta>, ApiError> {
    Ok(Content::Command
        .metadata()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|item| template_meta(item, "command", "text/plain"))
        .collect())
}

#[cfg(feature = "server")]
pub async fn list_interactive_templates() -> Result<Vec<InteractiveTemplateMeta>, ApiError> {
    Ok(Content::Interactive
        .metadata()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|item| interactive_template_meta(item, "interactive", "application/toml"))
        .collect())
}

#[cfg(feature = "server")]
pub async fn list_tx_block_templates() -> Result<Vec<TemplateMeta>, ApiError> {
    Ok(Content::TxBlock
        .metadata()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|item| template_meta(item, "tx_block", "application/json"))
        .collect())
}

#[cfg(feature = "server")]
pub async fn list_tx_workflow_templates() -> Result<Vec<TemplateMeta>, ApiError> {
    Ok(Content::TxWorkflow
        .metadata()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|item| template_meta(item, "tx_workflow", "application/json"))
        .collect())
}

#[cfg(feature = "server")]
pub async fn list_orchestration_templates() -> Result<Vec<TemplateMeta>, ApiError> {
    Ok(Content::Orchestration
        .metadata()
        .await
        .map_err(content_error)?
        .into_iter()
        .map(|item| template_meta(item, "orchestration", "application/json"))
        .collect())
}

#[cfg(feature = "server")]
fn template_meta(item: Metadata, kind: &str, content_type: &str) -> TemplateMeta {
    TemplateMeta {
        name: item.name,
        kind: kind.to_string(),
        source: "database".to_string(),
        content_type: content_type.to_string(),
        size_bytes: item.size_bytes,
        created_at_ms: item.created_at_ms,
        updated_at_ms: item.updated_at_ms,
    }
}

#[cfg(feature = "server")]
fn interactive_template_meta(
    item: Metadata,
    kind: &str,
    content_type: &str,
) -> InteractiveTemplateMeta {
    InteractiveTemplateMeta {
        name: item.name,
        kind: kind.to_string(),
        source: "database".to_string(),
        content_type: content_type.to_string(),
        size_bytes: item.size_bytes,
        created_at_ms: item.created_at_ms,
        updated_at_ms: item.updated_at_ms,
    }
}

pub(crate) fn content_error(_: anyhow::Error) -> ApiError {
    ApiError::internal("Unable to access stored templates or profiles")
}

#[cfg(feature = "server")]
pub(crate) fn interactive_detail(
    template: InteractiveTemplate,
    builtin: bool,
) -> Result<InteractiveTemplateDetail, ApiError> {
    let vars_schema = interactive_runtime_var_names(&template)
        .into_iter()
        .map(|name| {
            let allow_empty =
                builtin && matches!(name.as_str(), "transfer_username" | "transfer_password");
            InteractiveTemplateVarField::inferred(name, allow_empty)
        })
        .collect();
    let content = toml::to_string_pretty(&template).map_err(ApiError::from)?;
    Ok(InteractiveTemplateDetail {
        name: template.name,
        content,
        vars_schema,
    })
}

#[cfg(feature = "server")]
pub(crate) enum InteractiveWrite {
    Create,
    Update,
    #[cfg(feature = "agent")]
    Upsert,
}

#[cfg(feature = "server")]
pub(crate) async fn save_interactive_template(
    name: &str,
    content: &str,
    operation: InteractiveWrite,
) -> Result<InteractiveTemplateDetail, ApiError> {
    let name = safe_interactive_template_name(name)?;
    let template = parse_interactive_template(content, Some(&name))
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let detail = interactive_detail(template, false)?;
    let store = Content::Interactive;
    match operation {
        InteractiveWrite::Create => {
            if !store
                .create(&name, &detail.content)
                .await
                .map_err(content_error)?
            {
                return Err(ApiError::bad_request(
                    "interactive command template already exists",
                ));
            }
        }
        InteractiveWrite::Update => {
            if !store
                .update(&name, &detail.content)
                .await
                .map_err(content_error)?
            {
                return Err(ApiError::bad_request(
                    "interactive command template not found",
                ));
            }
        }
        #[cfg(feature = "agent")]
        InteractiveWrite::Upsert => store
            .upsert(&name, &detail.content)
            .await
            .map_err(content_error)?,
    }
    Ok(detail)
}

#[cfg(feature = "server")]
pub fn safe_profile_name(raw: &str) -> Result<String, ApiError> {
    let normalized = raw.trim().trim_end_matches(".toml");
    if normalized.is_empty() || !is_safe_name(normalized) {
        return Err(ApiError::bad_request("invalid profile name"));
    }
    Ok(normalized.to_string())
}

pub fn safe_template_name(raw: &str) -> Result<String, ApiError> {
    let normalized = raw.trim();
    if normalized.is_empty() || !is_safe_template_name(normalized) {
        return Err(ApiError::bad_request("invalid template name"));
    }
    Ok(normalized.to_string())
}

pub fn safe_interactive_template_name(raw: &str) -> Result<String, ApiError> {
    let normalized = raw.trim().trim_end_matches(".toml");
    if normalized.is_empty() || !is_safe_name(normalized) {
        return Err(ApiError::bad_request(
            "invalid interactive command template name",
        ));
    }
    Ok(normalized.to_string())
}

pub fn safe_json_template_name(raw: &str) -> Result<String, ApiError> {
    let normalized = raw.trim().trim_end_matches(".json");
    if normalized.is_empty() || !is_safe_name(normalized) {
        return Err(ApiError::bad_request("invalid template name"));
    }
    Ok(normalized.to_string())
}

fn is_safe_name(name: &str) -> bool {
    name.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn is_safe_template_name(name: &str) -> bool {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    name.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_rneter_leadsec_profile_is_fully_exposed() {
        let catalog_entry = builtin_profiles()
            .into_iter()
            .find(|profile| profile.name == "leadsec_powerv")
            .expect("LeadSec PowerV should be listed from the rneter catalog");
        assert_eq!(catalog_entry.aliases, vec!["leadsec", "leadsec_power"]);

        let detail = builtin_profile_detail("leadsec")
            .expect("LeadSec alias should resolve to builtin profile details");
        assert_eq!(detail.name, "leadsec_powerv");
        assert_eq!(detail.summary, "LeadSec PowerV profile");

        let form = builtin_profile_form("leadsec_power")
            .expect("LeadSec alias should resolve to an editable builtin profile form");
        assert_eq!(form.name, "leadsec_powerv");
        assert_eq!(form.default_mode(), "Login");
    }
}
