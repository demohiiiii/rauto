use super::*;
use crate::application::netfact::delivery;
use crate::domain::netfact::TestFixture;
use crate::{
    domain::device::NewDeviceConfigSnapshot,
    infrastructure::db::{self, device_config_store},
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Streaming};

#[derive(Clone, Default)]
struct Mock {
    lose_ack: Arc<AtomicBool>,
    chunks: Arc<AtomicUsize>,
    reports: Arc<Mutex<Vec<Vec<u8>>>>,
    receipts: Arc<Mutex<HashMap<String, (String, v1::Receipt)>>>,
}

#[tonic::async_trait]
impl v1::ingest_service_server::IngestService for Mock {
    type PushReportsStream = ReceiverStream<Result<v1::PushEvent, Status>>;
    async fn push_reports(
        &self,
        request: Request<Streaming<v1::PushFrame>>,
    ) -> Result<Response<Self::PushReportsStream>, Status> {
        assert_eq!(request.metadata().get("x-netfact-space").unwrap(), "east");
        let mut input = request.into_inner();
        assert!(matches!(
            input.message().await?.unwrap().frame,
            Some(v1::push_frame::Frame::Hello(_))
        ));
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<v1::PushEvent, Status>>(1);
        let mock = self.clone();
        tokio::spawn(async move {
            tx.send(Ok(v1::PushEvent {
                event: Some(v1::push_event::Event::Ready(v1::Ready {
                    limits: Some(limits()),
                })),
            }))
            .await
            .unwrap();
            let mut upload: Option<(v1::ConfigurationStart, Vec<u8>)> = None;
            while let Ok(Some(frame)) = input.message().await {
                let batch = match frame.frame {
                    Some(v1::push_frame::Frame::Batch(batch)) => batch,
                    Some(v1::push_frame::Frame::ConfigurationStart(start)) => {
                        let progress = v1::ConfigurationProgress {
                            report_id: start.report_id.clone(),
                            received_bytes: 0,
                        };
                        upload = Some((start, Vec::new()));
                        if tx
                            .send(Ok(v1::PushEvent {
                                event: Some(v1::push_event::Event::ConfigurationProgress(progress)),
                            }))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    }
                    Some(v1::push_frame::Frame::ConfigurationChunk(chunk)) => {
                        mock.chunks.fetch_add(1, Ordering::SeqCst);
                        let (start, bytes) = upload.as_mut().unwrap();
                        assert_eq!(chunk.offset, bytes.len() as u64);
                        assert!(chunk.data.len() <= limits().max_chunk_bytes as usize);
                        bytes.extend_from_slice(&chunk.data);
                        if (bytes.len() as u64) < start.total_bytes {
                            let progress = v1::ConfigurationProgress {
                                report_id: start.report_id.clone(),
                                received_bytes: bytes.len() as u64,
                            };
                            if tx
                                .send(Ok(v1::PushEvent {
                                    event: Some(v1::push_event::Event::ConfigurationProgress(
                                        progress,
                                    )),
                                }))
                                .await
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                        let (start, bytes) = upload.take().unwrap();
                        assert_eq!(bytes.len() as u64, start.total_bytes);
                        assert_eq!(netfact_protocol::report_digest(&bytes), start.report_digest);
                        v1::ReportBatch {
                            reports: vec![v1::ReportFrame {
                                report_bytes: bytes,
                            }],
                        }
                    }
                    _ => panic!("report frame required"),
                };
                for frame in batch.reports {
                    mock.reports.lock().await.push(frame.report_bytes.clone());
                    let report = v1::ReportV1::decode(frame.report_bytes.as_slice()).unwrap();
                    let receipt = v1::Receipt {
                        acceptance: Some(v1::Ack {
                            report_id: report.report_id.clone(),
                            receipt_id: format!("receipt-{}", report.report_id),
                            ingest_seq: 1,
                            durability: "local_synced".into(),
                        }),
                        state: v1::ReceiptState::Published as i32,
                        state_seq: Some(1),
                        disposition: Some("current".into()),
                        ..Default::default()
                    };
                    mock.receipts.lock().await.insert(
                        report.report_id,
                        (
                            netfact_protocol::report_digest(&frame.report_bytes),
                            receipt.clone(),
                        ),
                    );
                    if mock.lose_ack.swap(false, Ordering::SeqCst) {
                        return;
                    }
                    if tx
                        .send(Ok(v1::PushEvent {
                            event: Some(v1::push_event::Event::Ack(receipt.acceptance.unwrap())),
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }
    async fn get_receipt(
        &self,
        request: Request<v1::GetReceiptRequest>,
    ) -> Result<Response<v1::Receipt>, Status> {
        let id = request.into_inner().receipt_id;
        self.receipts
            .lock()
            .await
            .values()
            .find(|(_, r)| r.acceptance.as_ref().unwrap().receipt_id == id)
            .map(|(_, r)| Response::new(r.clone()))
            .ok_or_else(|| Status::not_found("receipt"))
    }
    async fn lookup_receipt(
        &self,
        request: Request<v1::LookupReceiptRequest>,
    ) -> Result<Response<v1::Receipt>, Status> {
        let body = request.into_inner();
        let receipts = self.receipts.lock().await;
        let (digest, receipt) = receipts
            .get(&body.report_id)
            .ok_or_else(|| Status::not_found("receipt"))?;
        if digest != &body.report_digest {
            return Err(Status::already_exists("digest conflict"));
        }
        Ok(Response::new(receipt.clone()))
    }
}

fn limits() -> v1::Limits {
    v1::Limits {
        max_report_bytes: 1024 * 1024,
        max_configuration_report_bytes: 8 * 1024 * 1024,
        max_chunk_bytes: 64 * 1024,
        max_batch_reports: 1,
        max_batch_bytes: 2 * 1024 * 1024,
        max_inflight_reports: 1,
        max_inflight_bytes: 1024 * 1024,
        ..Default::default()
    }
}

async fn setup() -> TestSetup {
    setup_with_content("hostname edge\nend\n").await
}

type TestSetup = (
    db::TestDbPathGuard,
    std::path::PathBuf,
    Client,
    v1::OpenSessionResponse,
    Mock,
    tokio::task::JoinHandle<()>,
);

async fn setup_with_content(content: &str) -> TestSetup {
    let path = std::env::temp_dir().join(format!(
        "rauto-netfact-worker-{:032x}.db",
        rand::random::<u128>()
    ));
    let guard = db::override_test_db_path(path.clone());
    db::init().await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let mock = Mock::default();
    let service = mock.clone();
    let server = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(v1::ingest_service_server::IngestServiceServer::new(service))
            .serve_with_incoming(TcpListenerStream::new(listener))
            .await
            .unwrap();
    });
    let config = Sink {
        id: "primary".into(),
        endpoint: endpoint.clone(),
        space_id: "east".into(),
        auth: Some(crate::domain::netfact::Authentication::None {
            agent_id: "agent".into(),
        }),
        ca_file: None,
        server_name: None,
        allow_insecure: true,
        create_space: false,
        enabled: true,
        max_pending_reports: 100,
        max_pending_bytes: 16 * 1024 * 1024,
    };
    let binding = crate::domain::netfact::Binding {
        timer_id: None,
        sink_id: "primary".into(),
        connection_name: "edge".into(),
        device_id: "device".into(),
        connection_id: "connection".into(),
        format: "cisco-ios-running-config".into(),
        kind: "running".into(),
        enabled: true,
    };
    store::apply_test_fixture(&TestFixture {
        sinks: vec![config],
        bindings: vec![binding.clone()],
    })
    .await
    .unwrap();
    let session = v1::OpenSessionResponse {
        agent_id: "agent".into(),
        session_id: "session".into(),
        grants: vec![v1::SourceGrant {
            device_id: binding.device_id.clone(),
            connection_id: binding.connection_id.clone(),
            profile: "cisco_ios".into(),
            epoch: 1,
            ..Default::default()
        }],
        schema_set_id: "schema".into(),
        limits: Some(limits()),
        space_id: "east".into(),
        ..Default::default()
    };
    store::save_session(
        "primary",
        &store::sink("primary").await.unwrap().registration_id,
        "agent",
        "session",
        &session.encode_to_vec(),
    )
    .await
    .unwrap();
    let routes = store::prepare_capture("edge", "running").await.unwrap();
    device_config_store::save_snapshot_with_delivery(
        NewDeviceConfigSnapshot {
            schedule_run_id: None,
            connection_name: "edge",
            host: "192.0.2.1",
            profile: "cisco_ios",
            kind: "running",
            command: "show running-config",
            source: "manual",
            task_id: None,
            fetched_at_ms: chrono::Utc::now().timestamp_millis(),
            content,
            sha256: "hash",
        },
        &routes,
    )
    .await
    .unwrap();
    let client = Client::connect(
        ConnectOptions {
            endpoint,
            ca_pem: None,
            server_name: None,
            allow_insecure: true,
            connect_timeout: Duration::from_secs(1),
            request_timeout: Duration::from_secs(1),
        },
        "test-netfact-worker-token",
        "east",
    )
    .await
    .unwrap();
    (guard, path, client, session, mock, server)
}

async fn cleanup(
    guard: db::TestDbPathGuard,
    path: std::path::PathBuf,
    server: tokio::task::JoinHandle<()>,
) {
    server.abort();
    let _ = server.await;
    db::close_test_db(&path).await;
    drop(guard);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn corrupt_local_rows_are_retained_without_stalling_other_devices() {
    let (guard, path, client, session, mock, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client, session));
    let mut stream = None;
    sqlx::query("UPDATE netfact_outbox SET id=10")
        .execute(db::pool())
        .await
        .unwrap();
    sqlx::query(r#"INSERT INTO netfact_outbox
        (id,sink_id,device_id,snapshot_id,capture_json,source_session_id,status,accounted_bytes,
         created_at_ms,updated_at_ms,report_id,report_bytes,report_digest)
        VALUES (1,'primary','other','bad-json','{','session','captured',1,1,1,NULL,NULL,NULL),
               (2,'primary','other','bad-digest',NULL,'session','ready',1,1,1,'broken',X'FF','invalid'),
               (3,'primary','other','bad-protobuf',NULL,'session','ready',1,1,1,'invalid',X'FF',?)"#)
        .bind(netfact_protocol::report_digest(&[0xff])).execute(db::pool()).await.unwrap();
    for _ in 0..3 {
        cycle(&record, &mut connection, &mut stream).await.unwrap();
    }
    let rows = store::list_deliveries(None, 4).await.unwrap();
    assert_eq!(rows[0].state, DeliveryState::Published);
    assert_eq!(mock.reports.lock().await.len(), 1);
    let blocked = delivery::list(Some("primary"), 10, true).await.unwrap();
    assert_eq!(
        blocked
            .iter()
            .map(|row| row.reason.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("LOCAL_REPORT_INVALID_ENCODING"),
            Some("LOCAL_REPORT_DIGEST_MISMATCH"),
            Some("LOCAL_CAPTURE_CORRUPTED")
        ]
    );
    let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM netfact_outbox WHERE status='blocked' AND (capture_json='{' OR report_bytes=X'FF')")
        .fetch_one(db::pool()).await.unwrap();
    assert_eq!(retained, 3);
    delivery::discard("primary", 1, "replaced capture")
        .await
        .unwrap();
    assert_eq!(store::statuses().await.unwrap()[0].pending_reports, 2);
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn corrupt_metadata_is_visible_and_discardable_without_stalling_the_worker() {
    let (guard, path, client, session, mock, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client, session));
    let mut stream = None;
    sqlx::query("INSERT INTO netfact_outbox (id,sink_id,device_id,snapshot_id,source_session_id,status,accounted_bytes,created_at_ms,updated_at_ms,attempts,state_seq,capture_json)
        VALUES (-2,'primary','bad','attempts','session','captured',1,'invalid',1,'malformed',NULL,'{}'),
               (-1,'primary','bad','sequence','session','captured',1,'invalid',1,0,'invalid','{}')")
        .execute(db::pool()).await.unwrap();
    let visible = delivery::list(None, 10, false).await.unwrap();
    assert_eq!(visible.len(), 3);
    assert_eq!(
        visible[2].reason.as_deref(),
        Some("LOCAL_METADATA_CORRUPTED")
    );
    for _ in 0..3 {
        cycle(&record, &mut connection, &mut stream).await.unwrap();
    }
    assert_eq!(mock.reports.lock().await.len(), 1);
    let blocked = delivery::list(None, 10, true).await.unwrap();
    assert_eq!(blocked.len(), 2);
    let status = store::statuses().await.unwrap().remove(0);
    assert_eq!(status.pending_reports, 2);
    assert_eq!(status.oldest_pending_at_ms, None);
    for row in blocked {
        assert_eq!(row.reason.as_deref(), Some("LOCAL_METADATA_CORRUPTED"));
        let discarded = delivery::discard("primary", row.id, "replaced")
            .await
            .unwrap();
        assert_eq!(discarded.state, DeliveryState::Rejected);
        assert_eq!(discarded.reason.as_deref(), Some("OPERATOR_DISCARDED"));
    }
    assert_eq!(store::statuses().await.unwrap()[0].pending_reports, 0);
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_or_mismatched_receipt_defers_only_its_row_and_recovers_without_resending() {
    let (guard, path, client, session, mock, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client, session));
    let mut stream = None;
    sqlx::query("INSERT INTO netfact_outbox (id,sink_id,device_id,snapshot_id,source_session_id,status,accounted_bytes,created_at_ms,updated_at_ms,report_id,receipt_id)
        VALUES (0,'primary','other','earlier','session','accepted',0,1,1,'earlier','ack')")
        .execute(db::pool()).await.unwrap();
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    let later = store::pending("primary").await.unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].delivery.state, DeliveryState::Ready);
    let mut receipt = v1::Receipt {
        acceptance: Some(v1::Ack {
            report_id: "wrong".into(),
            receipt_id: "ack".into(),
            durability: "local_synced".into(),
            ..Default::default()
        }),
        state: v1::ReceiptState::Published as i32,
        state_seq: Some(3),
        ..Default::default()
    };
    for (reason, delay) in [("RECEIPT_NOT_FOUND", 1000), ("RECEIPT_MISMATCH", 2000)] {
        let row: (String, String, i64) = sqlx::query_as(
            "SELECT status, reason, retry_at_ms-updated_at_ms FROM netfact_outbox WHERE id=0",
        )
        .fetch_one(db::pool())
        .await
        .unwrap();
        assert_eq!(row, ("accepted".into(), reason.into(), delay));
        sqlx::query("UPDATE netfact_outbox SET retry_at_ms=?,updated_at_ms=0 WHERE id=0")
            .bind(delay)
            .execute(db::pool())
            .await
            .unwrap();
        mock.receipts
            .lock()
            .await
            .insert("earlier".into(), (String::new(), receipt.clone()));
        cycle(&record, &mut connection, &mut stream).await.unwrap();
        receipt.acceptance.as_mut().unwrap().report_id = "earlier".into();
    }
    let rows = store::list_deliveries(None, 10).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.state == DeliveryState::Published && row.reason.is_none())
    );
    assert_eq!(mock.reports.lock().await.len(), 1);
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_ack_retries_identical_bytes_and_receipt_then_tracks_publication() {
    let (guard, path, client, session, mock, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client.clone(), session.clone()));
    let mut stream = None;
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    mock.lose_ack.store(true, Ordering::SeqCst);
    assert!(cycle(&record, &mut connection, &mut stream).await.is_err());
    let frozen = store::pending("primary").await.unwrap().remove(0);
    assert_eq!(frozen.delivery.state, DeliveryState::Ready);
    assert!(frozen.bytes.is_some());
    stream = None;
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    let after = store::pending("primary").await.unwrap().remove(0);
    assert_eq!(after.delivery.state, DeliveryState::Accepted);
    assert!(after.bytes.is_none());
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    assert_eq!(
        store::list_deliveries(None, 1).await.unwrap()[0].state,
        DeliveryState::Published
    );
    let reports = mock.reports.lock().await;
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0], reports[1]);
    drop(reports);
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn new_session_resolves_lost_ack_without_reencoding() {
    let (guard, path, client, session, mock, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client.clone(), session.clone()));
    let mut stream = None;
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    mock.lose_ack.store(true, Ordering::SeqCst);
    assert!(cycle(&record, &mut connection, &mut stream).await.is_err());
    let mut new_session = session;
    new_session.session_id = "new-session".into();
    let pending = store::pending("primary").await.unwrap().remove(0);
    deliver(&client, &new_session, &mut None, pending)
        .await
        .unwrap();
    assert_eq!(
        store::list_deliveries(None, 1).await.unwrap()[0].state,
        DeliveryState::Published
    );
    assert_eq!(mock.reports.lock().await.len(), 1);
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_old_report_is_retained_for_explicit_recovery() {
    let (guard, path, client, session, _, server) = setup().await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client.clone(), session.clone()));
    cycle(&record, &mut connection, &mut None).await.unwrap();
    let original = store::pending("primary").await.unwrap().remove(0);
    let bytes = original.bytes.clone();
    let id = original.delivery.id;
    let mut new_session = session;
    new_session.session_id = "new-session".into();
    deliver(&client, &new_session, &mut None, original)
        .await
        .unwrap();
    let blocked = store::list_deliveries(None, 1).await.unwrap().remove(0);
    assert_eq!(blocked.state, DeliveryState::Blocked);
    assert_eq!(blocked.reason.as_deref(), Some("NEED_BASELINE"));
    assert!(delivery::retry("other", id).await.is_err());
    assert!(delivery::discard("primary", id, "  ").await.is_err());
    assert_eq!(
        delivery::list(Some("primary"), 1, true)
            .await
            .unwrap()
            .len(),
        1
    );
    delivery::retry("primary", id).await.unwrap();
    assert!(delivery::retry("primary", id).await.is_err());
    let retried = store::pending("primary").await.unwrap().remove(0);
    assert_eq!(retried.bytes, bytes);
    deliver(&client, &new_session, &mut None, retried)
        .await
        .unwrap();
    delivery::discard("primary", id, "replaced baseline")
        .await
        .unwrap();
    assert!(delivery::discard("primary", id, "duplicate").await.is_err());
    let audit: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT action,operator_reason FROM netfact_delivery_recoveries ORDER BY id",
    )
    .fetch_all(db::pool())
    .await
    .unwrap();
    assert_eq!(
        audit,
        vec![
            ("retry".into(), None),
            ("discard".into(), Some("replaced baseline".into()))
        ]
    );
    assert_eq!(store::statuses().await.unwrap()[0].pending_bytes, 0);
    assert_eq!(
        store::list_deliveries(None, 1).await.unwrap()[0]
            .reason
            .as_deref(),
        Some("OPERATOR_DISCARDED")
    );
    cleanup(guard, path, server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn large_configuration_is_chunked_without_changing_frozen_evidence() {
    let content = (0..800)
        .map(|i| {
            format!(
                "interface Loopback{i}\n description {}\n!\n",
                "x".repeat(2048)
            )
        })
        .collect::<String>();
    let (guard, path, client, session, mock, server) = setup_with_content(&content).await;
    let record = store::sink("primary").await.unwrap();
    let mut connection = Some((record.config.clone(), client, session));
    let mut stream = None;
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    let frozen = store::pending("primary").await.unwrap().remove(0);
    let bytes = frozen.bytes.unwrap();
    assert!(bytes.len() > limits().max_report_bytes as usize);
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    assert!(mock.chunks.load(Ordering::SeqCst) > 1);
    assert_eq!(mock.reports.lock().await.as_slice(), &[bytes]);
    cycle(&record, &mut connection, &mut stream).await.unwrap();
    assert_eq!(
        store::list_deliveries(None, 1).await.unwrap()[0].state,
        DeliveryState::Published
    );
    drop(stream);
    cleanup(guard, path, server).await;
}
