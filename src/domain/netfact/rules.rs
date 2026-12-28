//! Dynamic delivery selectors and their device identity policy.
use super::{Binding, identifier};
use anyhow::{Context, Result, bail};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BindingSelector {
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default, alias = "tags")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub vendor_regex: Option<String>,
    #[serde(default)]
    pub model_regex: Option<String>,
    #[serde(default)]
    pub version_regex: Option<String>,
}

pub struct CompiledSelector {
    groups: Vec<String>,
    labels: Vec<String>,
    vendor: Option<Regex>,
    model: Option<Regex>,
    version: Option<Regex>,
}

impl BindingSelector {
    pub fn compile(&self) -> Result<CompiledSelector> {
        if self.groups.is_empty()
            && self.labels.is_empty()
            && self.vendor_regex.is_none()
            && self.model_regex.is_none()
            && self.version_regex.is_none()
        {
            bail!("a binding rule requires a group, label, or regular expression");
        }
        for values in [&self.groups, &self.labels] {
            if values.len() > 128 {
                bail!("binding selector exceeds its group or label limit");
            }
            for value in values {
                crate::domain::connection::normalize_simple_name(value)?;
                if value != value.trim() || value.len() > 256 {
                    bail!("binding selector names must be trimmed and at most 256 bytes");
                }
            }
        }
        Ok(CompiledSelector {
            groups: self.groups.clone(),
            labels: self.labels.clone(),
            vendor: compile_pattern(self.vendor_regex.as_deref(), "vendor_regex")?,
            model: compile_pattern(self.model_regex.as_deref(), "model_regex")?,
            version: compile_pattern(self.version_regex.as_deref(), "version_regex")?,
        })
    }
}

fn compile_pattern(value: Option<&str>, field: &str) -> Result<Option<Regex>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.trim().is_empty() || value.len() > 512 {
        bail!("{field} must be a nonempty regular expression of at most 512 bytes");
    }
    RegexBuilder::new(value)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map(Some)
        .with_context(|| format!("invalid {field}"))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BindingRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_id: Option<String>,
    pub id: String,
    pub sink_id: String,
    pub selector: BindingSelector,
    pub format: String,
    #[serde(default = "super::running")]
    pub kind: String,
    #[serde(default = "super::yes")]
    pub enabled: bool,
}

impl BindingRule {
    pub fn validate(&self) -> Result<()> {
        if self.kind != "running" {
            bail!("binding rules currently support running configuration only");
        }
        identifier(&self.id)?;
        if self.id != self.id.trim() {
            bail!("binding rule ID must be trimmed");
        }
        self.binding_for("validation").validate()?;
        self.selector.compile()?;
        Ok(())
    }

    #[must_use]
    pub fn binding_for(&self, connection_name: &str) -> Binding {
        Binding {
            timer_id: self.timer_id.clone(),
            sink_id: self.sink_id.clone(),
            connection_name: connection_name.into(),
            device_id: connection_name.into(),
            connection_id: connection_name.into(),
            format: self.format.clone(),
            kind: self.kind.clone(),
            enabled: self.enabled,
        }
    }
}

/// Inventory facts only; credentials and arbitrary connection variables are excluded.
#[derive(Clone, Debug, Serialize)]
pub struct BindingDevice {
    pub connection_name: String,
    pub profile: Option<String>,
    pub vendor: Option<String>,
    pub device_model: Option<String>,
    pub software_version: Option<String>,
    pub serial_number: Option<String>,
    pub groups: Vec<String>,
    pub labels: Vec<String>,
    pub enabled: bool,
    pub host: Option<String>,
}

impl CompiledSelector {
    #[must_use]
    pub fn matches(&self, device: &BindingDevice) -> bool {
        fn names(required: &[String], actual: &[String]) -> bool {
            required.is_empty() || required.iter().any(|name| actual.contains(name))
        }
        fn text(pattern: Option<&Regex>, value: Option<&str>) -> bool {
            pattern.is_none_or(|pattern| {
                value
                    .filter(|value| !value.is_empty())
                    .is_some_and(|value| pattern.is_match(value))
            })
        }
        device.enabled
            && device
                .host
                .as_deref()
                .is_some_and(|host| !host.trim().is_empty())
            && names(&self.groups, &device.groups)
            && names(&self.labels, &device.labels)
            && text(self.vendor.as_ref(), device.vendor.as_deref())
            && text(self.model.as_ref(), device.device_model.as_deref())
            && text(self.version.as_ref(), device.software_version.as_deref())
    }
}

