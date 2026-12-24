use super::*;
use crate::agent::config::AgentConfig;
use crate::application::state::AppState;
use crate::infrastructure::db;
use netfact_protocol::agent::v1::{
    self,
    agent_reporting_service_server::{AgentReportingService, AgentReportingServiceServer},
};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, Streaming};

enum Report {
    Inventory(
        ReportDevicesRequest,
        oneshot::Sender<v1::ReportDevicesResponse>,
    ),
    Status(
        UpdateDeviceStatusRequest,
        oneshot::Sender<v1::UpdateDeviceStatusResponse>,
    ),
    Error(String),
}

struct Peer(mpsc::UnboundedSender<Report>);

#[tonic::async_trait]
impl AgentReportingService for Peer {
    type OpenControlChannelStream = tokio_stream::Empty<Result<v1::ControlCommand, Status>>;

    async fn open_control_channel(
        &self,
        _: Request<Streaming<v1::ControlReply>>,
    ) -> Result<Response<Self::OpenControlChannelStream>, Status> {
        Err(Status::unimplemented("fixture"))
    }

    async fn register_agent(
        &self,
        _: Request<v1::RegisterAgentRequest>,
    ) -> Result<Response<v1::RegisterAgentResponse>, Status> {
        Ok(Response::new(v1::RegisterAgentResponse { success: true }))
    }

    async fn send_heartbeat(
        &self,
        _: Request<v1::HeartbeatRequest>,
    ) -> Result<Response<v1::AckResponse>, Status> {
        Ok(Response::new(v1::AckResponse { success: true }))
    }

    async fn notify_offline(
        &self,
        _: Request<v1::OfflineRequest>,
    ) -> Result<Response<v1::AckResponse>, Status> {
        Ok(Response::new(v1::AckResponse { success: true }))
    }

    async fn report_devices(
        &self,
        request: Request<ReportDevicesRequest>,
    ) -> Result<Response<v1::ReportDevicesResponse>, Status> {
        let (sender, receiver) = oneshot::channel();
        self.0
            .send(Report::Inventory(request.into_inner(), sender))
            .unwrap();
        receiver
            .await
            .map(Response::new)
            .map_err(|_| Status::cancelled("fixture"))
    }

    async fn update_device_status(
        &self,
        request: Request<UpdateDeviceStatusRequest>,
    ) -> Result<Response<v1::UpdateDeviceStatusResponse>, Status> {
        let (sender, receiver) = oneshot::channel();
        self.0
            .send(Report::Status(request.into_inner(), sender))
            .unwrap();
        receiver
            .await
            .map(Response::new)
            .map_err(|_| Status::cancelled("fixture"))
    }

    async fn report_error(
        &self,
        request: Request<v1::ReportErrorRequest>,
    ) -> Result<Response<v1::AckResponse>, Status> {
        self.0
            .send(Report::Error(request.into_inner().kind))
            .unwrap();
        Ok(Response::new(v1::AckResponse { success: true }))
    }

    async fn report_task_callback(
        &self,
        _: Request<v1::TaskCallbackRequest>,
    ) -> Result<Response<v1::AckResponse>, Status> {
        Err(Status::unimplemented("fixture"))
    }

    async fn report_task_event(
        &self,
        _: Request<v1::TaskEventRequest>,
    ) -> Result<Response<v1::AckResponse>, Status> {
        Err(Status::unimplemented("fixture"))
    }
}

struct Fixture {
    registrar: Arc<AgentRegistrar>,
    reports: mpsc::UnboundedReceiver<Report>,
    workers: tokio::task::JoinSet<()>,
    root: tempfile::TempDir,
    _guard: db::TestDbPathGuard,
}

