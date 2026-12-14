use crate::domain::netfact::{Authentication, Sink};
use anyhow::{Result, bail};

#[derive(Clone)]
pub struct AgentConfig {
    pub netfact: Sink,
    pub agent: AgentMeta,
}

#[derive(Clone)]
pub struct AgentMeta {
    pub name: String,
    pub heartbeat_interval: u64,
    pub probe_report_interval: u64,
}

impl AgentConfig {
    pub fn new(netfact: Sink, heartbeat_interval: u64, probe_report_interval: u64) -> Result<Self> {
        netfact.validate()?;
        if !(1..=3600).contains(&heartbeat_interval) {
            bail!("heartbeat interval must be between 1 and 3600 seconds");
        }
        let name = match &netfact.auth {
            Some(Authentication::None { agent_id }) => agent_id.clone(),
            Some(Authentication::Password { username, .. }) => username.clone(),
            None => bail!("netfact authentication mode is required"),
        };
        Ok(Self {
            netfact,
            agent: AgentMeta {
                name,
                heartbeat_interval,
                probe_report_interval,
            },
        })
    }
}
