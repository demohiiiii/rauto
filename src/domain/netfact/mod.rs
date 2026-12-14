//! Durable configuration delivery identities and operator-visible states.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
pub mod normalization;
pub mod rules;
#[cfg(test)]
use std::collections::HashSet;

#[cfg(test)]
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestFixture {
    #[serde(default)]
    pub sinks: Vec<Sink>,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

#[cfg(test)]
impl TestFixture {
    pub fn validate(&self) -> Result<()> {
        if self.sinks.len() > 64 || self.bindings.len() > 10000 {
            bail!("netfact test fixture exceeds its entry limit");
        }
        let mut sinks = HashSet::new();
        for sink in &self.sinks {
            sink.validate()?;
            if !sinks.insert(&sink.id) {
                bail!("duplicate netfact sink ID");
            }
        }
        let mut bindings = HashSet::new();
        let mut writers = HashSet::new();
        for binding in &self.bindings {
            binding.validate()?;
            if !sinks.contains(&binding.sink_id) {
                bail!("netfact binding references an unconfigured sink");
            }
            if !bindings.insert((&binding.sink_id, &binding.connection_name, &binding.kind)) {
                bail!("duplicate netfact connection binding");
            }
            if binding.enabled
                && !writers.insert((&binding.sink_id, &binding.device_id, &binding.kind))
            {
                bail!("netfact device has multiple active writers");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Authentication {
    None {
        agent_id: String,
    },
    Password {
        username: String,
        password_env: String,
    },
}

pub fn agent_id_from_hostname(hostname: &str) -> Result<String> {
    use sha2::{Digest, Sha256};
    let hostname = hostname.trim().to_lowercase();
    if hostname.is_empty() {
        bail!("hostname is empty; set --netfact-agent-id explicitly");
    }
    let name: String = hostname
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .take(220)
        .collect();
    if name == hostname {
        return Ok(format!("rauto-{name}"));
    }
    let digest = Sha256::digest(hostname.as_bytes());
    let suffix: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("rauto-{name}-{suffix}"))
}

fn environment_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sink {
    pub id: String,
    pub endpoint: String,
    pub space_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Authentication>,
    #[serde(default)]
    pub ca_file: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
    #[serde(default)]
    pub allow_insecure: bool,
    /// Create the target space when connecting if it does not exist.
    #[serde(default)]
    pub create_space: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_count")]
    pub max_pending_reports: u32,
    #[serde(default = "default_bytes")]
    pub max_pending_bytes: u64,
}

fn yes() -> bool {
    true
}
fn default_count() -> u32 {
    10000
}
fn default_bytes() -> u64 {
    64 * 1024 * 1024
}

impl Sink {
    pub fn validate(&self) -> Result<()> {
        identifier(&self.id)?;
        identifier(&self.space_id)?;
        if self.endpoint.len() > 2048
            || !(self.endpoint.starts_with("https://") || self.endpoint.starts_with("http://"))
            || self.endpoint.chars().any(char::is_whitespace)
            || self.endpoint.contains('@')
            || self.endpoint.contains('?')
            || self.endpoint.contains('#')
            || !(1..=100000).contains(&self.max_pending_reports)
            || !(1024 * 1024..=1024 * 1024 * 1024).contains(&self.max_pending_bytes)
            || self
                .ca_file
                .as_ref()
                .is_some_and(|p| p.is_empty() || p.len() > 4096)
            || self
                .server_name
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 256)
        {
            bail!("invalid netfact sink settings");
        }
        match &self.auth {
            Some(Authentication::None { agent_id }) => identifier(agent_id)?,
            Some(Authentication::Password {
                username,
                password_env,
            }) => {
                identifier(username)?;
                if username.contains(':') || !environment_name(password_env) {
                    bail!("invalid netfact password authentication settings");
                }
            }
            None => {
                bail!("netfact requires an explicit connection authentication mode")
            }
        }
        Ok(())
    }

    pub fn same_destination(&self, other: &Self) -> bool {
        // The endpoint scheme determines transport, so the persisted plaintext
        // opt-in does not identify a different destination.
        self.id == other.id
            && self.endpoint == other.endpoint
            && self.space_id == other.space_id
            && self.ca_file == other.ca_file
            && self.server_name == other.server_name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_id: Option<String>,
    pub sink_id: String,
    pub connection_name: String,
    pub device_id: String,
    pub connection_id: String,
    pub format: String,
    #[serde(default = "running")]
    pub kind: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn running() -> String {
    "running".into()
}

impl Binding {
    pub fn identity_conflicts_with(&self, other: &Self) -> bool {
        if !self.enabled || !other.enabled || self.sink_id != other.sink_id {
            return false;
        }
        if self.connection_name == other.connection_name {
            self.device_id != other.device_id || self.connection_id != other.connection_id
        } else {
            self.device_id == other.device_id
        }
    }

    pub fn is_dataset(&self) -> bool {
        self.kind != "running"
    }

    pub fn resolve_device_id(connection_name: &str, requested: Option<&str>) -> String {
        requested
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(connection_name)
            .to_owned()
    }

    pub fn validate(&self) -> Result<()> {
        for value in [
            &self.sink_id,
            &self.connection_name,
            &self.device_id,
            &self.connection_id,
            &self.format,
            &self.kind,
        ] {
            identifier(value)?;
        }
        Ok(())
    }

    /// Validate basic payload safety. Collection completion is determined by rauto's
    /// command/session state; model coverage is declared by the local normalizer.
    pub fn validate_capture(content: &str) -> Result<()> {
        if content.trim().is_empty() || content.len() > 64 * 1024 * 1024 || content.contains('\0') {
            bail!("configuration is empty, oversized or contains NUL bytes");
        }
        Ok(())
    }
}

pub fn identifier(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        bail!("invalid netfact identifier");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Captured,
    Ready,
    Accepted,
    Published,
    Quarantined,
    Failed,
    Rejected,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryRecoveryAction<'a> {
    Retry,
    Discard(&'a str),
}

impl<'a> DeliveryRecoveryAction<'a> {
    pub fn discard(reason: &'a str) -> Result<Self> {
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 256 || reason.chars().any(char::is_control)
        {
            bail!("discard reason must contain 1 to 256 printable characters");
        }
        Ok(Self::Discard(reason))
    }
}

impl DeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Captured => "captured",
            Self::Ready => "ready",
            Self::Accepted => "accepted",
            Self::Published => "published",
            Self::Quarantined => "quarantined",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Blocked => "blocked",
        }
    }
    pub fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            "captured" => Self::Captured,
            "ready" => Self::Ready,
            "accepted" => Self::Accepted,
            "published" => Self::Published,
            "quarantined" => Self::Quarantined,
            "failed" => Self::Failed,
            "rejected" => Self::Rejected,
            "blocked" => Self::Blocked,
            _ => bail!("invalid delivery state"),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capture {
    pub binding: Binding,
    pub source_session_id: String,
    pub name: String,
    pub host: String,
    pub profile: String,
    pub command: String,
    pub observed_at_ms: i64,
    pub task_id: Option<String>,
    pub content: String,
    #[serde(default)]
    pub normalized: Option<normalization::Normalized>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Delivery {
    pub id: i64,
    pub sink_id: String,
    pub device_id: String,
    pub snapshot_id: String,
    pub report_id: Option<String>,
    pub sequence: Option<i64>,
    pub receipt_id: Option<String>,
    pub state: DeliveryState,
    pub attempts: i64,
    pub reason: Option<String>,
    pub state_seq: Option<u64>,
    pub disposition: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SinkStatus {
    pub sink_id: String,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub pending_reports: i64,
    pub pending_bytes: i64,
    pub oldest_pending_at_ms: Option<i64>,
    pub last_ack_at_ms: Option<i64>,
    pub last_published_at_ms: Option<i64>,
    pub reason: Option<String>,
}

pub struct CaptureInput<'a> {
    pub connection_name: &'a str,
    pub host: &'a str,
    pub profile: &'a str,
    pub kind: &'a str,
    pub command: &'a str,
    pub content: &'a str,
    pub fetched_at_ms: i64,
    pub task_id: Option<&'a str>,
    pub schedule_run_id: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedDelivery {
    pub id: i64,
    pub sink_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_ids_are_stable_bounded_and_valid() {
        assert_eq!(
            agent_id_from_hostname(" Edge-01.Example ").unwrap(),
            "rauto-edge-01.example"
        );
        for hostname in ["网络主机", "host name", &"x".repeat(300)] {
            let id = agent_id_from_hostname(hostname).unwrap();
            assert_eq!(id, agent_id_from_hostname(hostname).unwrap());
            assert!(id.len() <= 256);
            assert!(
                id.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            );
        }
        assert_ne!(
            agent_id_from_hostname("host name").unwrap(),
            agent_id_from_hostname("host?name").unwrap()
        );
        assert_ne!(
            agent_id_from_hostname(&format!("{}a", "x".repeat(300))).unwrap(),
            agent_id_from_hostname(&format!("{}b", "x".repeat(300))).unwrap()
        );
        assert!(agent_id_from_hostname(" \n").is_err());
    }
}