impl Fixture {
    async fn new(probe_interval: u64) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let guard = db::override_test_db_path(root.path().join("rauto.db"));
        db::init().await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let sink = serde_json::from_value(json!({
            "id":"fixture", "endpoint":format!("http://{}", listener.local_addr()?), "space_id":"fixture",
            "auth":{"mode":"none", "agent_id":"fixture"}, "allow_insecure":true
        }))?;
        let registrar = Arc::new(AgentRegistrar::new(AgentConfig::new(
            sink,
            30,
            probe_interval,
        )?));
        let (sender, reports) = mpsc::unbounded_channel();
        let mut workers = tokio::task::JoinSet::new();
        workers.spawn(async move {
            tonic::transport::Server::builder()
                .add_service(AgentReportingServiceServer::new(Peer(sender)))
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });
        Ok(Self {
            registrar,
            reports,
            workers,
            root,
            _guard: guard,
        })
    }

    async fn next(&mut self) -> Report {
        timeout(Duration::from_secs(3), self.reports.recv())
            .await
            .expect("report deadline")
            .expect("report stream")
    }

    async fn close(mut self) {
        self.workers.shutdown().await;
        db::close_test_db(&self.root.path().join("rauto.db")).await;
    }
}

async fn save_device(name: &str, port: u16) -> Result<()> {
    sqlx::query("INSERT INTO connections(name,host,port,created_at_ms,updated_at_ms) VALUES (?, '127.0.0.1', ?, 1, 1)")
        .bind(name).bind(i64::from(port)).execute(db::pool()).await?;
    Ok(())
}

#[tokio::test]
async fn inventory_reads_only_reportable_fields_and_rejects_partial_snapshots() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("rauto.db");
    let _guard = db::override_test_db_path(path.clone());
    db::init().await?;
    sqlx::query("INSERT INTO connections(name,host,port,device_profile,vars_json,created_at_ms,updated_at_ms) VALUES
        ('z',' 127.0.0.1 ',NULL,NULL,'unrelated-invalid-json',1,1),
        ('missing',NULL,22,'linux','{}',1,1), ('blank','  ',22,'linux','{}',1,1),
        ('alpha','::1',2222,'linux','{}',1,1)").execute(db::pool()).await?;
    let devices = inventory_catalog::agent_devices(DEFAULT_DEVICE_PROFILE).await?;
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name, "alpha");
    assert_eq!(devices[0].port, 2222);
    assert_eq!(devices[0].device_profile, "linux");
    assert_eq!(devices[1].host, "127.0.0.1");
    assert_eq!(devices[1].port, 22);
    assert_eq!(devices[1].device_profile, DEFAULT_DEVICE_PROFILE);
    sqlx::query("UPDATE connections SET port = 65536 WHERE name = 'z'")
        .execute(db::pool())
        .await?;
    let error = inventory_catalog::agent_devices(DEFAULT_DEVICE_PROFILE)
        .await
        .unwrap_err();
    assert!(matches!(
        InventoryReadIssue::classify(&error),
        InventoryReadIssue::Port
    ));
    db::close_test_db(&path).await;
    Ok(())
}

