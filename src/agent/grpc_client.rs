use crate::agent::config::AgentConfig;
use anyhow::Result;
use netfact_protocol::{agent::v1::*, client::Client};
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Clone)]
pub struct NetfactGrpcClient {
    config: AgentConfig,
    client: Arc<OnceCell<Client>>,
}

macro_rules! report_methods {
    ($($method:ident($input:ty) -> $output:ty;)*) => {
        $(pub async fn $method(&self, payload: $input) -> Result<$output> {
            let client = self.client().await?;
            Ok(client.agent_reporting().$method(client.request(payload, true)).await?.into_inner())
        })*
    };
}

impl NetfactGrpcClient {
    pub fn new(config: AgentConfig) -> Self {
        Self {
            config,
            client: Arc::new(OnceCell::new()),
        }
    }

    pub async fn client(&self) -> Result<Client> {
        Ok(self
            .client
            .get_or_try_init(|| async {
                let client =
                    crate::application::netfact::connect_client(&self.config.netfact).await?;
                if self.config.netfact.create_space {
                    client
                        .ensure_space(&format!(
                            "agent-space-{}",
                            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                        ))
                        .await?;
                }
                Ok::<_, anyhow::Error>(client)
            })
            .await?
            .clone())
    }

    report_methods! {
        register_agent(RegisterAgentRequest) -> RegisterAgentResponse;
        send_heartbeat(HeartbeatRequest) -> AckResponse;
        notify_offline(OfflineRequest) -> AckResponse;
        report_devices(ReportDevicesRequest) -> ReportDevicesResponse;
        update_device_status(UpdateDeviceStatusRequest) -> UpdateDeviceStatusResponse;
        report_error(ReportErrorRequest) -> AckResponse;
        report_task_callback(TaskCallbackRequest) -> AckResponse;
        report_task_event(TaskEventRequest) -> AckResponse;
    }
}
