use super::{AgentRegistrar, AsyncErrorReportInput};
use crate::config::template_loader::DEFAULT_DEVICE_PROFILE;
use crate::infrastructure::db::inventory_catalog::{self, AgentDevice, InventoryReadIssue};
use anyhow::{Result, ensure};
use futures_util::future::{Fuse, FusedFuture};
use futures_util::{FutureExt, StreamExt, stream};
use netfact_protocol::agent::v1::{
    ReportDevicesRequest, ReportedDeviceStatus, ReportedInventoryDevice, UpdateDeviceStatusRequest,
};
use serde_json::json;
use std::sync::Arc;
use tokio::time::{Duration, MissedTickBehavior, interval, timeout};
use tracing::{info, warn};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_CONCURRENCY: usize = 64;

#[cfg(test)]
mod tests;

impl AgentRegistrar {
    pub(crate) fn inventory_changed(&self) {
        self.inventory_updates.send_modify(|_| {});
    }

    pub(super) async fn start_device_sync_loop(self: Arc<Self>) {
        let mut updates = self.inventory_updates.subscribe();
        updates.mark_changed();
        let period = self.config.agent.probe_report_interval;
        let mut ticker = interval(Duration::from_secs(period.max(1)));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        ticker.tick().await;
        let mut confirmed: Option<Arc<[AgentDevice]>> = None;
        let mut registration = 0;
        let mut retry_status = false;
        let probes = Fuse::terminated();
        tokio::pin!(probes);

        loop {
            let periodic = tokio::select! {
                biased;
                changed = updates.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    false
                }
                statuses = &mut probes, if !probes.is_terminated() => {
                    retry_status = self.report_statuses(statuses).await.is_err();
                    continue;
                }
                _ = ticker.tick(), if period > 0 => true,
            };
            let current = *updates.borrow_and_update();
            if registration != current {
                confirmed = None;
                registration = current;
                probes.set(Fuse::terminated());
            }
            let devices = match inventory_catalog::agent_devices(DEFAULT_DEVICE_PROFILE).await {
                Ok(devices) => devices,
                Err(error) => {
                    probes.set(Fuse::terminated());
                    retry_status = true;
                    warn!(category = %InventoryReadIssue::classify(&error), "Agent inventory read failed");
                    continue;
                }
            };
            if let Some(snapshot) = &confirmed
                && snapshot.as_ref() == devices
            {
                if (periodic || retry_status) && probes.is_terminated() {
                    probes.set(probe_devices(Arc::clone(snapshot)).fuse());
                }
                continue;
            }

            probes.set(Fuse::terminated());
            confirmed = None;
            if self.report_inventory(&devices).await.is_err() {
                continue;
            }
            let devices = Arc::from(devices);
            confirmed = Some(Arc::clone(&devices));
            probes.set(probe_devices(devices).fuse());
        }
    }

    async fn report_inventory(&self, devices: &[AgentDevice]) -> Result<()> {
        let count = u32::try_from(devices.len())?;
        let payload = ReportDevicesRequest {
            name: self.config.agent.name.clone(),
            devices: devices
                .iter()
                .map(|device| ReportedInventoryDevice {
                    name: device.name.clone(),
                    host: device.host.clone(),
                    port: device.port.into(),
                    device_profile: device.device_profile.clone(),
                })
                .collect(),
        };
        let result = self.grpc.report_devices(payload).await.and_then(|ack| {
            ensure!(
                ack.success && ack.synced == count,
                "incomplete inventory acknowledgment"
            );
            Ok(())
        });
        if let Err(error) = &result {
            warn!(devices_count = count, "Agent inventory sync failed");
            self.report_async_error_best_effort(
                AsyncErrorReportInput::new(
                    "device_inventory_sync_failed",
                    "Agent inventory sync failed",
                )
                .with_category("sync")
                .with_operation(Some("agent_device_inventory_sync".into()))
                .with_target_url(Some(self.reporting_target(
                    "/netfact.agent.v1.AgentReportingService/ReportDevices",
                )))
                .with_http_method(Some(self.reporting_http_method().into()))
                .with_details(Some(
                    json!({"devices_count": count, "grpc_code": grpc_code(error)}),
                )),
            )
            .await;
        } else {
            info!(devices_count = count, "Agent inventory synced");
        }
        result
    }

    async fn report_statuses(&self, devices: Vec<ReportedDeviceStatus>) -> Result<()> {
        let count = u32::try_from(devices.len())?;
        let payload = UpdateDeviceStatusRequest {
            name: self.config.agent.name.clone(),
            devices,
        };
        let result = self
            .grpc
            .update_device_status(payload)
            .await
            .and_then(|ack| {
                ensure!(
                    ack.success && ack.updated == count,
                    "incomplete status acknowledgment"
                );
                Ok(())
            });
        if let Err(error) = &result {
            warn!(devices_count = count, "Agent status update failed");
            self.report_async_error_best_effort(
                AsyncErrorReportInput::new(
                    "device_status_update_failed",
                    "Agent status update failed",
                )
                .with_category("sync")
                .with_operation(Some("agent_device_status_update".into()))
                .with_target_url(Some(self.reporting_target(
                    "/netfact.agent.v1.AgentReportingService/UpdateDeviceStatus",
                )))
                .with_http_method(Some(self.reporting_http_method().into()))
                .with_details(Some(json!({
                    "devices_count": count,
                    "probe_timeout_secs": PROBE_TIMEOUT.as_secs(),
                    "grpc_code": grpc_code(error)
                }))),
            )
            .await;
        }
        result
    }
}

fn grpc_code(error: &anyhow::Error) -> Option<String> {
    error
        .downcast_ref::<tonic::Status>()
        .map(|status| format!("{:?}", status.code()))
}

async fn probe_devices(devices: Arc<[AgentDevice]>) -> Vec<ReportedDeviceStatus> {
    let mut statuses: Vec<_> = stream::iter(0..devices.len())
        .map(move |index| {
            let snapshot = Arc::clone(&devices);
            async move {
                let device = &snapshot[index];
                let target = format!("{}:{}", device.host, device.port);
                let reachable = matches!(
                    timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect(target)).await,
                    Ok(Ok(_))
                );
                ReportedDeviceStatus {
                    name: device.name.clone(),
                    host: device.host.clone(),
                    reachable,
                }
            }
        })
        .buffer_unordered(PROBE_CONCURRENCY)
        .collect()
        .await;
    statuses.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    statuses
}