#[tokio::test]
async fn in_flight_edits_are_coalesced_and_only_confirmed_inventory_is_probed() -> Result<()> {
    let mut fixture = Fixture::new(0).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    save_device("old", port).await?;
    fixture
        .workers
        .spawn(fixture.registrar.clone().start_device_sync_loop());
    let Report::Inventory(first, ack) = fixture.next().await else {
        panic!("initial inventory")
    };
    assert_eq!(first.devices[0].name, "old");
    sqlx::query("UPDATE connections SET name = 'new'")
        .execute(db::pool())
        .await?;
    for _ in 0..100 {
        fixture.registrar.inventory_changed();
    }
    ack.send(v1::ReportDevicesResponse {
        success: true,
        synced: 1,
    })
    .unwrap();
    let Report::Inventory(second, ack) = fixture.next().await else {
        panic!("refresh before stale status")
    };
    assert_eq!(second.devices[0].name, "new");
    assert_eq!(second.devices[0].port, u32::from(port));
    ack.send(v1::ReportDevicesResponse {
        success: true,
        synced: 0,
    })
    .unwrap();
    let Report::Error(error) = fixture.next().await else {
        panic!("partial inventory receipt")
    };
    assert_eq!(error, "device_inventory_sync_failed");
    fixture.registrar.inventory_changed();
    let Report::Inventory(retry, ack) = fixture.next().await else {
        panic!("retry inventory")
    };
    assert_eq!(retry, second);
    ack.send(v1::ReportDevicesResponse {
        success: true,
        synced: 1,
    })
    .unwrap();
    let Report::Status(status, ack) = fixture.next().await else {
        panic!("confirmed status")
    };
    assert_eq!(status.devices.len(), 1);
    assert_eq!(status.devices[0].name, "new");
    assert!(status.devices[0].reachable);
    ack.send(v1::UpdateDeviceStatusResponse {
        success: false,
        updated: 1,
    })
    .unwrap();
    let Report::Error(error) = fixture.next().await else {
        panic!("negative status receipt")
    };
    assert_eq!(error, "device_status_update_failed");
    fixture.registrar.inventory_changed();
    let Report::Status(retry, ack) = fixture.next().await else {
        panic!("retry status without replacing inventory")
    };
    assert_eq!(retry, status);
    ack.send(v1::UpdateDeviceStatusResponse {
        success: true,
        updated: 1,
    })
    .unwrap();
    fixture.registrar.inventory_changed();
    assert!(
        timeout(Duration::from_millis(100), fixture.reports.recv())
            .await
            .is_err()
    );
    fixture.registrar.inventory_updates.send_replace(1);
    let Report::Inventory(repeated, ack) = fixture.next().await else {
        panic!("re-registration inventory")
    };
    assert_eq!(repeated, second);
    ack.send(v1::ReportDevicesResponse {
        success: true,
        synced: 1,
    })
    .unwrap();
    let Report::Status(_, ack) = fixture.next().await else {
        panic!("re-registration status")
    };
    ack.send(v1::UpdateDeviceStatusResponse {
        success: true,
        updated: 1,
    })
    .unwrap();
    sqlx::query("DELETE FROM connections")
        .execute(db::pool())
        .await?;
    fixture.registrar.inventory_changed();
    let Report::Inventory(empty, _ack) = fixture.next().await else {
        panic!("empty inventory")
    };
    assert!(empty.devices.is_empty());
    fixture.close().await;
    Ok(())
}

#[tokio::test]
async fn periodic_probes_refresh_status_without_replacing_confirmed_inventory() -> Result<()> {
    let mut fixture = Fixture::new(1).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    save_device("edge", listener.local_addr()?.port()).await?;
    fixture
        .workers
        .spawn(fixture.registrar.clone().start_device_sync_loop());
    let Report::Inventory(_, ack) = fixture.next().await else {
        panic!("initial inventory")
    };
    ack.send(v1::ReportDevicesResponse {
        success: true,
        synced: 1,
    })
    .unwrap();
    let Report::Status(initial, ack) = fixture.next().await else {
        panic!("initial status")
    };
    assert!(initial.devices[0].reachable);
    drop(listener);
    ack.send(v1::UpdateDeviceStatusResponse {
        success: true,
        updated: 1,
    })
    .unwrap();
    let Report::Status(periodic, _ack) = fixture.next().await else {
        panic!("periodic status only")
    };
    assert_eq!(periodic.devices[0].name, "edge");
    assert!(!periodic.devices[0].reachable);
    fixture.close().await;
    Ok(())
}

#[tokio::test]
async fn shutdown_cancels_in_flight_sync_and_restart_can_report_again() -> Result<()> {
    let mut fixture = Fixture::new(0).await?;
    for _ in 0..2 {
        let state = AppState::managed(Default::default(), fixture.registrar.clone(), None);
        let worker = tokio::spawn(fixture.registrar.clone().run(
            state.clone(),
            "127.0.0.1".into(),
            8123,
        ));
        let Report::Inventory(_, mut ack) = fixture.next().await else {
            panic!("registration inventory")
        };
        state.inventory_changed();
        state.begin_shutdown();
        timeout(Duration::from_secs(2), worker).await??;
        timeout(Duration::from_secs(2), ack.closed()).await?;
        assert_eq!(fixture.registrar.inventory_updates.receiver_count(), 0);
    }
    fixture.close().await;
    Ok(())
}
