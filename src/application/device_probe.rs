use super::{error::ApiError, state::AppState};
use crate::config::template_loader::DEFAULT_DEVICE_PROFILE;
use crate::domain::connection::safe_connection_name;
use crate::infrastructure::db::inventory_catalog::{AgentDevice, read_agent_devices};
use crate::interfaces::api::models::{DeviceProbeRequest, DeviceProbeResponse, DeviceProbeResult};
use futures_util::{StreamExt, stream};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::time::timeout;

pub(super) const MAX_MANUAL_PROBES: usize = 64;

pub(crate) async fn probe_devices(
    state: &AppState,
    request: DeviceProbeRequest,
) -> Result<DeviceProbeResponse, ApiError> {
    state
        .run_until_shutdown(async {
            let names = request
                .connections
                .iter()
                .filter_map(|name| safe_connection_name(name).ok())
                .collect::<Vec<_>>();
            let devices = read_agent_devices(DEFAULT_DEVICE_PROFILE, Some(&names))
                .await
                .map_err(|_| ApiError::internal("Unable to read probe targets"))?;
            let timeout_secs = u64::from(request.timeout_secs.max(1));
            let slots = state.probe_slots();
            let outcomes: HashMap<_, _> = stream::iter(devices)
                .map(|device| probe_one(slots, device, timeout_secs))
                .buffer_unordered(MAX_MANUAL_PROBES)
                .collect()
                .await;
            let mut results = request
                .connections
                .into_iter()
                .map(|name| {
                    let result = safe_connection_name(&name)
                        .ok()
                        .and_then(|key| outcomes.get(&key));
                    match result {
                        Some(result) => DeviceProbeResult {
                            name,
                            ..result.clone()
                        },
                        None => DeviceProbeResult {
                            name,
                            host: String::new(),
                            port: 0,
                            device_profile: String::new(),
                            reachable: false,
                            latency_ms: None,
                            error: Some("Connection not found".into()),
                        },
                    }
                })
                .collect::<Vec<_>>();
            results.sort_by(|left, right| left.name.cmp(&right.name));
            let reachable_count = results.iter().filter(|item| item.reachable).count() as u32;
            let total = results.len() as u32;
            Ok(DeviceProbeResponse {
                results,
                total,
                reachable_count,
                unreachable_count: total - reachable_count,
            })
        })
        .await
}

async fn probe_one(
    slots: &Semaphore,
    device: AgentDevice,
    timeout_secs: u64,
) -> (String, DeviceProbeResult) {
    let mut result = DeviceProbeResult {
        name: device.name.clone(),
        host: device.host,
        port: device.port,
        device_profile: device.device_profile,
        reachable: false,
        latency_ms: None,
        error: None,
    };
    if result.host.is_empty() {
        result.error = Some("Host missing in saved connection".into());
    } else {
        let _slot = slots
            .acquire()
            .await
            .expect("probe semaphore is never closed");
        let started = Instant::now();
        let target = format!("{}:{}", result.host, result.port);
        match timeout(
            Duration::from_secs(timeout_secs),
            tokio::net::TcpStream::connect(target),
        )
        .await
        {
            Ok(Ok(_)) => {
                result.reachable = true;
                result.latency_ms = Some(started.elapsed().as_millis() as u64);
            }
            Ok(Err(error)) => result.error = Some(error.to_string()),
            Err(_) => result.error = Some(format!("Connection timed out after {timeout_secs}s")),
        }
    }
    (device.name, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::error::ErrorKind;
    use crate::infrastructure::db;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn manual_probes_share_capacity_deduplicate_aliases_and_cancel_on_shutdown()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        sqlx::query(
            "INSERT INTO connections(name,host,port,created_at_ms,updated_at_ms)
            VALUES ('edge','127.0.0.1',?,1,1), ('empty',NULL,NULL,1,1),
                   ('invalid','127.0.0.1',65536,1,1)",
        )
        .bind(i64::from(listener.local_addr()?.port()))
        .execute(db::pool())
        .await?;
        let state = AppState::new(Default::default());
        let request = || DeviceProbeRequest {
            connections: ["missing", "edge.toml", "edge", "empty", "edge", "invalid"]
                .map(String::from)
                .to_vec(),
            timeout_secs: 1,
        };
        let response = probe_devices(&state, request()).await.unwrap();
        assert_eq!(
            (
                response.total,
                response.reachable_count,
                response.unreachable_count
            ),
            (6, 3, 3)
        );
        assert_eq!(
            response
                .results
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["edge", "edge", "edge.toml", "empty", "invalid", "missing"]
        );
        assert_eq!(response.results[3].port, 22);
        assert_eq!(
            response.results[3].error.as_deref(),
            Some("Host missing in saved connection")
        );
        for result in &response.results[4..] {
            assert_eq!(result.error.as_deref(), Some("Connection not found"));
        }
        timeout(Duration::from_secs(1), listener.accept()).await??;
        let permits = state
            .probe_slots()
            .acquire_many(MAX_MANUAL_PROBES as u32)
            .await?;
        let other = state.as_ref().clone();
        let pending = probe_devices(&other, request());
        tokio::pin!(pending);
        assert!(
            timeout(Duration::from_millis(50), &mut pending)
                .await
                .is_err()
        );
        state.begin_shutdown();
        let error = timeout(Duration::from_secs(1), pending).await?.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        drop(permits);
        assert_eq!(state.probe_slots().available_permits(), MAX_MANUAL_PROBES);
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
        db::close_test_db(&path).await;
        Ok(())
    }
}