#[derive(Debug, Serialize)]
pub struct BindingRuleView {
    #[serde(flatten)]
    pub rule: BindingRule,
    pub matched_count: usize,
    pub effective_count: usize,
    pub conflict_count: usize,
}

#[derive(Debug, Serialize)]
pub struct BindingRuleMatch {
    #[serde(flatten)]
    pub device: BindingDevice,
    pub overridden: bool,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct BindingRulePreview {
    pub matched_count: usize,
    pub effective_count: usize,
    pub conflict_count: usize,
    /// At most 100 examples; counts cover the complete inventory.
    pub devices: Vec<BindingRuleMatch>,
}

pub fn analyze(
    rule: &BindingRule,
    devices: &[BindingDevice],
    rules: &[BindingRule],
    bindings: &[Binding],
) -> Result<BindingRulePreview> {
    let selector = rule.selector.compile()?;
    let compiled = rules
        .iter()
        .map(|other| Ok((other, other.selector.compile()?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(analyze_compiled(
        rule, &selector, devices, &compiled, bindings,
    ))
}

pub(crate) fn analyze_compiled(
    rule: &BindingRule,
    selector: &CompiledSelector,
    devices: &[BindingDevice],
    compiled: &[(&BindingRule, CompiledSelector)],
    bindings: &[Binding],
) -> BindingRulePreview {
    let mut preview = BindingRulePreview {
        matched_count: 0,
        effective_count: 0,
        conflict_count: 0,
        devices: Vec::new(),
    };
    for device in devices.iter().filter(|device| selector.matches(device)) {
        preview.matched_count += 1;
        // A disabled explicit binding is an opt-out from inherited rules as well.
        let overridden = bindings.iter().any(|binding| {
            binding.sink_id == rule.sink_id
                && binding.kind == rule.kind
                && binding.connection_name == device.connection_name
        });
        let mut conflicts = Vec::new();
        if rule.enabled && !overridden {
            for (other, selector) in compiled {
                if other.enabled
                    && other.sink_id == rule.sink_id
                    && other.kind == rule.kind
                    && other.id != rule.id
                    && selector.matches(device)
                {
                    conflicts.push(other.id.clone());
                }
            }
            let inherited = rule.binding_for(&device.connection_name);
            for binding in bindings
                .iter()
                .filter(|binding| inherited.identity_conflicts_with(binding))
            {
                conflicts.push(format!(
                    "identity conflicts with {} ({})",
                    binding.connection_name, binding.kind
                ));
            }
            if conflicts.is_empty() {
                preview.effective_count += 1;
            } else {
                preview.conflict_count += 1;
            }
        }
        if preview.devices.len() < 100 {
            preview.devices.push(BindingRuleMatch {
                device: device.clone(),
                overridden,
                conflicts,
            });
        }
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> BindingDevice {
        BindingDevice {
            connection_name: "edge".into(),
            profile: Some("cisco_ios".into()),
            vendor: Some("Cisco".into()),
            device_model: Some("C9300-48P".into()),
            serial_number: Some("FCW1234L0AB".into()),
            software_version: Some("17.9.5".into()),
            groups: vec!["east".into()],
            labels: vec!["production".into()],
            enabled: true,
            host: Some("192.0.2.1".into()),
        }
    }

    #[test]
    fn categories_intersect_and_names_within_each_category_form_a_union() {
        let selector = BindingSelector {
            groups: vec!["west".into(), "east".into()],
            labels: vec!["production".into()],
            vendor_regex: Some("(?i)^cisco$".into()),
            model_regex: Some("^C9[23]00".into()),
            version_regex: Some(r"^17\.9\.".into()),
        }
        .compile()
        .unwrap();
        let mut facts = device();
        assert!(selector.matches(&facts));
        facts.labels.clear();
        assert!(!selector.matches(&facts));
        facts = device();
        facts.software_version = None;
        assert!(!selector.matches(&facts));
        facts = device();
        facts.enabled = false;
        assert!(!selector.matches(&facts));
    }

    #[test]
    fn rejects_empty_invalid_and_unbounded_selectors() {
        assert!(BindingSelector::default().compile().is_err());
        for pattern in ["", "[", &"x".repeat(513)] {
            assert!(
                BindingSelector {
                    model_regex: Some(pattern.into()),
                    ..Default::default()
                }
                .compile()
                .is_err()
            );
        }
        assert!(
            BindingSelector {
                groups: vec![" east ".into()],
                ..Default::default()
            }
            .compile()
            .is_err()
        );
    }
}
