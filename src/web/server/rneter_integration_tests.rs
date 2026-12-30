use super::build_local_app;
use crate::application::options::ConnectionDefaults;
use crate::config::connection_store::{SavedConnection, save_connection};
use crate::config::device_credential_store::{DeviceCredentialInput, create_credential};
use crate::config::ssh_security::SshSecurityProfile;
use crate::db;
use crate::infrastructure::db::device_config_store;
use crate::web::state::AppState;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use rneter::testkit::{
    DEFAULT_ENABLE_PASSWORD, DEFAULT_PASSWORD, DEFAULT_USERNAME, DevicePersona, FakeSshDevice,
    FaultInjection,
};
use serde_json::{Value, json};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

static TEST_ROOT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn is_execution_endpoint(path: &str) -> bool {
    matches!(
        path,
        "/api/exec"
            | "/api/exec/async"
            | "/api/exec/batch-execute"
            | "/api/template/execute"
            | "/api/template/execute/async"
            | "/api/interactive/execute"
            | "/api/interactive/batch-execute"
            | "/api/show/execute"
            | "/api/show/batch-execute"
            | "/api/config/fetch"
            | "/api/config/batch-fetch"
            | "/api/upload"
            | "/api/tx/workflow"
            | "/api/tx/workflow/async"
            | "/api/orchestrate"
            | "/api/orchestrate/async"
    )
}

struct TestRoot {
    path: PathBuf,
}

impl TestRoot {
    fn new() -> Self {
        let sequence = TEST_ROOT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rauto-rneter-http-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create rneter HTTP test root");
        Self { path }
    }

    fn db_path(&self) -> PathBuf {
        self.path.join("rauto.db")
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            if std::thread::panicking() {
                eprintln!(
                    "failed to remove rneter HTTP test root {}: {error}",
                    self.path.display()
                );
            } else {
                panic!(
                    "failed to remove rneter HTTP test root {}: {error}",
                    self.path.display()
                );
            }
        }
    }
}

struct TestDevice {
    connection_name: String,
    handle: FakeSshDevice,
}

struct RouteTestContext {
    app: Router,
    state: std::sync::Arc<AppState>,
    credential_id: String,
}

impl RouteTestContext {
    async fn new() -> anyhow::Result<Self> {
        db::init().await?;
        let credential = db::device_credential_store::create(&DeviceCredentialInput {
            name: "rneter-http-test".to_string(),
            username: DEFAULT_USERNAME.to_string(),
            password: Some(DEFAULT_PASSWORD.to_string()),
            enable_password: Some(DEFAULT_ENABLE_PASSWORD.to_string()),
            enable_enabled: true,
            ..Default::default()
        })
        .await?;
        let state = AppState::new(defaults());
        Ok(Self {
            app: build_local_app(state.clone()),
            state,
            credential_id: credential.meta.id,
        })
    }

    #[cfg(feature = "agent")]
    fn enable_agent(&mut self) {
        use crate::agent::{config::AgentConfig, registration::AgentRegistrar};
        let sink = serde_json::from_value(json!({
            "id":"fixture", "endpoint":"http://127.0.0.1:1", "space_id":"fixture",
            "auth":{"mode":"none", "agent_id":"fixture"}
        }))
        .unwrap();
        let registrar = AgentRegistrar::new(AgentConfig::new(sink, 30, 0).unwrap());
        self.state = AppState::managed(defaults(), std::sync::Arc::new(registrar), None);
        self.app = super::build_managed_app(self.state.clone());
    }

    async fn spawn_cisco(&self, connection_name: &str, faults: FaultInjection) -> TestDevice {
        let persona = DevicePersona::builtin("cisco_ios")
            .expect("load cisco_ios test persona")
            .with_faults(faults);
        self.spawn_cisco_with(connection_name, persona, Vec::new(), Vec::new())
            .await
    }

    async fn spawn_cisco_with(
        &self,
        connection_name: &str,
        persona: DevicePersona,
        labels: Vec<&str>,
        groups: Vec<&str>,
    ) -> TestDevice {
        self.spawn_with_profile(connection_name, "cisco_ios", persona, labels, groups)
            .await
    }

    async fn spawn_with_profile(
        &self,
        connection_name: &str,
        profile: &str,
        persona: DevicePersona,
        labels: Vec<&str>,
        groups: Vec<&str>,
    ) -> TestDevice {
        let handle = FakeSshDevice::spawn(persona)
            .await
            .expect("spawn virtual device");
        let connection = handle
            .connection_request()
            .expect("build virtual device connection request");
        db::connection_store::store_connection(
            connection_name,
            SavedConnection {
                host: Some(connection.addr),
                credential_id: Some(self.credential_id.clone()),
                port: Some(connection.port),
                connect_timeout_secs: Some(10),
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: Some(SshSecurityProfile::TestNoCheck),
                linux_shell_flavor: None,
                output_encoding: Default::default(),
                device_profile: Some(profile.to_string()),
                enabled: true,
                labels: labels.into_iter().map(str::to_string).collect(),
                vars: json!({}),
                groups: groups.into_iter().map(str::to_string).collect(),
            },
        )
        .await
        .expect("save virtual device connection");
        TestDevice {
            connection_name: connection_name.to_string(),
            handle,
        }
    }

    async fn post_json(&self, path: &str, body: Value) -> TestResponse {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .expect("build HTTP integration request"),
            )
            .await
            .expect("route should return a response");
        let status = response.status();
        // Configuration fetch returns the full configuration and session transcript.
        let maximum = if path == "/api/config/fetch" {
            8 * 1024 * 1024
        } else {
            1024 * 1024
        };
        let bytes = to_bytes(response.into_body(), maximum)
            .await
            .expect("read HTTP integration response body");
        let envelope: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "parse JSON response from {path}: {error}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        });
        let execution_endpoint = is_execution_endpoint(path);
        let body = if execution_endpoint && status.is_success() {
            let mut data = envelope.get("data").cloned().unwrap_or(Value::Null);
            if let (Value::Object(data), Some(summary)) =
                (&mut data, envelope.get("result_summary"))
            {
                data.insert("result_summary".to_string(), summary.clone());
            }
            data
        } else {
            envelope.clone()
        };
        TestResponse {
            endpoint: path.to_string(),
            status,
            body,
            envelope,
            execution_endpoint,
        }
    }

    async fn get_json(&self, path: &str) -> TestResponse {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(path)
                    .body(Body::empty())
                    .expect("build HTTP integration request"),
            )
            .await
            .expect("route should return a response");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("read HTTP integration response body");
        let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "parse JSON response from {path}: {error}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        });
        TestResponse {
            endpoint: path.to_string(),
            status,
            envelope: body.clone(),
            body,
            execution_endpoint: false,
        }
    }
}

struct TestResponse {
    endpoint: String,
    status: StatusCode,
    body: Value,
    envelope: Value,
    execution_endpoint: bool,
}

impl TestResponse {
    fn assert_ok(&self) -> &Value {
        assert!(
            self.status.is_success(),
            "{} returned {}: {}",
            self.endpoint,
            self.status,
            self.body
        );
        if self.execution_endpoint {
            assert_eq!(
                self.envelope.as_object().map(|object| object.len()),
                Some(4),
                "{} should return exactly the unified execution envelope: {}",
                self.endpoint,
                self.envelope
            );
            assert!(self.envelope["success"].is_boolean());
            assert!(self.envelope.get("error").is_some());
            assert!(self.envelope["result_summary"].is_object());
            assert!(self.envelope["data"].is_object());
            assert!(self.envelope["data"].get("result_summary").is_none());
            assert_eq!(
                self.envelope["success"], self.envelope["result_summary"]["success"],
                "{} envelope and summary outcomes should agree",
                self.endpoint
            );
            if self.envelope["success"] == json!(true) {
                assert!(self.envelope["error"].is_null());
            } else {
                assert!(self.envelope["error"]["code"].is_string());
                assert!(self.envelope["error"]["message"].is_string());
            }
        }
        &self.body
    }
}

fn defaults() -> ConnectionDefaults {
    ConnectionDefaults {
        engine: crate::Engine::default(),
        host: None,
        port: None,
        ssh_security: None,
        linux_shell_flavor: None,
        device_profile: None,
        force_autodetect: false,
        session_retries: 0,
        retry_initial_backoff_ms: 200,
        retry_max_backoff_ms: 2000,
        retry_authentication_errors: false,
        connection: None,
        credential: None,
        save_connection: None,
    }
}

fn run_route_test<F, Fut>(test: F)
where
    F: FnOnce(RouteTestContext) -> Fut,
    Fut: Future<Output = ()>,
{
    let root = TestRoot::new();
    let db_path = root.db_path();
    let worker_db_path = db_path.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .on_thread_start(move || {
            db::set_test_db_path_for_current_thread(worker_db_path.clone());
        })
        .build()
        .expect("build rneter HTTP test runtime");
    let _db_guard = db::override_test_db_path(db_path.clone());

    let test_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async move {
            test(
                RouteTestContext::new()
                    .await
                    .expect("initialize route test"),
            )
            .await;
        });
    }));

    runtime.block_on(db::close_test_db(&db_path));
    drop(runtime);
    drop(root);
    if let Err(payload) = test_result {
        std::panic::resume_unwind(payload);
    }
}

#[tokio::test]
async fn single_thread_execution_recovers_credentials_and_checks_rendered_commands()
-> anyhow::Result<()> {
    use db::keyring_store::{mock_entry, mock_locked_keyring, with_test_keyring};
    use keyring_core::mock::Cred;

    let root = TestRoot::new();
    let path = root.db_path();
    let _guard = db::override_test_db_path(path.clone());
    let entry = mock_entry();
    let context = with_test_keyring(entry.clone(), RouteTestContext::new()).await?;
    let device = context
        .spawn_cisco_with(
            "edge",
            DevicePersona::builtin("cisco_ios")?,
            vec!["clock"],
            vec![],
        )
        .await;
    let connection = json!({"connection_name":"edge"});
    let direct = json!({"connection":connection,"command":"show clock"});
    entry
        .as_any()
        .downcast_ref::<Cred>()
        .unwrap()
        .set_error(mock_locked_keyring());
    let denied = with_test_keyring(
        entry.clone(),
        context.post_json("/api/exec", direct.clone()),
    )
    .await;
    assert_eq!(denied.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(denied.body.to_string().contains("restore access"));
    assert!(!denied.body.to_string().contains(DEFAULT_PASSWORD));
    assert_eq!(command_attempts(&device.handle, "show clock"), 0);

    with_test_keyring(entry, async {
        let response = context.post_json("/api/exec", direct.clone()).await;
        assert_success_summary(response.assert_ok());
        assert_eq!(command_attempts(&device.handle, "show clock"), 1);
        let source = "{% if connection.saved.labels[0] == 'clock' and edge.port == vars.peer_port %}show clock{% endif %}";
        db::content_store::Content::Command.upsert("clock", source).await?;
        let template = json!({"connection":connection,"template":"clock","vars":{"peer":"edge","peer_port":"peer.port"}});
        db::command_blacklist::add_pattern("show cl*").await?;
        let blocked = context.post_json("/api/template/execute", template.clone()).await;
        assert_eq!(blocked.status, StatusCode::BAD_REQUEST);
        assert!(blocked.body.to_string().contains("blocked by blacklist"));
        assert_eq!(command_attempts(&device.handle, "show clock"), 1);
        assert!(db::command_blacklist::delete_pattern("show cl*").await?);
        let response = context.post_json("/api/template/execute", template).await;
        assert_success_summary(response.assert_ok());
        assert_eq!(response.body["rendered_commands"], "show clock");
        assert_eq!(command_attempts(&device.handle, "show clock"), 2);
        sqlx::query("DROP TABLE blacklist_patterns").execute(db::pool()).await?;
        let failed = context.post_json("/api/exec", direct).await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!failed.body.to_string().contains("blacklist_patterns"));
        assert_eq!(command_attempts(&device.handle, "show clock"), 2);
        let operations = sqlx::query_scalar::<_, String>("SELECT operation FROM history_entries WHERE connection_name = 'edge' AND record_jsonl <> '' ORDER BY operation").fetch_all(db::pool()).await?;
        assert_eq!(operations, ["exec", "template_execute"]);
        Ok::<_, anyhow::Error>(())
    }).await?;
    db::close_test_db(&path).await;
    Ok(())
}

fn multiline_interactive() -> &'static str {
    r#"name = "http-test-interactive"
mode = "Enable"

command = "show clock\nshow inventory\nshow interfaces"
multiline_mode = "split_lines"
"#
}

#[cfg(feature = "agent")]
#[test]
fn grpc_credential_updates_report_references_and_reject_bound_deletion() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::{
        DeleteCredentialRequest, DeviceCredential, UpsertCredentialRequest,
    };
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        sqlx::query("INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms) VALUES ('edge',?,1,1)")
            .bind(&context.credential_id).execute(db::pool()).await.unwrap();
        let request = UpsertCredentialRequest {
            id: context.credential_id.clone(),
            name: "ops".into(),
            username: "operator".into(),
            password: Some("fixture-login".into()),
            ..Default::default()
        };
        let bytes = dispatch_control(
            context.state.clone(),
            "UpsertCredential",
            &request.encode_to_vec(),
        )
        .await
        .unwrap();
        let result = DeviceCredential::decode(bytes.as_slice()).unwrap();
        assert_eq!(result.connection_count, 1);
        assert_eq!(result.referencing_connections, ["edge"]);
        assert!(result.has_password);
        let route = format!("/api/credentials/{}", context.credential_id);
        let detail = context.get_json(&route).await;
        assert_eq!(detail.assert_ok()["name"], result.name);
        assert!(!detail.assert_ok().to_string().contains("fixture-login"));
        let delete = DeleteCredentialRequest {
            id: context.credential_id.clone(),
        };
        let error = dispatch_control(
            context.state.clone(),
            "DeleteCredential",
            &delete.encode_to_vec(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), tonic::Code::AlreadyExists);
        assert_eq!(
            context.get_json(&route).await.assert_ok(),
            detail.assert_ok()
        );
    });
}

#[cfg(feature = "agent")]
#[test]
fn grpc_connection_writes_reject_truncated_ports_and_return_normalized_data() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::{
        ConnectionRef, UpsertConnectionRequest, UpsertConnectionResponse,
    };
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let upsert = async |port: u32| {
            let request = UpsertConnectionRequest {
                name: "edge".into(),
                connection: Some(ConnectionRef {
                    credential_id: context.credential_id.clone(),
                    port: Some(port),
                    groups: vec!["west".into(), "east".into(), "west".into()],
                    ..Default::default()
                }),
            };
            dispatch_control(
                context.state.clone(),
                "UpsertConnection",
                &request.encode_to_vec(),
            )
            .await
        };
        for port in [0, 65536, 65558, u32::MAX] {
            assert_eq!(
                upsert(port).await.unwrap_err().code(),
                tonic::Code::InvalidArgument
            );
        }
        assert_eq!(
            context.get_json("/api/connections").await.assert_ok(),
            &json!([])
        );
        let bytes = upsert(65535).await.unwrap();
        let response = UpsertConnectionResponse::decode(bytes.as_slice()).unwrap();
        let connection = response.connection.unwrap();
        assert_eq!(connection.port, Some(65535));
        assert_eq!(connection.groups, ["east", "west"]);
        let http = context.get_json("/api/connections/edge").await;
        assert_eq!(
            http.assert_ok()["connection"]["groups"],
            json!(connection.groups)
        );
    });
}

#[cfg(feature = "agent")]
#[test]
fn agent_connections_labels_and_probes_agree_across_http_and_grpc() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::{
        ListConnectionsRequest, ListConnectionsResponse, ProbeDevicesRequest, ProbeDevicesResponse,
        UpsertInventoryLabelRequest,
    };
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        sqlx::query(
            "INSERT INTO connections(name,host,port,credential_id,created_at_ms,updated_at_ms)
             VALUES ('edge','127.0.0.1',?,?,1,1), ('empty',NULL,NULL,NULL,1,1)",
        )
        .bind(i64::from(listener.local_addr().unwrap().port()))
        .bind(&context.credential_id)
        .execute(db::pool())
        .await
        .unwrap();
        let bytes = dispatch_control(
            context.state.clone(),
            "ListConnections",
            &ListConnectionsRequest {}.encode_to_vec(),
        )
        .await
        .unwrap();
        let grpc = ListConnectionsResponse::decode(bytes.as_slice()).unwrap();
        let http = context.get_json("/api/connections").await;
        let items = http.assert_ok().as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(grpc.connections.len(), items.len());
        for (connection, item) in grpc.connections.iter().zip(items) {
            assert_eq!(item["name"], connection.name);
            assert_eq!(item["has_password"], connection.has_password);
            assert_eq!(item["has_enable_password"], connection.has_enable_password);
            assert_eq!(item["credential_required"], connection.credential_required);
        }
        assert_eq!(grpc.connections[0].credential_name, "rneter-http-test");
        assert!(grpc.connections[1].credential_required);
        dispatch_control(
            context.state.clone(),
            "UpsertInventoryLabel",
            &UpsertInventoryLabelRequest {
                name: "lab".into(),
                hosts: vec!["edge.toml".into(), "edge".into()],
            }
            .encode_to_vec(),
        )
        .await
        .unwrap();
        let label = context.get_json("/api/inventory/labels/lab").await;
        assert_eq!(label.assert_ok()["hosts"], json!(["edge"]));

        let request = ProbeDevicesRequest {
            connections: ["missing", "edge", "empty", "edge.toml"]
                .map(String::from)
                .to_vec(),
            timeout_secs: 1,
        };
        let http = context
            .post_json(
                "/api/devices/probe",
                json!({"connections":request.connections}),
            )
            .await;
        let bytes = dispatch_control(
            context.state.clone(),
            "ProbeDevices",
            &request.encode_to_vec(),
        )
        .await
        .unwrap();
        let grpc = ProbeDevicesResponse::decode(bytes.as_slice()).unwrap();
        let http = http.assert_ok();
        assert_eq!(grpc.reachable_count, 2);
        assert_eq!(http["reachable_count"], grpc.reachable_count);
        assert_eq!(grpc.results.len(), 4);
        assert_eq!(
            http["results"].as_array().unwrap().len(),
            grpc.results.len()
        );
        for (index, result) in grpc.results.iter().enumerate() {
            let item = &http["results"][index];
            assert_eq!(item["name"], result.name);
            assert_eq!(item["reachable"], result.reachable);
            assert_eq!(item["port"], result.port);
        }
    });
}

#[cfg(feature = "agent")]
#[test]
fn concurrent_grpc_interactive_upserts_return_their_own_normalized_templates() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::{
        InteractiveTemplateDetail, UpsertInteractiveTemplateRequest,
    };
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let upsert = async |command: &str| {
            let request = UpsertInteractiveTemplateRequest {
                name: "lab.toml".into(),
                content: multiline_interactive().replace("show clock", command),
            };
            let bytes = dispatch_control(
                context.state.clone(),
                "UpsertInteractiveTemplate",
                &request.encode_to_vec(),
            )
            .await
            .unwrap();
            let detail = InteractiveTemplateDetail::decode(bytes.as_slice()).unwrap();
            assert_eq!(detail.name, "lab");
            assert!(detail.content.contains(command));
            detail.content
        };
        let (first, second) = tokio::join!(upsert("show clock"), upsert("show version"));
        let stored = context.get_json("/api/interactive-templates/lab").await;
        let content = &stored.assert_ok()["content"];
        assert!(*content == first || *content == second);
        let list = context.get_json("/api/interactive-templates").await;
        assert_eq!(list.assert_ok().as_array().unwrap().len(), 1);
    });
}

#[cfg(feature = "agent")]
#[test]
fn agent_tasks_reserve_ids_before_execution_across_http_and_grpc() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::{
        AcceptedTaskResponse, ExecuteCommandRequest, ExecuteTemplateRequest,
        GetTaskRunDetailRequest, JsonResponse, ListTaskRunsRequest,
    };
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let device = context
            .spawn_cisco("agent-edge", FaultInjection::new())
            .await;
        let body = json!({"command":"show clock", "connection":{"connection_name":"agent-edge"}, "task_id":" shared "});
        let mut attempts = tokio::task::JoinSet::new();
        let context = std::sync::Arc::new(context);
        for _ in 0..8 {
            let context = context.clone();
            let body = body.clone();
            attempts.spawn(async move { context.post_json("/api/exec/async", body).await });
        }
        let mut accepted = 0;
        while let Some(response) = attempts.join_next().await {
            let response = response.unwrap();
            if response.status == StatusCode::ACCEPTED {
                accepted += 1;
                assert_eq!(response.body["task_id"], "shared");
                assert_eq!(response.body["status"], "queued");
            } else {
                assert_eq!(response.status, StatusCode::CONFLICT);
            }
        }
        assert_eq!(accepted, 1);
        let command = ExecuteCommandRequest {
            task_id: "shared".into(),
            command: "show clock".into(),
            ..Default::default()
        };
        let duplicate = dispatch_control(
            context.state.clone(),
            "ExecuteCommandAsync",
            &command.encode_to_vec(),
        )
        .await
        .unwrap_err();
        assert_eq!(duplicate.code(), tonic::Code::AlreadyExists);
        assert_eq!(
            context.post_json("/api/exec", body).await.status,
            StatusCode::CONFLICT
        );
        let template = ExecuteTemplateRequest {
            task_id: "grpc".into(),
            template: "missing".into(),
            dry_run: true,
            ..Default::default()
        };
        let receipt = dispatch_control(
            context.state.clone(),
            "ExecuteTemplateAsync",
            &template.encode_to_vec(),
        )
        .await
        .unwrap();
        let receipt = AcceptedTaskResponse::decode(receipt.as_slice()).unwrap();
        assert!(receipt.accepted);
        assert_eq!(receipt.task_id, "grpc");
        assert_eq!(receipt.operation, "template_execute");
        context.state.agent_tasks().drain().await;
        assert_eq!(command_attempts(&device.handle, "show clock"), 1);
        let task = context.get_json("/api/tasks/shared").await;
        assert_eq!(task.assert_ok()["status"], "success");
        let list = context
            .get_json("/api/tasks?operation=exec&status=success")
            .await;
        assert_eq!(list.assert_ok().as_array().unwrap().len(), 1);
        assert_eq!(list.body[0]["task_id"], "shared");
        assert!(list.body[0].get("result").is_none());
        for (method, request, expected) in [
            (
                "GetTaskRunDetail",
                GetTaskRunDetailRequest {
                    task_id: "shared".into(),
                }
                .encode_to_vec(),
                &task.body,
            ),
            (
                "ListTaskRuns",
                ListTaskRunsRequest {
                    operation: "exec".into(),
                    status: "success".into(),
                    ..Default::default()
                }
                .encode_to_vec(),
                &list.body,
            ),
        ] {
            let bytes = dispatch_control(context.state.clone(), method, &request)
                .await
                .unwrap();
            let response = JsonResponse::decode(bytes.as_slice()).unwrap();
            assert_eq!(
                &serde_json::from_str::<serde_json::Value>(&response.json).unwrap(),
                expected
            );
        }
        assert!(task.body["completed_at"].is_string());
        assert_eq!(task.body["source"], "agent_async");
        let events = task.body["events"].as_array().unwrap();
        assert_eq!(events.first().unwrap()["event_type"], "started");
        assert_eq!(events.last().unwrap()["event_type"], "completed");
        for (index, event) in events.iter().enumerate() {
            assert_eq!(event["seq"], index + 1);
        }
        let failure = context.get_json("/api/tasks/grpc").await;
        assert_eq!(failure.assert_ok()["status"], "failed");
        assert_eq!(
            failure.body["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|event| event["event_type"] == "failed")
                .count(),
            1
        );
        assert_eq!(context.state.running_task_count(), 0);
        context.state.defaults.engine.close_all().await.unwrap();
    });
}

#[cfg(feature = "agent")]
#[test]
fn agent_tasks_cancel_blocked_admissions_without_committing_or_starving_reads() {
    use std::time::Duration;
    use tokio::time::timeout;

    run_route_test(|mut context| async move {
        context.enable_agent();
        let lock = db::pool().begin_with("BEGIN IMMEDIATE").await.unwrap();
        let request =
            |id: &str| json!({"task_id":id,"template_content":"show clock","dry_run":true});
        for _ in 0..db::pool().options().get_max_connections() {
            for route in ["/api/template/execute/async", "/api/template/execute"] {
                let cancelled = context.post_json(route, request("disconnected"));
                assert!(timeout(Duration::from_millis(50), cancelled).await.is_err());
            }
        }
        let mut waiting =
            Box::pin(context.post_json("/api/template/execute/async", request("waiting")));
        assert!(
            timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err()
        );
        let list = timeout(Duration::from_secs(2), context.get_json("/api/tasks"))
            .await
            .unwrap();
        assert_eq!(list.assert_ok(), &json!([]));
        context.state.begin_shutdown();
        let rejected = timeout(Duration::from_secs(2), waiting).await.unwrap();
        assert_eq!(rejected.status, StatusCode::SERVICE_UNAVAILABLE);
        timeout(Duration::from_secs(2), context.state.agent_tasks().drain())
            .await
            .unwrap();
        lock.rollback().await.unwrap();
        let barrier = db::pool().begin_with("BEGIN IMMEDIATE").await.unwrap();
        barrier.rollback().await.unwrap();
        assert_eq!(context.state.running_task_count(), 0);
        assert_eq!(context.get_json("/api/tasks").await.assert_ok(), &json!([]));
    });
}

#[cfg(feature = "agent")]
#[test]
fn agent_tasks_cancel_waiters_and_drain_accepted_jobs_before_shutdown() {
    use netfact_protocol::control::MAX_CONTROL_INFLIGHT;
    use std::time::Duration;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let device = context.spawn_cisco("busy", FaultInjection::new()).await;
        let target = device.handle.connection_request().unwrap();
        let _lease = context
            .state
            .defaults
            .engine
            .acquire(&target.addr, target.port)
            .await;
        let body = |id: &str| {
            json!({
                "task_id":id, "command":"show clock", "connection":{"connection_name":"busy"}
            })
        };
        let context = std::sync::Arc::new(context);
        let caller = context.clone();
        let sync = tokio::spawn(async move { caller.post_json("/api/exec", body("sync")).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while db::task_store::task_event_count("sync").await.unwrap() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sync.abort();
        assert!(sync.await.is_err_and(|error| error.is_cancelled()));

        for index in 0..MAX_CONTROL_INFLIGHT {
            let response = context
                .post_json("/api/exec/async", body(&format!("wait-{index}")))
                .await;
            assert_eq!(response.status, StatusCode::ACCEPTED);
        }
        let rejected = context.post_json("/api/exec/async", body("excess")).await;
        assert_eq!(rejected.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            db::task_store::task_detail("excess")
                .await
                .unwrap()
                .is_none()
        );
        context.state.begin_shutdown();
        tokio::time::timeout(Duration::from_secs(10), context.state.agent_tasks().drain())
            .await
            .unwrap();
        assert_eq!(context.state.running_task_count(), 0);
        let tasks = db::task_store::list_task_runs(0, None, None).await.unwrap();
        assert_eq!(tasks.len(), MAX_CONTROL_INFLIGHT + 1);
        for task in tasks {
            assert_eq!(task.status, "failed");
            assert!(task.completed_at.is_some());
            let events = db::task_store::task_detail(&task.task_id)
                .await
                .unwrap()
                .unwrap()
                .events;
            assert_eq!(events.last().unwrap().event_type, "failed");
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.event_type == "failed")
                    .count(),
                1
            );
        }
        assert_eq!(command_attempts(&device.handle, "show clock"), 0);
    });
}

#[cfg(feature = "agent")]
#[test]
fn agent_tasks_reject_failed_writes_and_finish_validation_errors() {
    use crate::agent::task_grpc_server::dispatch_control;
    use netfact_protocol::agent::v1::ExecuteCommandRequest;
    use prost::Message;
    run_route_test(|mut context| async move {
        context.enable_agent();
        let device = context
            .spawn_cisco("blocked-edge", FaultInjection::new())
            .await;
        sqlx::query("CREATE TRIGGER reject_agent BEFORE INSERT ON task_runs WHEN NEW.task_id = 'blocked' BEGIN SELECT RAISE(ABORT, 'fixture detail'); END")
            .execute(db::pool()).await.unwrap();
        let rejected = context.post_json("/api/exec/async", json!({
            "task_id":"blocked", "command":"show clock", "connection":{"connection_name":"blocked-edge"}
        })).await;
        assert_eq!(rejected.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!rejected.body.to_string().contains("fixture detail"));
        let command = ExecuteCommandRequest {
            task_id: "blocked".into(),
            command: "show clock".into(),
            ..Default::default()
        };
        let rejected = dispatch_control(
            context.state.clone(),
            "ExecuteCommandAsync",
            &command.encode_to_vec(),
        )
        .await
        .unwrap_err();
        assert_eq!(rejected.code(), tonic::Code::Unavailable);
        let early = context
            .post_json(
                "/api/orchestrate/async",
                json!({"task_id":"early", "preview_commands":true, "plan":{}}),
            )
            .await;
        assert_eq!(early.status, StatusCode::ACCEPTED);
        context.state.agent_tasks().drain().await;
        let failed = db::task_store::task_detail("early")
            .await
            .unwrap()
            .unwrap()
            .run;
        assert_eq!(failed.status, "failed");
        assert!(failed.completed_at.is_some());
        assert!(failed.summary.contains("preview_commands requires dry_run"));
        assert_eq!(
            db::task_store::task_event_count("blocked").await.unwrap(),
            0
        );
        assert!(
            db::task_store::task_detail("blocked")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(command_attempts(&device.handle, "show clock"), 0);
        context.state.begin_shutdown();
        let late = context
            .post_json(
                "/api/tx/workflow/async",
                json!({"task_id":"late", "workflow":{}}),
            )
            .await;
        assert_eq!(late.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(db::task_store::task_detail("late").await.unwrap().is_none());
    });
}

#[test]
fn netfact_bindings_are_managed_by_the_rauto_api_and_use_saved_connection_metadata() {
    run_route_test(|context| async move {
        use crate::domain::netfact::{Authentication, Sink};
        use crate::infrastructure::db::netfact_store as store;
        let config = Sink {
            id: "primary".into(),
            endpoint: "http://127.0.0.1:9".into(),
            space_id: "east".into(),
            auth: Some(Authentication::None {
                agent_id: "agent".into(),
            }),
            ca_file: None,
            server_name: None,
            allow_insecure: true,
            create_space: false,
            enabled: true,
            max_pending_reports: 10000,
            max_pending_bytes: 64 * 1024 * 1024,
        };
        let worker = crate::application::netfact::start_with_sink(
            context.state.clone(),
            Some(config.clone()),
        )
        .await
        .unwrap();
        let configuration = "hostname edge\ninterface GigabitEthernet0/1\n";
        let persona = DevicePersona::builtin("cisco_ios")
            .unwrap()
            .with_canned_reply("show running-config", configuration);
        let _device = context
            .spawn_cisco_with("edge", persona, vec![], vec![])
            .await;
        let mut normalizer = crate::domain::netfact::normalization::bundled().remove(0).0;
        normalizer.id = "test.cisco-interfaces".into();
        context
            .post_json(
                "/api/netfact/normalizers",
                serde_json::to_value(&normalizer).unwrap(),
            )
            .await
            .assert_ok();
        let response = context.app.clone().oneshot(Request::builder().method("PUT")
            .uri("/api/netfact/normalizers/bindings").header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"profile":"cisco_ios", "format":"vendor-running-config", "normalizer_id":normalizer.id, "version":normalizer.version}).to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let normalizers = context.get_json("/api/netfact/normalizers").await;
        assert!(
            normalizers.assert_ok()["normalizers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == "test.cisco-interfaces")
        );
        let binding_response = context
            .post_json(
                "/api/netfact/bindings",
                json!({"sink_id":"primary", "connection_name":"edge", "device_id":"device-1", "connection_id":"connection-1", "format":"vendor-running-config"}),
            )
            .await;
        let binding = binding_response.assert_ok();
        assert_eq!(binding["profile"], "cisco_ios");
        assert_eq!(binding["command"], "show running-config");
        let record = store::sink("primary").await.unwrap();
        store::save_session(
            "primary",
            &record.registration_id,
            "agent",
            "session",
            b"session",
        )
        .await
        .unwrap();
        let response = context
            .post_json(
                "/api/config/fetch",
                json!({"kind":"running", "connection":{"connection_name":"edge"}}),
            )
            .await;
        let result = response.assert_ok();
        assert_success_summary(result);
        assert_eq!(result["netfact_deliveries"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["content"].as_str().unwrap().trim(),
            configuration.trim()
        );
        assert!(
            crate::application::netfact::start_with_sink(context.state.clone(), Some(config))
                .await
                .is_err()
        );
        assert_eq!(
            store::prepare_capture("edge", "running")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(context.get_json("/api/netfact/sinks").await.assert_ok()[0]["id"] == "primary");
        assert_eq!(
            context.get_json("/api/netfact/status").await.assert_ok()[0]["sink_id"],
            "primary"
        );
        assert_eq!(
            context
                .get_json("/api/netfact/bindings")
                .await
                .assert_ok()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        context.state.begin_shutdown();
        worker.unwrap().await.unwrap();
    });
}

#[cfg(feature = "cli")]
#[test]
fn netfact_dataset_collect_reuses_native_show_and_preserves_running_binding() {
    run_route_test(|context| async move {
        use crate::domain::netfact::{Authentication, Sink};
        use crate::infrastructure::db::netfact_store as store;
        let sink = Sink {
            id: "primary".into(),
            endpoint: "http://127.0.0.1:9".into(),
            space_id: "east".into(),
            auth: Some(Authentication::None {
                agent_id: "agent".into(),
            }),
            ca_file: None,
            server_name: None,
            allow_insecure: true,
            create_space: false,
            enabled: true,
            max_pending_reports: 100,
            max_pending_bytes: 64 * 1024 * 1024,
        };
        store::initialize_sink(&sink).await.unwrap();
        context.state.bind_netfact(Some(sink)).unwrap();
        let output = "Routing Table : Public\nDestinations : 1 Routes : 1\nDestination: 0.0.0.0/0\nProtocol: Static Process ID: 0\nPreference: 60 Cost: 0\nNextHop: 172.21.1.1 Neighbour: 0.0.0.0\nState: Active Adv Age: 1h\nRelayNextHop: 0.0.0.0 Interface: GE1/0/1\n";
        let persona = DevicePersona::builtin("huawei")
            .unwrap()
            .with_canned_reply("display ip routing-table verbose", output);
        let _device = context
            .spawn_with_profile("Huawei-69", "huawei", persona, vec![], vec![])
            .await;
        context.post_json("/api/netfact/bindings",json!({"sink_id":"primary","connection_name":"Huawei-69","format":"huawei-vrp-running-config"})).await.assert_ok();
        context.post_json("/api/netfact/bindings",json!({"sink_id":"primary","connection_name":"Huawei-69","kind":"route","format":"huawei-vrp-ipv4-routes"})).await.assert_ok();
        let record = store::sink("primary").await.unwrap();
        store::save_session(
            "primary",
            &record.registration_id,
            "agent",
            "session",
            b"session",
        )
        .await
        .unwrap();
        let collected = context
            .post_json(
                "/api/netfact/collect",
                json!({"sink_id":"primary","connection_name":"Huawei-69","kind":"route"}),
            )
            .await;
        assert_eq!(collected.assert_ok().as_array().unwrap().len(), 1);
        let pending = store::pending("primary").await.unwrap();
        let capture = pending[0].capture.as_ref().unwrap();
        assert_eq!(capture.command, "display ip routing-table verbose");
        assert!(capture.content.contains("172.21.1.1"));
        assert_eq!(
            capture
                .normalized
                .as_ref()
                .unwrap()
                .data
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap()["prefix"],
            "0.0.0.0/0"
        );
        let show=context.post_json("/api/show/execute",json!({"object":"route","no_parse":true,"connection":{"connection_name":"Huawei-69"}})).await;
        assert_eq!(
            show.assert_ok()["netfact_deliveries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let batch = context
            .post_json(
                "/api/show/batch-execute",
                json!({"object":"route","no_parse":true,"targets":["Huawei-69"]}),
            )
            .await;
        assert_eq!(
            batch.assert_ok()["results"][0]["netfact_deliveries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store::pending("primary").await.unwrap().len(), 3);
        // A timer uses the same Show command, normalization and durable queue.
        let timer = context
            .post_json(
                "/api/timers",
                json!({"name":"routes-minute","cron_expression":"* * * * *","timezone":"UTC"}),
            )
            .await;
        let timer_id = timer.assert_ok()["id"].as_str().unwrap();
        context.post_json("/api/netfact/bindings",json!({"sink_id":"primary","connection_name":"Huawei-69","kind":"route","format":"huawei-vrp-ipv4-routes","timer_id":timer_id})).await.assert_ok();
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query("UPDATE schedules SET next_run_at_ms=? WHERE timer_id=?")
            .bind(now - 1000)
            .bind(timer_id)
            .execute(crate::infrastructure::db::pool())
            .await
            .unwrap();
        use crate::infrastructure::db::schedule_store;
        assert_eq!(schedule_store::enqueue_due_runs(now, 10).await.unwrap(), 1);
        assert_eq!(schedule_store::enqueue_due_runs(now, 10).await.unwrap(), 0);
        let runs = schedule_store::claim_pending_runs("timer-worker", now, 10)
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
        let resumed = schedule_store::claim_pending_runs("restarted", now + 86_400_000, 10)
            .await
            .unwrap();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].run.id, runs[0].run.id);
        crate::scheduler::execute_claimed_run(context.state.clone(), &resumed[0])
            .await
            .unwrap();
        let first = store::scheduled_delivery(&runs[0].run.id, "Huawei-69", "route", "primary")
            .await
            .unwrap()
            .unwrap();
        let recovered = schedule_store::claim_pending_runs("next-worker", now + 172_800_000, 10)
            .await
            .unwrap();
        assert!(recovered.is_empty());
        assert_eq!(store::pending("primary").await.unwrap().len(), 4);
        use crate::domain::netfact::DeliveryState;
        store::finish(
            first.id,
            DeliveryState::Blocked,
            Some("SESSION_CONFLICT"),
            None,
            None,
        )
        .await
        .unwrap();
        let blocked = context
            .get_json("/api/netfact/deliveries?sink_id=primary&blocked_only=true")
            .await;
        assert_eq!(blocked.assert_ok().as_array().unwrap().len(), 1);
        assert_eq!(blocked.assert_ok()[0]["id"], first.id);
        let retry = format!("/api/netfact/deliveries/{}/retry", first.id);
        let discard = format!("/api/netfact/deliveries/{}/discard", first.id);
        assert_eq!(
            context
                .post_json(&discard, json!({"reason":" "}))
                .await
                .status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            context.post_json(&retry, json!({})).await.assert_ok()["state"],
            "captured"
        );
        assert_eq!(
            context.post_json(&retry, json!({})).await.status,
            StatusCode::CONFLICT
        );
        store::finish(
            first.id,
            DeliveryState::Blocked,
            Some("SESSION_CONFLICT"),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            context
                .post_json(&discard, json!({"reason":"obsolete"}))
                .await
                .assert_ok()["state"],
            "rejected"
        );
        assert_eq!(
            schedule_store::list_schedule_runs(&runs[0].schedule.id, 10)
                .await
                .unwrap()[0]
                .status,
            crate::domain::scheduling::ScheduleRunStatus::Success
        );

        assert_eq!(
            store::prepare_capture("Huawei-69", "running")
                .await
                .unwrap()
                .len(),
            1
        );
        use clap::Parser;
        let cli = crate::cli::Cli::try_parse_from([
            "rauto",
            "netfact",
            "collect",
            "Huawei-69",
            "--kind",
            "route",
        ])
        .unwrap();
        let prepared = crate::cli::execution::prepare(&cli).unwrap().unwrap();
        let reply =
            crate::application::dispatch::execute(context.state.clone(), prepared.request).await;
        let crate::interfaces::api::models::ExecutionReply::Collected(queued) = reply else {
            panic!("unexpected collection reply: {reply:?}");
        };
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].sink_id, "primary");
        let pending = store::pending("primary").await.unwrap();
        let last = pending.last().unwrap();
        assert_eq!(last.delivery.id, queued[0].id);
        assert_eq!(last.capture.as_ref().unwrap().binding.kind, "route");
    });
}

#[cfg(feature = "cli")]
#[test]
fn netfact_without_startup_target_cannot_be_enabled_by_api_or_saved_state() {
    run_route_test(|context| async move {
        use crate::cli::NetfactArgs;
        use crate::infrastructure::db::netfact_store as store;
        let config = NetfactArgs {
            netfact_endpoint: Some("http://127.0.0.1:9".into()),
            netfact_space: Some("east".into()),
            netfact_agent_id: Some("agent".into()),
            ..Default::default()
        }
        .build_sink()
        .unwrap()
        .unwrap();
        store::initialize_sink(&config).await.unwrap();
        let worker = crate::application::netfact::start_with_sink(context.state.clone(), None)
            .await
            .unwrap();
        assert!(worker.is_none());
        assert!(!context.state.netfact_is_bound());
        assert_eq!(
            context.get_json("/api/netfact/sinks").await.assert_ok(),
            &json!([])
        );
        assert!(store::list_sinks().await.unwrap().is_empty());
        let response = context
            .post_json(
                "/api/netfact/bindings",
                json!({
                    "sink_id": "primary", "connection_name": "edge", "device_id": "device-1",
                    "format": "cisco-ios-running-config"
                }),
            )
            .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert!(
            crate::application::netfact::start_with_sink(context.state.clone(), Some(config))
                .await
                .is_err()
        );
    });
}

/// Started by netfact-db with an isolated database and a real gRPC service.
#[cfg(feature = "cli")]
#[test]
#[ignore = "requires NETFACT_E2E_ENDPOINT and NETFACT_E2E_AUTH_MODE from netfact-db"]
fn netfact_real_database_push_loop() {
    run_route_test(|context| async move {
        use crate::domain::netfact::DeliveryState;
        use crate::infrastructure::db::netfact_store;
        use netfact_protocol::v1;
        use std::time::Duration;
        let endpoint = std::env::var("NETFACT_E2E_ENDPOINT").unwrap();
        let profile = std::env::var("NETFACT_E2E_PROFILE").unwrap_or_else(|_| "cisco_ios".into());
        let huawei = profile == "huawei";
        let (command, format) = if huawei {
            ("display current-configuration", "huawei-vrp-running-config")
        } else {
            ("show running-config", "cisco-ios-running-config")
        };
        let password_mode = std::env::var("NETFACT_E2E_AUTH_MODE").unwrap() == "password";
        let credentials = if password_mode {
            netfact_protocol::client::Credentials::Password {
                username: "reader".into(),
                password: std::env::var("NETFACT_E2E_USER_PASSWORD").unwrap(),
            }
        } else {
            netfact_protocol::client::Credentials::None { agent_id: None }
        };
        use clap::Parser;
        let _device = context
            .spawn_with_profile(
                "push-edge",
                &profile,
                DevicePersona::builtin(&profile)
                    .unwrap()
                    .with_canned_reply(command, ""),
                vec![],
                vec![],
            )
            .await;
        let mut startup_args = vec![
            "rauto",
            "serve",
            "--netfact-endpoint",
            &endpoint,
            "--netfact-space",
            "tenant-a",
            "--netfact-max-pending-reports",
            "100",
            "--netfact-max-pending-bytes",
            "16777216",
        ];
        if password_mode {
            startup_args.extend([
                "--netfact-username",
                "agent-01",
                "--netfact-password-env",
                "NETFACT_E2E_AGENT_PASSWORD",
            ]);
        } else {
            startup_args.push("--netfact-create-space");
        }
        let cli = crate::cli::Cli::try_parse_from(startup_args).unwrap();
        let crate::cli::Commands::Serve(args) = cli.command else {
            panic!("serve startup options expected");
        };
        let state = context.state.clone();
        let worker = crate::application::netfact::start_with_sink(
            state.clone(),
            args.netfact.build_sink().unwrap(),
        )
        .await
        .unwrap();
        context
            .post_json(
                "/api/netfact/bindings",
                json!({
                    "sink_id": "primary", "connection_name": "push-edge",
                    "device_id": "device-001", "connection_id": "connection-001",
                    "format": format
                }),
            )
            .await
            .assert_ok();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if netfact_store::sink("primary")
                    .await
                    .unwrap()
                    .session_id
                    .is_some()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("initial source registration");
        let channel = tonic::transport::Channel::from_shared(endpoint)
            .unwrap()
            .connect()
            .await
            .unwrap();
        let mut snapshots = v1::snapshot_service_client::SnapshotServiceClient::new(channel);
        for (description, snapshot_name) in [
            ("first capture", "rauto-before"),
            ("second capture", "rauto-after"),
        ] {
            let padding = (2..602)
                .map(|i| {
                    if huawei {
                        format!(
                            "interface GE1/1/{i}\n description {}\n#\n",
                            "x".repeat(2048)
                        )
                    } else {
                        format!(
                            "interface GigabitEthernet0/{i}\n description {}\n!\n",
                            "x".repeat(2048)
                        )
                    }
                })
                .collect::<String>();
            let mut content = if huawei {
                include_str!("../../../examples/normalizers/huawei-vrp.cfg")
                    .replace(
                        "interface MEth0/0/0\n",
                        &format!("interface MEth0/0/0\n description {description}\n"),
                    )
                    .replace("return\n", &padding)
            } else {
                format!(
                    "hostname edge\n{padding}!\ninterface GigabitEthernet0/1\n description {description}\n ip address 192.0.2.1 255.255.255.0\n switchport mode trunk\n!\nend\n"
                )
            };
            if huawei && description == "second capture" {
                content = content.replace(
                    "interface GE1/0/1\n",
                    "interface GE1/0/1\n ip binding vpn-instance blue\n ip address 192.0.2.9 32\n",
                );
                content.push_str("#\nip vpn-instance blue\n ipv4-family\n#\nip route-static vpn-instance blue 0.0.0.0 0 192.0.2.254\nip route-static vpn-instance blue 0.0.0.0 0 192.0.2.253\n");
            }
            let persona = DevicePersona::builtin(&profile)
                .unwrap()
                .with_canned_reply(command, content);
            let _device = context
                .spawn_with_profile("push-edge", &profile, persona, vec![], vec![])
                .await;
            let response = context
                .post_json(
                    "/api/config/fetch",
                    json!({"kind":"running", "connection":{"connection_name":"push-edge"}}),
                )
                .await;
            let body = response.assert_ok();
            assert!(body["error"].is_null(), "{}", body["error"]);
            assert!(body["content"].as_str().unwrap().len() > 1024 * 1024);
            assert_eq!(body["netfact_deliveries"].as_array().unwrap().len(), 1);
            let id = body["netfact_deliveries"][0]["id"].as_i64().unwrap();
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let delivery = netfact_store::list_deliveries(Some("primary"), 10)
                        .await
                        .unwrap()
                        .into_iter()
                        .find(|d| d.id == id)
                        .unwrap();
                    match delivery.state {
                        DeliveryState::Published => break,
                        DeliveryState::Quarantined
                        | DeliveryState::Failed
                        | DeliveryState::Rejected
                        | DeliveryState::Blocked => panic!("delivery failed: {delivery:?}"),
                        _ => tokio::time::sleep(Duration::from_millis(25)).await,
                    }
                }
            })
            .await
            .expect("configuration publication");
            let mut request = tonic::Request::new(v1::CreateSnapshotRequest {
                device_id: "device-001".into(),
                name: snapshot_name.into(),
                request_id: snapshot_name.into(),
                expected_state_seq: None,
                include_extensions: true,
            });
            credentials.apply(&mut request).unwrap();
            request
                .metadata_mut()
                .insert("x-netfact-space", "tenant-a".parse().unwrap());
            snapshots.create_snapshot(request).await.unwrap();
        }
        state.begin_shutdown();
        tokio::time::timeout(Duration::from_secs(5), worker.unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            netfact_store::statuses().await.unwrap()[0].pending_reports,
            0
        );
    });
}

fn assert_success_summary(body: &Value) {
    assert_eq!(body["result_summary"]["success"], json!(true));
}

fn command_attempts(device: &FakeSshDevice, command: &str) -> usize {
    device
        .received_commands()
        .iter()
        .filter(|received| received.as_str() == command)
        .count()
}

fn business_command_delta(device: &FakeSshDevice, cursor: &mut usize) -> Vec<String> {
    let commands = device.received_commands();
    let delta = commands
        .get(*cursor..)
        .expect("command log cursor should stay within the device log");
    *cursor = commands.len();
    delta
        .iter()
        .filter(|command| {
            !matches!(
                command.as_str(),
                "enable"
                    | DEFAULT_ENABLE_PASSWORD
                    | "terminal pager 0"
                    | "terminal length 0"
                    | "disable"
            )
        })
        .cloned()
        .collect()
}

fn assert_next_commands(device: &FakeSshDevice, cursor: &mut usize, expected: &[&str]) {
    assert_eq!(
        business_command_delta(device, cursor),
        expected
            .iter()
            .map(|command| (*command).to_string())
            .collect::<Vec<_>>()
    );
}

fn assert_next_commands_in_any_order(
    device: &FakeSshDevice,
    cursor: &mut usize,
    expected: &[&str],
) {
    let mut actual = business_command_delta(device, cursor);
    actual.sort();
    let mut expected = expected
        .iter()
        .map(|command| (*command).to_string())
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(actual, expected);
}

fn assert_sha256(value: &Value) {
    let hash = value.as_str().expect("SHA-256 should be a string");
    assert_eq!(hash.len(), 64, "unexpected SHA-256 value: {hash}");
    assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

fn assert_normalized_running_config(result: &Value, expected_content: &str) {
    assert_eq!(result["kind"], json!("running"));
    assert_eq!(result["command"], json!("show running-config"));
    let content = result["content"]
        .as_str()
        .expect("original config content should be returned");
    assert!(content.contains(expected_content.trim()));
    assert!(content.contains("Last configuration change"));
    let normalized = result["normalized_content"]
        .as_str()
        .expect("normalized config content should be returned");
    assert!(!normalized.contains("Building configuration"));
    assert!(!normalized.contains("Last configuration change"));
    assert!(normalized.contains("hostname edge-1"));
    assert!(normalized.contains("interface Ethernet1"));
    assert_sha256(&result["sha256"]);
    assert_sha256(&result["normalized_sha256"]);
    assert_ne!(result["sha256"], result["normalized_sha256"]);
    assert!(result["error"].is_null());
}

fn assert_batch_success(body: &Value) -> &[Value] {
    assert_eq!(body["targets"], json!(["edge-a", "edge-b"]));
    let results = body["results"]
        .as_array()
        .expect("batch results should be an array");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["target"], json!("edge-a"));
    assert_eq!(results[1]["target"], json!("edge-b"));
    assert_eq!(body["result_summary"]["counts"]["succeeded"], json!(2));
    assert_eq!(body["result_summary"]["counts"]["failed"], json!(0));
    assert_success_summary(body);
    results
}

fn assert_batch_partial_success(body: &Value) -> &[Value] {
    assert_eq!(body["targets"], json!(["edge-a", "edge-b"]));
    assert_eq!(body["result_summary"]["outcome"], json!("partial_success"));
    assert_eq!(body["result_summary"]["success"], json!(false));
    assert_eq!(body["result_summary"]["counts"]["total"], json!(2));
    assert_eq!(body["result_summary"]["counts"]["succeeded"], json!(1));
    assert_eq!(body["result_summary"]["counts"]["failed"], json!(1));
    let results = body["results"]
        .as_array()
        .expect("batch results should be an array");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["target"], json!("edge-a"));
    assert_eq!(results[1]["target"], json!("edge-b"));
    results
}

fn assert_nonempty_error(result: &Value) {
    assert!(
        result["error"]
            .as_str()
            .is_some_and(|error| !error.trim().is_empty()),
        "expected a non-empty target error: {result}"
    );
}

fn retry_once_without_backoff() -> Value {
    json!({
        "max_retries": 1,
        "initial_backoff_ms": 0,
        "max_backoff_ms": 0
    })
}

fn assert_single_target_batch_success<'a>(body: &'a Value, target: &str) -> &'a Value {
    assert_eq!(body["targets"], json!([target]));
    assert_eq!(body["result_summary"]["outcome"], json!("success"));
    assert_eq!(body["result_summary"]["success"], json!(true));
    assert_eq!(body["result_summary"]["counts"]["total"], json!(1));
    assert_eq!(body["result_summary"]["counts"]["succeeded"], json!(1));
    assert_eq!(body["result_summary"]["counts"]["failed"], json!(0));
    let results = body["results"]
        .as_array()
        .expect("batch results should be an array");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["target"], json!(target));
    &results[0]
}

#[test]
fn http_interactive_templates_save_inspect_and_execute_prompts() {
    run_route_test(|context| async move {
        let persona = DevicePersona::builtin("cisco_ios").unwrap().with_challenge(
            "copy image",
            "Continue?",
            "yes",
        );
        let device = context
            .spawn_cisco_with("edge-a", persona, Vec::new(), Vec::new())
            .await;
        let content = r#"name = "copy-image"
command = "copy {{source}}"
mode = "Enable"
timeout_secs = 5
[[prompts]]
patterns = ['Continue\?']
response = "{{answer}}"
append_newline = true
record_input = false
"#;
        let inspection = context
            .post_json(
                "/api/interactive-templates/inspect",
                json!({"content":content}),
            )
            .await;
        let inspection = inspection.assert_ok();
        assert_eq!(inspection["vars_schema"].as_array().unwrap().len(), 2);
        assert!(
            !inspection["content"]
                .as_str()
                .unwrap()
                .contains("[[steps]]")
        );
        context
            .post_json(
                "/api/interactive-templates",
                json!({"name":"copy-image", "content":content}),
            )
            .await
            .assert_ok();
        let saved = context
            .get_json("/api/interactive-templates/copy-image")
            .await;
        assert!(
            saved.assert_ok()["content"]
                .as_str()
                .unwrap()
                .contains("[[prompts]]")
        );
        let mut cursor = 0;
        for batch in [false, true] {
            let (path, payload) = if batch {
                (
                    "/api/interactive/batch-execute",
                    json!({"template_name":"copy-image", "vars":{"source":"image", "answer":"yes"}, "targets":[device.connection_name]}),
                )
            } else {
                (
                    "/api/interactive/execute",
                    json!({"template_name":"copy-image", "vars":{"source":"image", "answer":"yes"}, "connection":{"connection_name":device.connection_name}}),
                )
            };
            let response = context.post_json(path, payload).await;
            let result = response.assert_ok();
            assert_success_summary(result);
            let outputs = if batch {
                &result["results"][0]["outputs"]
            } else {
                &result["outputs"]
            };
            assert_eq!(outputs.as_array().unwrap().len(), 1);
            assert_next_commands(&device.handle, &mut cursor, &["copy image", "yes"]);
        }
        let old = "name = \"old\"\n[[steps]]\ncommand = \"show version\"";
        for path in [
            "/api/interactive-templates/inspect",
            "/api/interactive-templates",
            "/api/interactive/execute",
        ] {
            let response = context.post_json(path, json!({"name":"old", "content":old,"connection":{"connection_name":device.connection_name}})).await;
            assert_eq!(response.status, StatusCode::BAD_REQUEST);
            assert!(
                response.body["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("unsupported interactive command field: steps")
            );
        }
        assert_next_commands(&device.handle, &mut cursor, &[]);
    });
}

#[test]
fn service_shutdown_closes_only_its_own_pool() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("service-pool", FaultInjection::new())
            .await;
        let request = device.handle.connection_request().unwrap();
        let settings = device.handle.execution_context().with_keep_alive(true);
        let defaults = context.state.defaults.clone();
        let service = defaults
            .engine
            .manager
            .get_with_context(request.clone(), settings.clone())
            .await
            .unwrap();
        let host = rneter::session::SshConnectionManager::new();
        let independent = host.get_with_context(request, settings).await.unwrap();
        let root = TestRoot::new();
        let lock = super::RuntimeLock::try_acquire(&root.path)
            .unwrap()
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        super::run_web_server(
            listener,
            "test".into(),
            defaults,
            None,
            Default::default(),
            &lock,
            std::future::ready(()),
        )
        .await
        .unwrap();
        assert!(service.is_closed());
        assert!(!independent.is_closed());
        assert_eq!(host.close_all().await.unwrap(), 1);
    });
}

#[test]
fn interactive_render_needs_no_device_and_never_resolves_credential_references() {
    run_route_test(|context| async move {
        let endpoint = "/api/interactive/render";
        let content = r#"name = "confirm"
command = "show {{item}}"
timeout_secs = 12
[[prompts]]
patterns = ["Continue:"]
response = "{{answer}}"
append_newline = true"#;
        let response = context.post_json(endpoint, json!({
            "content":content, "default_mode":"Enable", "vars":{"item":"status", "answer":"yes"}
        })).await;
        let flow: rneter::session::CommandFlow =
            serde_json::from_value(response.assert_ok().clone()).unwrap();
        assert_eq!(flow.steps.len(), 1);
        let step = &flow.steps[0];
        assert_eq!(step.mode, "Enable");
        assert_eq!(step.command, "show status");
        assert_eq!(step.timeout, Some(12));
        assert_eq!(step.interaction.prompts[0].response, "yes\n");
        assert!(!step.interaction.prompts[0].record_input);
        for input in [
            json!({"content":content,"template_name":"other"}),
            json!({"content":content,"default_mode":"Enable","vars":{"item":"status"}}),
            json!({"content":"name='test'\nmode='Login'\ncommand='{{edge.password}}'"}),
            json!({"content":"name='test'\ncommand='show version'"}),
        ] {
            assert_eq!(
                context.post_json(endpoint, input).await.status,
                StatusCode::BAD_REQUEST
            );
        }
        let response = context.post_json(endpoint, json!({
            "builtin_template_name":"cisco-like-copy", "vars":{
                "command":"copy", "server_addr":"192.0.2.1", "remote_path":"example", "transfer_username":"sample",
                "transfer_password":"{{edge.password}}", "overwrite_answer":"no"
            }
        })).await;
        assert_eq!(
            response.assert_ok()["steps"][0]["interaction"]["prompts"][4]["response"],
            "{{edge.password}}\n"
        );
    });
}

#[test]
fn cisco_serial_number_is_a_scalar_in_detection_and_saved_connections() {
    run_route_test(|context| async move {
        let persona = DevicePersona::builtin("cisco_asa").unwrap().with_canned_reply(
            "show version",
            "Cisco Adaptive Security Appliance Software Version 9.16(4)\nHardware: ASA5516\nSerial Number: FCH00123456",
        );
        let device = context
            .spawn_with_profile("asa-serial", "cisco_asa", persona, vec![], vec![])
            .await;
        let response = context
            .post_json(
                "/api/connection/detect-facts",
                json!({"connection": {"connection_name": device.connection_name}}),
            )
            .await;
        assert_eq!(response.assert_ok()["serial_number"], "FCH00123456");
        assert_eq!(command_attempts(&device.handle, "show inventory"), 0);

        let mut saved = db::connection_store::require_connection(&device.connection_name)
            .await
            .unwrap();
        saved.serial_number = Some("FCH00123456".into());
        db::connection_store::store_connection(&device.connection_name, saved)
            .await
            .unwrap();
        let list = context.get_json("/api/connections").await;
        assert_eq!(list.assert_ok()[0]["serial_number"], "FCH00123456");
        let detail = context.get_json("/api/connections/asa-serial").await;
        assert_eq!(
            detail.assert_ok()["connection"]["serial_number"],
            "FCH00123456"
        );
        let stored = db::connection_store::require_connection(&device.connection_name)
            .await
            .unwrap();
        assert_eq!(stored.serial_number.as_deref(), Some("FCH00123456"));
    });
}

#[test]
fn empty_cisco_serial_number_falls_back_to_inventory() {
    run_route_test(|context| async move {
        let persona = DevicePersona::builtin("cisco_ios").unwrap().with_canned_reply(
            "show inventory",
            "NAME: \"Power Supply A\", DESCR: \"AC Power Supply\"\nPID: PWR-C1, VID: V01, SN: PSU123\nNAME: \"Chassis\", DESCR: \"Cisco Catalyst\"\nPID: C9300-24P, VID: V01, SN: FOC00001234",
        );
        let device = context
            .spawn_cisco_with("ios-serial", persona, vec![], vec![])
            .await;
        let response = context
            .post_json(
                "/api/connection/detect-facts",
                json!({"connection": {"connection_name": device.connection_name}}),
            )
            .await;
        assert_eq!(response.assert_ok()["serial_number"], "FOC00001234");
        assert_eq!(command_attempts(&device.handle, "show inventory"), 1);
    });
}

#[test]
fn connection_test_checks_only_login_even_with_enable_configured() {
    run_route_test(|context| async move {
        let device = context
            .spawn_with_profile(
                "asa-login",
                "cisco_asa",
                DevicePersona::builtin("cisco_asa").unwrap(),
                vec![],
                vec![],
            )
            .await;
        let login_only = create_credential(&DeviceCredentialInput {
            name: "login-only".into(),
            username: DEFAULT_USERNAME.into(),
            password: Some(DEFAULT_PASSWORD.into()),
            ..Default::default()
        })
        .unwrap();
        for credential in [&context.credential_id, &login_only.id] {
            let response = context
                .post_json(
                    "/api/connection/test",
                    json!({"connection": {"connection_name": device.connection_name, "credential_id": credential}}),
                )
                .await;
            assert_eq!(response.assert_ok()["device_profile"], "cisco_asa");
            assert!(device.handle.received_commands().is_empty());
        }

        let autodetect = json!({"connection": {"connection_name": device.connection_name, "device_profile": "autodetect"}});
        let response = context
            .post_json("/api/connection/test", autodetect.clone())
            .await;
        assert_eq!(response.assert_ok()["device_profile"], "cisco_asa");
        assert!(command_attempts(&device.handle, "show version") > 0);
        assert_eq!(command_attempts(&device.handle, "enable"), 0);
        let probes = device.handle.received_commands();
        context
            .post_json("/api/connection/test", autodetect)
            .await
            .assert_ok();
        assert_eq!(device.handle.received_commands(), probes);

        context
            .post_json(
                "/api/connection/connect",
                json!({"connection": {"connection_name": device.connection_name}}),
            )
            .await
            .assert_ok();
        assert_eq!(command_attempts(&device.handle, "enable"), 1);
        assert_eq!(command_attempts(&device.handle, "terminal pager 0"), 1);
    });
}

#[test]
fn workbench_connection_preserves_heartbeat_policy_through_execution_and_releases_session() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("heartbeat-edge", FaultInjection::new())
            .await;
        let request = device.handle.connection_request().expect("device request");
        let execution_context = device
            .handle
            .execution_context()
            .with_keep_alive(true)
            .with_keep_alive_interval_secs(45);
        let manager = &context.state.defaults.engine.manager;
        let original = manager
            .get_with_context(request.clone(), execution_context.clone())
            .await
            .expect("establish heartbeat session");
        let connection = json!({
            "connection_name": device.connection_name,
            "keep_alive": { "enabled": true, "interval_secs": 45 }
        });
        let connected = context
            .post_json("/api/connection/connect", json!({"connection": connection}))
            .await;
        let connected = connected.assert_ok();
        assert_eq!(connected["ok"], true);
        let reused = manager
            .get_with_context(request.clone(), execution_context.clone())
            .await
            .expect("inspect warmed connection");
        assert!(
            original.same_channel(&reused),
            "connect endpoint must apply heartbeat settings"
        );

        for overrides in [json!({}), json!({"device_profile": "autodetect"})] {
            let mut test_connection = json!({"connection_name": device.connection_name});
            test_connection
                .as_object_mut()
                .unwrap()
                .extend(overrides.as_object().unwrap().clone());
            context
                .post_json(
                    "/api/connection/test",
                    json!({"connection": test_connection}),
                )
                .await
                .assert_ok();
            let after_test = manager
                .get_with_context(request.clone(), execution_context.clone())
                .await
                .expect("inspect connection after independent test");
            assert!(
                original.same_channel(&after_test),
                "connection testing must preserve the kept-alive session"
            );
        }

        let (recorded, _) = manager
            .get_with_recording_level_and_context(
                request.clone(),
                execution_context.clone(),
                rneter::session::SessionRecordLevel::KeyEventsOnly,
            )
            .await
            .expect("warm recorded execution session");

        context
            .post_json(
                "/api/exec",
                json!({"command": "show clock", "connection": connection}),
            )
            .await
            .assert_ok();
        let (after_exec, _) = manager
            .get_with_recording_level_and_context(
                request.clone(),
                execution_context,
                rneter::session::SessionRecordLevel::KeyEventsOnly,
            )
            .await
            .expect("inspect execution connection");
        assert!(
            recorded.same_channel(&after_exec),
            "executions must preserve heartbeat settings"
        );

        let identity = json!({"host": connected["host"], "port": connected["port"], "username": connected["username"]});
        let closed = context
            .post_json("/api/connection/disconnect", identity.clone())
            .await;
        assert_eq!(closed.assert_ok()["closed_connections"], 2);
        let repeated = context
            .post_json("/api/connection/disconnect", identity)
            .await;
        assert_eq!(repeated.assert_ok()["closed_connections"], 0);
        assert!(original.is_closed());
        assert!(recorded.is_closed());

        let disabled = json!({"connection_name": device.connection_name, "keep_alive": {"enabled": false, "interval_secs": 45}});
        context
            .post_json("/api/connection/connect", json!({"connection": disabled}))
            .await
            .assert_ok();
        let normal = manager
            .get_with_context(request, device.handle.execution_context())
            .await
            .expect("disabled heartbeat session");
        assert!(!original.same_channel(&normal));
    });
}

#[test]
fn workbench_rejects_invalid_heartbeat_intervals_without_opening_a_connection() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("invalid-heartbeat", FaultInjection::new())
            .await;
        for enabled in [true, false] {
            for interval in [0, 3601] {
                let result = context.post_json("/api/connection/connect", json!({
                    "connection": {"connection_name": device.connection_name, "keep_alive": {"enabled": enabled, "interval_secs": interval}}
                })).await;
                assert_eq!(result.status, StatusCode::BAD_REQUEST);
                assert!(
                    result.body["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("interval_secs")
                );
            }
        }
        assert!(device.handle.received_commands().is_empty());
    });
}

#[test]
fn workbench_connection_revalidates_a_dropped_session() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "revalidate-edge",
                FaultInjection::new().with_disconnect_command("show clock", 1),
            )
            .await;
        let connection = json!({"connection_name": device.connection_name, "keep_alive":{"enabled": true,"interval_secs":30}});
        context
            .post_json("/api/connection/connect", json!({"connection": connection}))
            .await
            .assert_ok();
        let request = device.handle.connection_request().expect("request");
        let execution_context = device.handle.execution_context().with_keep_alive(true);
        let manager = &context.state.defaults.engine.manager;
        let original = manager
            .get_with_context(request.clone(), execution_context.clone())
            .await
            .expect("pooled session");
        let result = manager
            .execute_command_with_context(
                request.clone(),
                rneter::session::Command {
                    mode: "Enable".to_string(),
                    command: "show clock".to_string(),
                    timeout: Some(2),
                    ..Default::default()
                },
                execution_context.clone(),
            )
            .await;
        assert!(
            result.is_err(),
            "the virtual device should drop the session"
        );
        context
            .post_json("/api/connection/connect", json!({"connection": connection}))
            .await
            .assert_ok();
        let recovered = manager
            .get_with_context(request, execution_context)
            .await
            .expect("recovered session");
        assert!(
            !original.same_channel(&recovered),
            "revalidation must detect and replace the closed SSH session"
        );
    });
}

#[test]
fn http_execution_routes_reach_rneter_virtual_device() {
    run_route_test(|context| async move {
        let device = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let connection = || json!({ "connection_name": device.connection_name });
        let mut command_cursor = 0;

        let exec = context
            .post_json(
                "/api/exec",
                json!({
                    "command": "show clock",
                    "connection": connection()
                }),
            )
            .await;
        let exec_body = exec.assert_ok();
        assert_eq!(exec_body["output"], json!("testkit-ok sample output"));
        assert_success_summary(exec_body);
        assert_next_commands(&device.handle, &mut command_cursor, &["show clock"]);

        let interactive = context
            .post_json(
                "/api/interactive/execute",
                json!({
                    "content": multiline_interactive(),
                    "connection": connection()
                }),
            )
            .await;
        let interactive_body = interactive.assert_ok();
        assert_eq!(
            interactive_body["outputs"].as_array().map(Vec::len),
            Some(3)
        );
        assert_success_summary(interactive_body);
        assert_next_commands(
            &device.handle,
            &mut command_cursor,
            &["show clock", "show inventory", "show interfaces"],
        );

        let show = context
            .post_json(
                "/api/show/execute",
                json!({
                    "object": "version",
                    "no_parse": true,
                    "connection": connection()
                }),
            )
            .await;
        let show_body = show.assert_ok();
        assert_eq!(show_body["command"], json!("show version"));
        assert!(
            show_body["output"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert_success_summary(show_body);
        assert_next_commands(&device.handle, &mut command_cursor, &["show version"]);

        let config = context
            .post_json(
                "/api/config/fetch",
                json!({
                    "kind": "running",
                    "connection": connection()
                }),
            )
            .await;
        let config_body = config.assert_ok();
        assert_eq!(config_body["command"], json!("show running-config"));
        assert!(
            config_body["content"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert_sha256(&config_body["sha256"]);
        assert!(config_body["error"].is_null());
        assert_next_commands(
            &device.handle,
            &mut command_cursor,
            &["show running-config"],
        );
    });
}

#[test]
fn temporary_connection_execution_is_available_in_global_session_history() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("temporary-audit-source", FaultInjection::new())
            .await;
        let connection = device
            .handle
            .connection_request()
            .expect("build temporary virtual device connection");

        context
            .post_json(
                "/api/exec",
                json!({
                    "command": "show clock",
                    "connection": {
                        "host": connection.addr.clone(),
                        "port": connection.port,
                        "credential_id": context.credential_id.clone(),
                        "device_profile": "cisco_ios",
                        "ssh_security": "test-no-check"
                    },
                    "record_level": "key-events-only"
                }),
            )
            .await
            .assert_ok();

        let history = context.get_json("/api/session-history?limit=10").await;
        let rows = history
            .assert_ok()
            .as_array()
            .expect("session history should be an array");
        let entry = rows
            .iter()
            .find(|row| row["operation"] == json!("exec"))
            .expect("temporary execution should be listed");
        assert!(entry["connection_name"].is_null());
        assert_eq!(entry["host"], json!(connection.addr));

        let filtered_history = context
            .get_json(&format!(
                "/api/session-history?limit=10&temporary_host={}&temporary_port={}",
                connection.addr, connection.port
            ))
            .await;
        assert_eq!(
            filtered_history
                .assert_ok()
                .as_array()
                .expect("filtered session history should be an array")
                .len(),
            1
        );

        let devices = context.get_json("/api/session-history/devices").await;
        let device_rows = devices
            .assert_ok()
            .as_array()
            .expect("session history devices should be an array");
        assert!(device_rows.iter().any(|row| {
            row["connection_name"].is_null() && row["host"] == json!(connection.addr)
        }));

        let history_id = entry["id"]
            .as_str()
            .expect("session history id should be a string");
        let detail = context
            .get_json(&format!("/api/session-history/{history_id}"))
            .await;
        let detail_body = detail.assert_ok();
        assert_eq!(detail_body["meta"]["id"], json!(history_id));
        assert!(
            detail_body["entries"]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
        );
        assert!(
            detail_body["recording_jsonl"]
                .as_str()
                .is_some_and(|jsonl| !jsonl.trim().is_empty())
        );
    });
}

#[test]
fn http_show_routes_preserve_rneter_command_failure() {
    run_route_test(|context| async move {
        let device = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        context
            .post_json(
                "/api/show/custom-objects",
                json!({
                    "device_profile": "cisco_ios",
                    "object": "forced-error",
                    "command": "make-error",
                    "mode": "Enable"
                }),
            )
            .await
            .assert_ok();

        let single = context
            .post_json(
                "/api/show/execute",
                json!({
                    "object": "forced-error",
                    "no_parse": true,
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;
        let single_body = single.assert_ok();
        assert_eq!(single_body["success"], json!(false));
        assert_eq!(single_body["result_summary"]["success"], json!(false));
        assert!(
            single_body["all"].as_str().is_some_and(
                |all| all.contains("make-error") && all.contains("ERROR: forced failure")
            )
        );

        let batch = context
            .post_json(
                "/api/show/batch-execute",
                json!({
                    "object": "forced-error",
                    "no_parse": true,
                    "targets": [device.connection_name]
                }),
            )
            .await;
        let batch_body = batch.assert_ok();
        assert_eq!(batch_body["results"][0]["success"], json!(false));
        assert_eq!(batch_body["result_summary"]["success"], json!(false));
        assert_eq!(batch_body["result_summary"]["counts"]["failed"], json!(1));
        assert!(
            batch_body["results"][0]["all"].as_str().is_some_and(
                |all| all.contains("make-error") && all.contains("ERROR: forced failure")
            )
        );
    });
}

#[test]
fn http_config_fetch_preserves_rneter_command_failure_transcript() {
    run_route_test(|context| async move {
        let device = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        context
            .post_json(
                "/api/config/commands",
                json!({
                    "device_profile": "cisco_ios",
                    "kind": "forced-error",
                    "command": "make-error",
                    "mode": "Enable"
                }),
            )
            .await
            .assert_ok();

        let single = context
            .post_json(
                "/api/config/fetch",
                json!({
                    "kind": "forced-error",
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;
        let single_body = single.assert_ok();
        assert_eq!(single_body["result_summary"]["success"], json!(false));
        assert_nonempty_error(single_body);
        assert!(
            single_body["content"]
                .as_str()
                .is_some_and(|content| content.contains("ERROR: forced failure"))
        );
        assert!(
            single_body["all"].as_str().is_some_and(
                |all| all.contains("make-error") && all.contains("ERROR: forced failure")
            )
        );
        assert!(single_body["sha256"].is_null());
        assert!(single_body["normalized_sha256"].is_null());

        let batch = context
            .post_json(
                "/api/config/batch-fetch",
                json!({
                    "kind": "forced-error",
                    "targets": [device.connection_name]
                }),
            )
            .await;
        let batch_body = batch.assert_ok();
        assert_eq!(batch_body["result_summary"]["success"], json!(false));
        assert_eq!(batch_body["result_summary"]["counts"]["failed"], json!(1));
        let result = &batch_body["results"][0];
        assert_nonempty_error(result);
        assert!(
            result["all"].as_str().is_some_and(
                |all| all.contains("make-error") && all.contains("ERROR: forced failure")
            )
        );
    });
}

#[test]
fn http_batch_routes_execute_every_saved_target() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context.spawn_cisco("edge-b", FaultInjection::new()).await;
        let targets = || json!(["edge-b", "edge-a"]);
        let mut edge_a_cursor = 0;
        let mut edge_b_cursor = 0;

        let exec = context
            .post_json(
                "/api/exec/batch-execute",
                json!({
                    "command": "show clock",
                    "targets": targets(),
                    "max_parallel": 2
                }),
            )
            .await;
        let exec_results = assert_batch_success(exec.assert_ok());
        for result in exec_results {
            assert_eq!(result["command"], json!("show clock"));
            assert!(result["error"].is_null());
            assert!(
                result["output"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
        }
        assert_next_commands(&edge_a.handle, &mut edge_a_cursor, &["show clock"]);
        assert_next_commands(&edge_b.handle, &mut edge_b_cursor, &["show clock"]);

        let interactive = context
            .post_json(
                "/api/interactive/batch-execute",
                json!({
                    "content": multiline_interactive(),
                    "targets": targets(),
                    "max_parallel": 2
                }),
            )
            .await;
        let interactive_results = assert_batch_success(interactive.assert_ok());
        for result in interactive_results {
            assert_eq!(result["success"], json!(true));
            assert!(result["error"].is_null());
            assert_eq!(result["outputs"].as_array().map(Vec::len), Some(3));
        }
        let expected_flow = &["show clock", "show inventory", "show interfaces"];
        assert_next_commands(&edge_a.handle, &mut edge_a_cursor, expected_flow);
        assert_next_commands(&edge_b.handle, &mut edge_b_cursor, expected_flow);

        let show = context
            .post_json(
                "/api/show/batch-execute",
                json!({
                    "object": "version",
                    "no_parse": true,
                    "targets": targets(),
                    "max_parallel": 2
                }),
            )
            .await;
        let show_results = assert_batch_success(show.assert_ok());
        for result in show_results {
            assert_eq!(result["command"], json!("show version"));
            assert!(result["error"].is_null());
            assert!(
                result["output"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
        }
        assert_next_commands(&edge_a.handle, &mut edge_a_cursor, &["show version"]);
        assert_next_commands(&edge_b.handle, &mut edge_b_cursor, &["show version"]);

        let config = context
            .post_json(
                "/api/config/batch-fetch",
                json!({
                    "kind": "running",
                    "targets": targets(),
                    "max_parallel": 2
                }),
            )
            .await;
        let config_body = config.assert_ok();
        assert_batch_success(config_body);
        for result in config_body["results"]
            .as_array()
            .expect("batch config results should be an array")
        {
            assert_eq!(result["command"], json!("show running-config"));
            assert!(result["error"].is_null());
            assert_sha256(&result["sha256"]);
        }
        assert_next_commands(&edge_a.handle, &mut edge_a_cursor, &["show running-config"]);
        assert_next_commands(&edge_b.handle, &mut edge_b_cursor, &["show running-config"]);
    });
}

#[test]
fn http_batch_exec_reports_partial_success_when_one_target_disconnects() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context
            .spawn_cisco(
                "edge-b",
                FaultInjection::new().with_disconnect_command("show clock", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/exec/batch-execute",
                json!({
                    "command": "show clock",
                    "targets": ["edge-b", "edge-a"],
                    "max_parallel": 2
                }),
            )
            .await;

        let results = assert_batch_partial_success(response.assert_ok());
        assert_eq!(results[0]["command"], json!("show clock"));
        assert!(results[0]["error"].is_null());
        assert!(
            results[0]["output"]
                .as_str()
                .is_some_and(|output| !output.is_empty())
        );
        assert_eq!(results[1]["command"], json!("show clock"));
        assert!(results[1]["output"].is_null());
        assert_nonempty_error(&results[1]);
        assert_eq!(command_attempts(&edge_a.handle, "show clock"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show clock"), 1);
    });
}

#[test]
fn http_batch_command_templates_render_per_device_and_parse_each_command() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context.spawn_cisco("edge-b", FaultInjection::new()).await;
        for (name, command) in [("edge-a", "show clock"), ("edge-b", "show version")] {
            let mut saved = crate::config::connection_store::load_connection_raw(name).unwrap();
            saved.vars = json!({"inspection_command": command});
            save_connection(name, &saved).unwrap();
        }
        let response = context
            .post_json(
                "/api/exec/batch-execute",
                json!({
                    "template_content": "{{ inspection_command }}\n{{ extra }}",
                    "vars": {"extra": "show version"},
                    "targets": ["edge-b", "edge-a"],
                    "multiline_mode": "split_lines",
                    "parse_textfsm": true,
                    "max_parallel": 2
                }),
            )
            .await;
        let body = response.assert_ok();
        assert_batch_success(body);
        let results = body["results"].as_array().unwrap();
        assert_eq!(results[0]["command"], "show clock\nshow version");
        assert_eq!(results[1]["command"], "show version\nshow version");
        for result in results {
            let outputs = result["outputs"].as_array().unwrap();
            assert_eq!(outputs.len(), 2);
            assert_eq!(outputs[1]["command"], "show version");
            assert!(outputs[1]["parsed_output"].is_array());
            assert!(outputs[1]["parse_error"].is_null());
        }
        assert_eq!(command_attempts(&edge_a.handle, "show clock"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show clock"), 0);
        assert_eq!(command_attempts(&edge_b.handle, "show version"), 2);
    });
}

#[test]
fn http_batch_command_template_precheck_failure_prevents_all_execution() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context.spawn_cisco("edge-b", FaultInjection::new()).await;
        let response = context.post_json("/api/exec/batch-execute", json!({
            "template_content": "{% if connection.name == 'edge-b' %}{{ missing_function() }}{% else %}show clock{% endif %}",
            "targets": ["edge-a", "edge-b"]
        })).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert!(response.body.to_string().contains("edge-b"));
        assert_eq!(command_attempts(&edge_a.handle, "show clock"), 0);
        assert_eq!(command_attempts(&edge_b.handle, "show clock"), 0);
    });
}

#[test]
fn http_batch_interactive_reports_partial_success_when_one_target_disconnects() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context
            .spawn_cisco(
                "edge-b",
                FaultInjection::new().with_disconnect_command("show inventory", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/interactive/batch-execute",
                json!({
                    "content": multiline_interactive(),
                    "targets": ["edge-b", "edge-a"],
                    "max_parallel": 2
                }),
            )
            .await;

        let results = assert_batch_partial_success(response.assert_ok());
        assert_eq!(results[0]["success"], json!(true));
        assert_eq!(results[0]["outputs"].as_array().map(Vec::len), Some(3));
        assert!(results[0]["error"].is_null());
        assert_ne!(results[1]["success"], json!(true));
        assert_nonempty_error(&results[1]);
        assert_eq!(command_attempts(&edge_a.handle, "show inventory"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show inventory"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show interfaces"), 0);
    });
}

#[test]
fn http_batch_show_reports_partial_success_when_one_target_disconnects() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context
            .spawn_cisco(
                "edge-b",
                FaultInjection::new().with_disconnect_command("show version", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/show/batch-execute",
                json!({
                    "object": "version",
                    "no_parse": true,
                    "targets": ["edge-b", "edge-a"],
                    "max_parallel": 2
                }),
            )
            .await;

        let results = assert_batch_partial_success(response.assert_ok());
        assert_eq!(results[0]["command"], json!("show version"));
        assert!(results[0]["error"].is_null());
        assert!(
            results[0]["output"]
                .as_str()
                .is_some_and(|output| !output.is_empty())
        );
        assert_eq!(results[1]["command"], json!("show version"));
        assert!(results[1]["output"].is_null());
        assert_nonempty_error(&results[1]);
        assert_eq!(command_attempts(&edge_a.handle, "show version"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show version"), 1);
    });
}

#[test]
fn http_batch_config_fetch_reports_partial_success_when_one_target_disconnects() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context
            .spawn_cisco(
                "edge-b",
                FaultInjection::new().with_disconnect_command("show running-config", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/config/batch-fetch",
                json!({
                    "targets": ["edge-b", "edge-a"],
                    "max_parallel": 2
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["kind"], json!("running"));
        let results = assert_batch_partial_success(body);
        assert_eq!(results[0]["command"], json!("show running-config"));
        assert!(results[0]["error"].is_null());
        assert!(
            results[0]["content"]
                .as_str()
                .is_some_and(|content| !content.is_empty())
        );
        assert_sha256(&results[0]["sha256"]);
        assert_eq!(results[1]["command"], json!("show running-config"));
        assert!(results[1]["content"].is_null());
        assert_nonempty_error(&results[1]);
        assert_eq!(command_attempts(&edge_a.handle, "show running-config"), 1);
        assert_eq!(command_attempts(&edge_b.handle, "show running-config"), 1);
    });
}

#[test]
fn http_exec_retries_multiple_transient_disconnects() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show clock", 2),
            )
            .await;
        let response = context
            .post_json(
                "/api/exec",
                json!({
                    "command": "show clock",
                    "retry": {
                        "max_retries": 2,
                        "initial_backoff_ms": 0,
                        "max_backoff_ms": 0
                    },
                    "connection": {
                        "connection_name": device.connection_name
                    }
                }),
            )
            .await;

        assert_success_summary(response.assert_ok());
        assert_eq!(command_attempts(&device.handle, "show clock"), 3);
    });
}

#[test]
fn http_exec_does_not_retry_by_default() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show clock", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/exec",
                json!({
                    "command": "show clock",
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;

        assert!(
            !response.status.is_success(),
            "retry-disabled request unexpectedly succeeded: {}",
            response.body
        );
        assert_eq!(command_attempts(&device.handle, "show clock"), 1);
    });
}

#[test]
fn http_show_retries_transient_disconnect() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show version", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/show/execute",
                json!({
                    "object": "version",
                    "no_parse": true,
                    "retry": retry_once_without_backoff(),
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["command"], json!("show version"));
        assert!(
            body["output"]
                .as_str()
                .is_some_and(|output| !output.is_empty())
        );
        assert_success_summary(body);
        assert_eq!(command_attempts(&device.handle, "show version"), 2);
    });
}

#[test]
fn http_config_fetch_retries_transient_disconnect() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show running-config", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/config/fetch",
                json!({
                    "retry": retry_once_without_backoff(),
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["kind"], json!("running"));
        assert_eq!(body["command"], json!("show running-config"));
        assert!(body["error"].is_null());
        assert_sha256(&body["sha256"]);
        assert_eq!(command_attempts(&device.handle, "show running-config"), 2);
    });
}

#[test]
fn http_batch_exec_propagates_retry_options() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show clock", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/exec/batch-execute",
                json!({
                    "command": "show clock",
                    "targets": [device.connection_name],
                    "retry": retry_once_without_backoff()
                }),
            )
            .await;

        let result = assert_single_target_batch_success(response.assert_ok(), "edge-a");
        assert_eq!(result["command"], json!("show clock"));
        assert!(result["error"].is_null());
        assert!(
            result["output"]
                .as_str()
                .is_some_and(|output| !output.is_empty())
        );
        assert_eq!(command_attempts(&device.handle, "show clock"), 2);
    });
}

#[test]
fn http_batch_interactive_propagates_retry_options_and_resumes() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show inventory", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/interactive/batch-execute",
                json!({
                    "content": multiline_interactive(),
                    "targets": [device.connection_name],
                    "retry": retry_once_without_backoff()
                }),
            )
            .await;

        let result = assert_single_target_batch_success(response.assert_ok(), "edge-a");
        assert_eq!(result["success"], json!(true));
        assert_eq!(result["outputs"].as_array().map(Vec::len), Some(3));
        assert!(result["error"].is_null());
        let mut cursor = 0;
        assert_next_commands(
            &device.handle,
            &mut cursor,
            &[
                "show clock",
                "show inventory",
                "show inventory",
                "show interfaces",
            ],
        );
    });
}

#[test]
fn http_batch_show_propagates_retry_options() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show version", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/show/batch-execute",
                json!({
                    "object": "version",
                    "no_parse": true,
                    "targets": [device.connection_name],
                    "retry": retry_once_without_backoff()
                }),
            )
            .await;

        let result = assert_single_target_batch_success(response.assert_ok(), "edge-a");
        assert_eq!(result["command"], json!("show version"));
        assert!(result["error"].is_null());
        assert!(
            result["output"]
                .as_str()
                .is_some_and(|output| !output.is_empty())
        );
        assert_eq!(command_attempts(&device.handle, "show version"), 2);
    });
}

#[test]
fn http_batch_config_fetch_propagates_retry_options() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show running-config", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/config/batch-fetch",
                json!({
                    "targets": [device.connection_name],
                    "retry": retry_once_without_backoff()
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["kind"], json!("running"));
        let result = assert_single_target_batch_success(body, "edge-a");
        assert_eq!(result["command"], json!("show running-config"));
        assert!(result["error"].is_null());
        assert_sha256(&result["sha256"]);
        assert_eq!(command_attempts(&device.handle, "show running-config"), 2);
    });
}

#[test]
fn http_batch_targets_merge_explicit_groups_and_tags_without_duplicates() {
    run_route_test(|context| async move {
        let edge_a = context
            .spawn_cisco_with(
                "edge-a",
                DevicePersona::builtin("cisco_ios").expect("load cisco_ios test persona"),
                vec!["prod"],
                vec!["core"],
            )
            .await;
        let edge_b = context
            .spawn_cisco_with(
                "edge-b",
                DevicePersona::builtin("cisco_ios").expect("load cisco_ios test persona"),
                Vec::new(),
                vec!["core"],
            )
            .await;
        let edge_c = context
            .spawn_cisco_with(
                "edge-c",
                DevicePersona::builtin("cisco_ios").expect("load cisco_ios test persona"),
                vec!["prod"],
                Vec::new(),
            )
            .await;
        let response = context
            .post_json(
                "/api/exec/batch-execute",
                json!({
                    "command": "show clock",
                    "targets": ["edge-a", "edge-a"],
                    "groups": ["core"],
                    "tags": ["prod"],
                    "max_parallel": 3
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["targets"], json!(["edge-a", "edge-b", "edge-c"]));
        assert_eq!(body["result_summary"]["counts"]["total"], json!(3));
        assert_eq!(body["result_summary"]["counts"]["succeeded"], json!(3));
        assert_eq!(body["result_summary"]["counts"]["failed"], json!(0));
        assert_success_summary(body);
        let result_targets = body["results"]
            .as_array()
            .expect("batch results should be an array")
            .iter()
            .map(|result| result["target"].as_str().expect("result target"))
            .collect::<Vec<_>>();
        assert_eq!(result_targets, vec!["edge-a", "edge-b", "edge-c"]);
        for device in [&edge_a, &edge_b, &edge_c] {
            assert_eq!(command_attempts(&device.handle, "show clock"), 1);
        }
    });
}

#[test]
fn http_config_fetch_defaults_to_running_and_returns_normalized_content() {
    run_route_test(|context| async move {
        const RUNNING_CONFIG: &str = "Building configuration...\n\
! Last configuration change at 09:00:00 Mon Jul 20 2026\n\
hostname edge-1\n\
interface Ethernet1\n";

        let single = context
            .spawn_cisco_with(
                "edge-single",
                DevicePersona::builtin("cisco_ios")
                    .expect("load cisco_ios test persona")
                    .with_canned_reply("show running-config", RUNNING_CONFIG),
                Vec::new(),
                Vec::new(),
            )
            .await;
        let single_response = context
            .post_json(
                "/api/config/fetch",
                json!({
                    "include_normalized": true,
                    "connection": { "connection_name": single.connection_name.clone() }
                }),
            )
            .await;
        let single_body = single_response.assert_ok();
        assert_normalized_running_config(single_body, RUNNING_CONFIG);
        let single_snapshot_id = single_body["snapshot_id"]
            .as_str()
            .expect("single fetch should return a snapshot id");
        let single_snapshot = device_config_store::get_snapshot(single_snapshot_id)
            .await
            .expect("load single config snapshot")
            .expect("single config snapshot exists");
        assert_eq!(
            single_snapshot.summary.connection_name,
            single.connection_name
        );
        assert!(
            single_snapshot
                .content
                .contains("Last configuration change")
        );
        assert_eq!(command_attempts(&single.handle, "show running-config"), 1);

        let batch = context
            .spawn_cisco_with(
                "edge-batch",
                DevicePersona::builtin("cisco_ios")
                    .expect("load cisco_ios test persona")
                    .with_canned_reply("show running-config", RUNNING_CONFIG),
                Vec::new(),
                Vec::new(),
            )
            .await;
        let batch_response = context
            .post_json(
                "/api/config/batch-fetch",
                json!({
                    "include_normalized": true,
                    "targets": [batch.connection_name.clone()]
                }),
            )
            .await;
        let batch_body = batch_response.assert_ok();
        assert_eq!(batch_body["kind"], json!("running"));
        let result = assert_single_target_batch_success(batch_body, "edge-batch");
        assert_normalized_running_config(result, RUNNING_CONFIG);
        let batch_snapshot_id = result["snapshot_id"]
            .as_str()
            .expect("batch fetch should return a snapshot id");
        let batch_snapshot = device_config_store::get_snapshot(batch_snapshot_id)
            .await
            .expect("load batch config snapshot")
            .expect("batch config snapshot exists");
        assert_eq!(
            batch_snapshot.summary.connection_name,
            batch.connection_name
        );
        assert_eq!(command_attempts(&batch.handle, "show running-config"), 1);
    });
}

#[test]
fn http_batch_show_deduplicates_and_sorts_multiple_objects() {
    run_route_test(|context| async move {
        let edge_a = context.spawn_cisco("edge-a", FaultInjection::new()).await;
        let edge_b = context.spawn_cisco("edge-b", FaultInjection::new()).await;
        let response = context
            .post_json(
                "/api/show/batch-execute",
                json!({
                    "object": "",
                    "objects": ["version", "interfaces", "version"],
                    "no_parse": true,
                    "targets": ["edge-b", "edge-a"],
                    "max_parallel": 4
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_eq!(body["object"], json!("interfaces, version"));
        assert_eq!(body["targets"], json!(["edge-a", "edge-b"]));
        assert_eq!(body["result_summary"]["counts"]["total"], json!(4));
        assert_eq!(body["result_summary"]["counts"]["succeeded"], json!(4));
        assert_eq!(body["result_summary"]["counts"]["failed"], json!(0));
        assert_success_summary(body);
        let results = body["results"]
            .as_array()
            .expect("batch show results should be an array");
        assert_eq!(results.len(), 4);
        let identities = results
            .iter()
            .map(|result| {
                (
                    result["target"].as_str().expect("show result target"),
                    result["object"].as_str().expect("show result object"),
                    result["command"].as_str().expect("show result command"),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            identities,
            vec![
                ("edge-a", "interfaces", "show interfaces"),
                ("edge-a", "version", "show version"),
                ("edge-b", "interfaces", "show interfaces"),
                ("edge-b", "version", "show version"),
            ]
        );
        assert!(results.iter().all(|result| result["error"].is_null()));
        let mut edge_a_cursor = 0;
        let mut edge_b_cursor = 0;
        assert_next_commands_in_any_order(
            &edge_a.handle,
            &mut edge_a_cursor,
            &["show interfaces", "show version"],
        );
        assert_next_commands_in_any_order(
            &edge_b.handle,
            &mut edge_b_cursor,
            &["show interfaces", "show version"],
        );
    });
}

#[test]
fn http_interactive_retry_resumes_at_first_unfinished_step() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show inventory", 1),
            )
            .await;
        let response = context
            .post_json(
                "/api/interactive/execute",
                json!({
                    "content": multiline_interactive(),
                    "retry": {
                        "max_retries": 1,
                        "initial_backoff_ms": 0,
                        "max_backoff_ms": 0
                    },
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;

        let body = response.assert_ok();
        assert_success_summary(body);
        let outputs = body["outputs"]
            .as_array()
            .expect("interactive outputs should be an array");
        assert_eq!(outputs.len(), 3);
        assert!(
            outputs
                .iter()
                .all(|output| output["success"] == json!(true))
        );
        let mut command_cursor = 0;
        assert_eq!(
            business_command_delta(&device.handle, &mut command_cursor),
            vec![
                "show clock".to_string(),
                "show inventory".to_string(),
                "show inventory".to_string(),
                "show interfaces".to_string(),
            ]
        );
    });
}

#[test]
fn http_interactive_retry_exhaustion_stops_before_later_steps() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "edge-a",
                FaultInjection::new().with_disconnect_command("show inventory", 2),
            )
            .await;
        let response = context
            .post_json(
                "/api/interactive/execute",
                json!({
                    "content": multiline_interactive(),
                    "retry": retry_once_without_backoff(),
                    "connection": { "connection_name": device.connection_name }
                }),
            )
            .await;

        assert!(
            !response.status.is_success(),
            "retry-exhausted interactive unexpectedly succeeded: {}",
            response.body
        );
        assert!(
            response.body["error"]["message"]
                .as_str()
                .is_some_and(|error| !error.trim().is_empty()),
            "retry-exhausted interactive should return a useful error: {}",
            response.body
        );
        let mut cursor = 0;
        assert_next_commands(
            &device.handle,
            &mut cursor,
            &["show clock", "show inventory", "show inventory"],
        );
        assert_eq!(command_attempts(&device.handle, "show interfaces"), 0);
    });
}

#[test]
fn http_orchestration_expands_inline_controls_for_each_saved_target() {
    run_route_test(|context| async move {
        let target_a = context
            .spawn_cisco("control-a", FaultInjection::new())
            .await;
        let target_b = context
            .spawn_cisco("control-b", FaultInjection::new())
            .await;
        let operation = |command: &str| json!({"kind":"command", "mode":"Enable", "command":command, "timeout":10});
        let block = |name: &str, command: &str| {
            json!({
                "name":name, "fail_fast":true, "rollback_policy":"none", "steps":[{"run":operation(command)}]
            })
        };
        let plan = json!({"name":"control-plan", "stages":[{
            "name":"execute", "strategy":"serial", "jobs":[{
                "strategy":"serial", "targets":"{{ vars.targets }}",
                "action":{"kind":"tx_workflow", "workflow":{"name":"control-workflow", "fail_fast":true, "blocks":[
                    {"kind":"loop", "iterations":"vars.commands", "blocks":[
                        block("iteration-{{ loop.index }}", "{{ item }}")]},
                    {"kind":"choice", "branches":[{
                        "condition":"connection.name == 'control-a'", "blocks":[block("a", "show version")]
                    }], "else":[block("b", "show interfaces")]}
                ]}}
            }]
        }]});
        let mut cursor_a = 0;
        let mut cursor_b = 0;
        for selected_connection in [
            Value::Null,
            json!({"connection_name":target_a.connection_name}),
        ] {
            let response = context.post_json("/api/orchestrate", json!({
                "connection":selected_connection,
                "plan":plan,
                "plan_vars":{"targets":[target_a.connection_name,target_b.connection_name], "commands":["show clock","show inventory"]}
            })).await;
            let body = response.assert_ok();
            assert_eq!(body["orchestration_result"]["success"], true);
            assert_eq!(
                body["plan"]["stages"][0]["jobs"][0]["action"]["workflow"]["blocks"][0]["kind"],
                "loop"
            );
            assert!(
                body["plan"]["stages"][0]["jobs"][0]["action"]
                    .get("inline_template_context")
                    .is_none()
            );
            assert_next_commands(
                &target_a.handle,
                &mut cursor_a,
                &["show clock", "show inventory", "show version"],
            );
            assert_next_commands(
                &target_b.handle,
                &mut cursor_b,
                &["show clock", "show inventory", "show interfaces"],
            );
        }
    });
}

#[test]
fn parallel_orchestration_compensates_the_original_group_after_membership_changes() {
    use crate::interfaces::api::models::RecordLevel;
    use crate::orchestrator::{
        OrchestrationEventHook, execute_loaded_plan_with_events, resolve_plan,
    };
    run_route_test(|context| async move {
        let original = context
            .spawn_cisco_with(
                "before",
                DevicePersona::builtin("cisco_ios").unwrap(),
                vec![],
                vec!["lab"],
            )
            .await;
        let replacement = context.spawn_cisco("after", FaultInjection::new()).await;
        let operation = |command: &str| json!({"kind":"command", "mode":"Enable", "command":command, "timeout":10});
        let action = json!({"kind":"tx_workflow", "workflow":{"name":"test", "fail_fast":true, "blocks":[{
            "name":"check", "fail_fast":true, "rollback_policy":"per_step",
            "steps":[{"run":operation("show clock"), "rollback":operation("show version")}]
        }]}});
        let plan = serde_json::from_value(json!({
            "name":"parallel", "rollback_on_stage_failure":true,
            "stages":[{"name":"stage", "strategy":"parallel", "jobs":[
                {"name":"group", "strategy":"parallel", "target_groups":["lab"], "action":action},
                {"name":"fail", "strategy":"parallel", "max_parallel":1, "fail_fast":true,
                 "targets":["not-saved", "after"], "action":action}
            ]}]
        }))
        .unwrap();
        let plan = resolve_plan(plan).await.unwrap();
        let hook: OrchestrationEventHook = std::sync::Arc::new(|event| {
            Box::pin(async move {
                if event.details.as_ref().is_some_and(|details| {
                    details["rollback_scope"] == "stage_failure"
                        && details.get("target_index").is_none()
                }) {
                    db::inventory_store::upsert_group(
                        "lab",
                        &db::inventory_store::InventoryGroup {
                            name: "lab".into(),
                            description: None,
                            hosts: vec!["after".into()],
                        },
                    )
                    .await
                    .unwrap();
                }
            })
        });
        let result = execute_loaded_plan_with_events(
            &plan,
            &Default::default(),
            &crate::orchestrator::PlanContext::new(&defaults()),
            RecordLevel::KeyEventsOnly,
            Some(hook),
        )
        .await
        .unwrap();
        assert!(!result.success);
        assert_eq!(
            db::inventory_store::get_group("lab")
                .await
                .unwrap()
                .unwrap()
                .hosts,
            ["after"]
        );
        let jobs = &result.stages[0].jobs;
        assert_eq!(
            jobs[0].results[0].connection_name.as_deref(),
            Some("before")
        );
        assert!(jobs[0].results[0].compensation.as_ref().unwrap().success);
        assert_eq!(jobs[1].targets_failed, 1);
        assert_eq!(jobs[1].targets_skipped, 1);
        assert_eq!(command_attempts(&original.handle, "show clock"), 1);
        assert_eq!(command_attempts(&original.handle, "show version"), 1);
        assert_eq!(command_attempts(&replacement.handle, "show clock"), 0);
        assert_eq!(command_attempts(&replacement.handle, "show version"), 0);
    });
}

#[test]
fn http_orchestration_dry_run_rejects_empty_target_resolution() {
    run_route_test(|context| async move {
        let response = context
            .post_json(
                "/api/orchestrate",
                json!({
                    "dry_run":true,
                    "plan":{"name":"plan", "stages":[{"name":"stage", "strategy":"serial", "jobs":[{
                        "strategy":"serial", "target_tags":["nonexistent-tag"],
                        "action":{"kind":"tx_workflow", "workflow":{"name":"workflow", "blocks":[]}}
                    }]}]}
                }),
            )
            .await;
        assert!(!response.status.is_success());
        assert!(response.body.to_string().contains("resolved no targets"));
    });
}

#[test]
fn http_workflow_controls_expand_and_preserve_cross_iteration_rollback() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("control-target", FaultInjection::new())
            .await;
        let operation = |command: &str| json!({"kind":"command", "mode":"Enable", "command":command,"timeout":10});
        let workflow = json!({"name":"control-test","fail_fast":true,"blocks":[
            {"kind":"loop","name":"repeat","iterations":"vars.commands","item_variable":"action","blocks":[
                {"name":"iteration-{{ loop.index }}","fail_fast":true,"rollback_policy":"per_step","steps":[
                    {"run":operation("{{ action }}"),"rollback":operation("show version")}
                ]}
            ]},
            {"kind":"choice","name":"finish","branches":[
                {"condition":"false","blocks":[{"name":"{{ missing }}"}]},
                {"condition":"vars.fail","blocks":[
                {"name":"failure","fail_fast":true,"rollback_policy":"none","steps":[{"run":operation("make-error")}]}
            ]}],"else":[
                {"name":"verify","fail_fast":true,"rollback_policy":"none","steps":[{"run":operation("show interfaces")}]}
            ]}
        ]});
        let mut cursor = 0;
        for fail in [false, true] {
            let body = context.post_json("/api/tx/workflow",json!({
                "connection":{"connection_name":device.connection_name},
                "workflow":workflow,"workflow_vars":{"commands":["show clock","show inventory"],"fail":fail},
            })).await;
            let body = body.assert_ok();
            assert_eq!(body["tx_workflow_result"]["committed"], json!(!fail));
            assert_eq!(body["workflow"]["blocks"].as_array().unwrap().len(), 3);
            assert_eq!(body["workflow"]["blocks"][0]["name"], "iteration-1");
            assert_eq!(body["workflow"]["blocks"][1]["name"], "iteration-2");
            if fail {
                assert_eq!(body["tx_workflow_result"]["rollback_attempted"], true);
                assert_eq!(body["tx_workflow_result"]["rollback_succeeded"], true);
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &[
                        "show clock",
                        "show inventory",
                        "make-error",
                        "show version",
                        "show version",
                    ],
                );
            } else {
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &["show clock", "show inventory", "show interfaces"],
                );
            }
        }
        let invalid = context.post_json("/api/tx/workflow",json!({
            "connection":{"connection_name":device.connection_name},
            "dry_run":true,
            "workflow":{"name":"invalid","fail_fast":true,"blocks":[{"kind":"loop","iterations":"-1","blocks":[]}]}
        })).await;
        assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    });
}

#[test]
fn http_block_local_controls_preview_and_rollback_inside_one_transaction() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("block-controls", FaultInjection::new())
            .await;
        let op = |command: &str| json!({"kind":"command", "mode":"Enable", "command":command, "timeout":10});
        let workflow = json!({"name":"block-controls", "fail_fast":true, "blocks":[{
            "name":"single-transaction", "rollback_policy":"per_step", "fail_fast":true,
            "steps":[
                {"kind":"loop", "iterations":"vars.commands", "item_variable":"command", "steps":[
                    {"run":op("{{ command }}"), "rollback":op("show version")}
                ]},
                {"kind":"choice", "branches":[
                    {"condition":"vars.fail", "steps":[{"run":op("make-error")}]}
                ], "else":[{"run":op("show interfaces")}]}
            ]
        }]});
        let mut cursor = 0;
        for fail in [false, true] {
            let vars = json!({"commands":["show clock", "show inventory"], "fail":fail});
            let dry_run = context
                .post_json(
                    "/api/tx/workflow",
                    json!({
                        "connection":{"connection_name":device.connection_name},
                        "workflow":workflow, "workflow_vars":vars, "dry_run":true,
                    }),
                )
                .await;
            let preview = dry_run.assert_ok();
            assert_eq!(preview["workflow"]["blocks"].as_array().unwrap().len(), 1);
            assert_eq!(
                preview["workflow"]["blocks"][0]["steps"]
                    .as_array()
                    .unwrap()
                    .len(),
                3
            );
            assert_eq!(
                preview["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
                "show clock"
            );
            let response = context
                .post_json(
                    "/api/tx/workflow",
                    json!({
                        "connection":{"connection_name":device.connection_name},
                        "workflow":workflow, "workflow_vars":vars,
                    }),
                )
                .await;
            let result = response.assert_ok();
            assert_eq!(result["tx_workflow_result"]["committed"], !fail);
            assert_eq!(result["workflow"]["blocks"].as_array().unwrap().len(), 1);
            if fail {
                assert_eq!(result["tx_workflow_result"]["rollback_succeeded"], true);
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &[
                        "show clock",
                        "show inventory",
                        "make-error",
                        "show version",
                        "show version",
                    ],
                );
            } else {
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &["show clock", "show inventory", "show interfaces"],
                );
            }
        }
        let template_preview = context.post_json("/api/tx/workflow", json!({
            "connection":{"connection_name":device.connection_name}, "dry_run":true,
            "workflow":{"name":"template-reference", "fail_fast":true, "blocks":[{
                "tx_block_template_content":serde_json::to_string(&workflow["blocks"][0]).unwrap(),
                "tx_block_template_vars":{"commands":["show clock", "show inventory"], "fail":false}
            }]}
        })).await;
        let preview = template_preview.assert_ok();
        assert_eq!(preview["workflow"]["blocks"].as_array().unwrap().len(), 1);
        assert_eq!(
            preview["workflow"]["blocks"][0]["steps"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            preview["workflow"]["blocks"][0]["steps"][1]["run"]["command"],
            "show inventory"
        );
    });
}

fn integration_block(command: &str) -> Value {
    json!({"name":"read", "fail_fast":true, "rollback_policy":"none",
        "steps":[{"run":{"kind":"command","mode":"Enable","command":command,"timeout":10}}]})
}

async fn submit_workflow(
    client: &super::inventory_tests::Client,
    blocks: Vec<Value>,
) -> (Value, Value) {
    let workflow = json!({"name":"test", "fail_fast":true, "blocks":blocks});
    db::content_store::Content::TxWorkflow
        .create("test", &workflow.to_string())
        .await
        .unwrap();
    let publication = serde_json::from_value(json!({
        "description":"Test", "risk":"read_only", "allow_submit":true,"parameters":{}
    }))
    .unwrap();
    let (id, revision) = db::workflow_catalog::set_publication("test", Some(&publication))
        .await
        .unwrap();
    let inventory = client.get("/api/integrations/v1/connections").await;
    let target = &inventory["items"][0];
    let plan = client
        .call(
            "POST",
            "/api/integrations/v1/workflow-plans",
            json!({
                "workflow_id":id,"workflow_revision":revision,
                "targets":[{"connection_id":target["connection_id"],"revision":target["revision"]}]
            }),
            StatusCode::OK,
        )
        .await;
    assert_eq!(plan["can_submit"], true, "{plan}");
    let body = json!({"plan_id":plan["plan_id"]});
    let receipt = client
        .submit("terminal", body.clone(), StatusCode::ACCEPTED)
        .await;
    (body, receipt)
}

#[test]
fn workflow_run_resumes_accepted_snapshot_once_without_client_or_raw_results() {
    use super::inventory_tests::Client;
    use crate::application::workflow_runs;
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("workflow-target", FaultInjection::new())
            .await;
        let client = Client::login().await;
        let (body, receipt) = submit_workflow(&client, vec![integration_block("show clock")]).await;
        drop(client);
        let mut cursor = 0;
        assert_next_commands(&device.handle, &mut cursor, &[]);
        sqlx::query("UPDATE workflow_plans SET expires_at = 0")
            .execute(db::pool())
            .await
            .unwrap();
        workflow_runs::recover().await.unwrap();
        let (first, second) = tokio::join!(
            workflow_runs::process_next(&context.state),
            workflow_runs::process_next(&context.state)
        );
        assert_ne!(first.unwrap(), second.unwrap());
        let client = Client::login().await;
        let detail = client
            .get(&format!(
                "/api/tasks/{}",
                receipt["task_id"].as_str().unwrap()
            ))
            .await;
        assert_eq!(detail["status"], "success", "{detail}");
        assert_eq!(detail["result_summary"]["counts"]["succeeded"], 1);
        assert_eq!(detail["events"][2]["seq"], 3);
        assert!(!detail.to_string().contains("show clock"));
        let path = format!(
            "/api/integrations/v1/tasks/{}",
            receipt["task_id"].as_str().unwrap()
        );
        let completed = client.get(&path).await;
        assert_eq!(completed["targets"][0]["counts"]["succeeded"], 1);
        assert_eq!(
            completed["events"][2]["progress"]["steps"][0]["execution"],
            "succeeded"
        );
        assert_eq!(completed["events"][3]["stage"], "success");
        let late = client
            .call(
                "POST",
                &format!("{path}/cancel"),
                Value::Null,
                StatusCode::OK,
            )
            .await;
        assert_eq!(late["status"], "success");
        assert_eq!(completed, client.get(&path).await);
        assert_eq!(
            client.submit("terminal", body, StatusCode::ACCEPTED).await,
            receipt
        );
        workflow_runs::recover().await.unwrap();
        assert!(!workflow_runs::process_next(&context.state).await.unwrap());
        assert_next_commands(&device.handle, &mut cursor, &["show clock"]);
        let cleared: bool = sqlx::query_scalar("SELECT snapshot IS NULL FROM workflow_plans")
            .fetch_one(db::pool())
            .await
            .unwrap();
        assert!(cleared);
    });
}

#[test]
fn workflow_task_cancels_at_block_boundary_and_reports_completed_steps() {
    use super::inventory_tests::Client;
    use crate::application::workflow_runs;
    use std::time::Duration;
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco(
                "workflow-target",
                FaultInjection::new().with_command_delay(Duration::from_millis(300)),
            )
            .await;
        let client = Client::login().await;
        let (_, receipt) = submit_workflow(
            &client,
            vec![
                integration_block("show clock"),
                integration_block("show inventory"),
            ],
        )
        .await;
        let path = format!(
            "/api/integrations/v1/tasks/{}",
            receipt["task_id"].as_str().unwrap()
        );
        let cancel = format!("{path}/cancel");
        let worker = workflow_runs::process_next(&context.state);
        tokio::pin!(worker);
        tokio::select! {
            result = &mut worker => panic!("worker finished before cancellation: {result:?}"),
            _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("first block did not start"),
            _ = async {
                while command_attempts(&device.handle, "show clock") == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => (),
        }
        for _ in 0..2 {
            let result = client
                .call("POST", &cancel, Value::Null, StatusCode::ACCEPTED)
                .await;
            assert_eq!(result["status"], "cancelling");
        }
        let pending = client.get(&path).await;
        assert_eq!(pending["status"], "cancelling");
        assert_eq!(pending["next_seq"], 3);
        assert!(worker.await.unwrap());
        let result = client.get(&format!("{path}?after_seq=3")).await;
        assert_eq!(result["status"], "cancelled");
        assert_eq!(result["outcome"], "partial_success");
        assert_eq!(
            result["targets"][0]["counts"],
            json!({
                "total":2, "succeeded":1, "failed":0, "skipped":1, "pending":0, "unknown":0
            })
        );
        assert_eq!(result["events"][0]["progress"]["block"], 1);
        assert_eq!(
            result["events"][0]["progress"]["steps"][0]["execution"],
            "succeeded"
        );
        assert_eq!(result["events"][1]["stage"], "cancelled");
        assert_eq!(command_attempts(&device.handle, "show clock"), 1);
        assert_eq!(command_attempts(&device.handle, "show inventory"), 0);
        assert!(!result.to_string().contains("show clock"));
    });
}

#[test]
fn workflow_task_reports_partial_failure_and_skips_remaining_blocks() {
    use super::inventory_tests::Client;
    use crate::application::workflow_runs;
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("workflow-target", FaultInjection::new())
            .await;
        let client = Client::login().await;
        let (_, receipt) = submit_workflow(
            &client,
            vec![
                integration_block("show clock"),
                integration_block("make-error"),
                integration_block("show inventory"),
            ],
        )
        .await;
        assert!(workflow_runs::process_next(&context.state).await.unwrap());
        let path = format!(
            "/api/integrations/v1/tasks/{}",
            receipt["task_id"].as_str().unwrap()
        );
        let result = client.get(&path).await;
        assert_eq!(result["status"], "failed");
        assert_eq!(result["outcome"], "partial_success");
        assert_eq!(result["targets"][0]["reason"], "block_failed");
        assert_eq!(
            result["targets"][0]["counts"],
            json!({
                "total":3, "succeeded":1, "failed":1, "skipped":1, "pending":0, "unknown":0
            })
        );
        assert_eq!(
            result["events"][3]["progress"]["steps"][0]["execution"],
            "failed"
        );
        assert!(!result.to_string().contains("make-error"));
        assert_next_commands(&device.handle, &mut 0, &["show clock", "make-error"]);
    });
}

#[test]
fn workflow_task_preserves_cross_block_rollback() {
    use super::inventory_tests::Client;
    use crate::application::workflow_runs;
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("workflow-target", FaultInjection::new())
            .await;
        let client = Client::login().await;
        let mut first = integration_block("show clock");
        first["rollback_policy"] = json!("per_step");
        first["steps"][0]["rollback"] =
            json!({"kind":"command","mode":"Enable","command":"show version"});
        let (_, receipt) =
            submit_workflow(&client, vec![first, integration_block("make-error")]).await;
        assert!(workflow_runs::process_next(&context.state).await.unwrap());
        let path = format!(
            "/api/integrations/v1/tasks/{}",
            receipt["task_id"].as_str().unwrap()
        );
        let result = client.get(&path).await;
        assert_eq!(result["status"], "failed");
        assert_eq!(
            result["events"][2]["progress"]["steps"][0]["rollback"],
            "succeeded"
        );
        assert!(!result.to_string().contains("show version"));
        assert_next_commands(
            &device.handle,
            &mut 0,
            &["show clock", "make-error", "show version"],
        );
    });
}

#[test]
fn http_single_block_workflow_preserves_results_rollback_and_recording() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("workflow-target", FaultInjection::new())
            .await;
        let command = |text: &str| {
            json!({
                "kind": "command", "mode": "Enable", "command": text, "timeout": 10
            })
        };
        let mut cursor = 0;
        for fail in [false, true] {
            let second_command = if fail { "make-error" } else { "show inventory" };
            let response = context.post_json("/api/tx/workflow", json!({
                "connection": { "connection_name": device.connection_name },
                "record_level": "full",
                "workflow": {
                    "name": "single-block",
                    "fail_fast": true,
                    "blocks": [{
                        "name": "precheck",
                        "rollback_policy": "per_step",
                        "fail_fast": true,
                        "steps": [
                            { "run": command("show clock"), "rollback": command("show version") },
                            { "run": command(second_command), "rollback": null }
                        ]
                    }]
                }
            })).await;
            let body = response.assert_ok();
            assert_eq!(body["result_summary"]["operation"], json!("tx_workflow"));
            assert_eq!(body["result_summary"]["success"], json!(!fail));
            let result = &body["tx_workflow_result"];
            assert_eq!(result["committed"], json!(!fail));
            assert_eq!(result["block_results"].as_array().unwrap().len(), 1);
            let block = &result["block_results"][0];
            assert_eq!(block["block_name"], json!("precheck"));
            assert_eq!(block["committed"], json!(!fail));
            assert_eq!(block["rollback_attempted"], json!(fail));
            assert_eq!(block["step_results"].as_array().unwrap().len(), 2);
            if fail {
                assert_eq!(block["failed_step"], json!(1));
                assert_eq!(block["rollback_succeeded"], json!(true));
                assert_eq!(
                    block["step_results"][0]["rollback_state"],
                    json!("succeeded")
                );
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &["show clock", "make-error", "show version"],
                );
            } else {
                assert_next_commands(
                    &device.handle,
                    &mut cursor,
                    &["show clock", "show inventory"],
                );
            }
            let recording = body["recording_jsonl"]
                .as_str()
                .expect("workflow recording");
            assert!(recording.contains("tx_workflow_started"));
            assert!(recording.contains("tx_workflow_finished"));
        }
        let history = context.get_json("/api/session-history?limit=10").await;
        let rows = history.assert_ok().as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row["operation"] == json!("tx_workflow"))
        );
    });
}

#[test]
fn http_workflow_resolves_saved_block_templates_and_previews_without_execution() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("workflow-template-target", FaultInjection::new())
            .await;
        context.post_json("/api/tx-block-templates", json!({
            "name": "precheck",
            "content": json!({
                "name": "template-block", "rollback_policy": "none", "fail_fast": true,
                "steps": [{"run": {
                    "kind": "command", "mode": "Enable", "command": "show {{ object }}", "timeout": 10
                }, "rollback": null}]
            }).to_string()
        })).await.assert_ok();
        let response = context
            .post_json(
                "/api/tx/workflow",
                json!({
                    "connection": { "connection_name": device.connection_name },
                    "dry_run": true,
                    "workflow": {
                        "name": "preview", "fail_fast": true,
                        "blocks": [{
                            "name": "resolved-block",
                            "tx_block_template_name": "precheck",
                            "tx_block_template_vars": {"object": "version"}
                        }]
                    }
                }),
            )
            .await;
        let body = response.assert_ok();
        assert_eq!(
            body["workflow"]["blocks"][0]["name"],
            json!("resolved-block")
        );
        assert_eq!(
            body["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            json!("show version")
        );
        assert_eq!(body["result_summary"]["outcome"], json!("dry_run"));
        assert!(body["tx_workflow_result"].is_null());
        assert!(device.handle.received_commands().is_empty());
    });
}

#[test]
fn template_aliases_are_masked_without_loading_shadowed_connections() {
    run_route_test(|context| async move {
        sqlx::query("INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms) VALUES ('peer',?,1,1),('device',NULL,1,1)")
            .bind(&context.credential_id).execute(db::pool()).await.unwrap();
        let vars = json!({"alias":"peer.password", "copy":"alias", "devices":[{"name":"edge"}]});
        let content =
            "{% for device in vars.devices %}{{ device.name }}{% endfor %} {{ vars.copy }}";
        for route in ["/api/render", "/api/template/execute"] {
            let response = context
                .post_json(
                    route,
                    json!({"template_content": content, "vars": vars, "dry_run":true}),
                )
                .await;
            let body = response.assert_ok();
            assert!(!body.to_string().contains(DEFAULT_PASSWORD));
            assert_eq!(body["rendered_commands"], "edge ******");
        }
        let response = context.post_json("/api/tx/workflow", json!({
            "dry_run":true, "workflow_vars":vars,
            "workflow":{"name":"alias", "fail_fast":true,"blocks":[{"name":"demo", "fail_fast":true,"rollback_policy":"none",
                "steps":[{"run":{"kind":"command","mode":"User","command":"show {{ vars.alias }}"}}]}]}
        })).await;
        let body = response.assert_ok();
        assert!(!body.to_string().contains(DEFAULT_PASSWORD));
        assert_eq!(
            body["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            "show ******"
        );
    });
}

#[test]
fn orchestration_masks_plan_and_block_aliases_in_results_and_saved_recordings() {
    run_route_test(|context| async move {
        let device = context
            .spawn_cisco("alias-target", FaultInjection::new())
            .await;
        let peer = create_credential(&DeviceCredentialInput {
            name: "peer-login".into(),
            username: "admin".into(),
            password: Some("clock".into()),
            ..Default::default()
        })
        .unwrap();
        let other = create_credential(&DeviceCredentialInput {
            name: "other-login".into(),
            username: "admin".into(),
            password: Some("inventory".into()),
            ..Default::default()
        })
        .unwrap();
        sqlx::query("INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms) VALUES ('peer',?,1,1),('other',?,1,1)")
            .bind(peer.id).bind(other.id).execute(db::pool()).await.unwrap();
        let block = json!({"name":"nested", "fail_fast":true, "rollback_policy":"none", "steps":[{
            "run":{"kind":"command", "mode":"Enable", "command":"show {{ vars.local }}"}
        }]});
        let response = context.post_json("/api/orchestrate", json!({
            "record_level":"full", "plan_vars":{"alias":"peer.password"},
            "plan":{"name":"plan", "stages":[{"name":"stage", "strategy":"parallel", "jobs":[{
                "strategy":"parallel", "targets":[device.connection_name],
                "action":{"kind":"tx_workflow", "workflow":{"name":"workflow", "fail_fast":true, "blocks":[
                    {"name":"inline", "fail_fast":true, "rollback_policy":"none", "steps":[{
                        "run":{"kind":"command", "mode":"Enable", "command":"show {{ vars.alias }}"}
                    }]},
                    {"tx_block_template_content":block.to_string(), "tx_block_template_vars":{"local":"other.password"}}
                ]}}
            }]}]}
        })).await;
        let body = response.assert_ok();
        assert_eq!(body["orchestration_result"]["success"], true);
        assert_next_commands(&device.handle, &mut 0, &["show clock", "show inventory"]);
        let history = context.get_json("/api/session-history?limit=10").await;
        let id = history.assert_ok()[0]["id"].as_str().unwrap();
        let detail = context
            .get_json(&format!("/api/session-history/{id}"))
            .await;
        for value in [body, detail.assert_ok()] {
            let text = value.to_string();
            assert!(!text.contains("show clock"));
            assert!(!text.contains("show inventory"));
            assert!(text.contains("show ******"));
        }
    });
}

#[test]
fn http_workflow_preview_masks_saved_block_variables_and_keeps_dry_run_unchanged() {
    run_route_test(|context| async move {
        for name in ["short-token", "long-token"] {
            context.post_json("/api/tx-block-templates", json!({
                "name":name,
                "content":json!({
                    "name":name, "fail_fast":true, "rollback_policy":"per_step",
                    "steps":[{
                        "run":{"kind":"command", "mode":"User", "command":"send {{ vars.api_token }}",
                            "interaction":{"prompts":[{"patterns":["Confirm:"], "response":"{{ vars.api_token }}"}]}},
                        "rollback":{"kind":"command", "mode":"User", "command":"undo {{ vars.api_token }}"}
                    }]
                }).to_string()
            })).await.assert_ok();
        }
        let mut request = json!({
            "connection":{"host":"192.0.2.10", "credential_id":context.credential_id, "device_profile":"linux"},
            "dry_run":true,
            "workflow":{"name":"preview", "fail_fast":true, "blocks":[
                {"tx_block_template_name":"short-token", "tx_block_template_vars":{"api_token":"private-value"}},
                {"tx_block_template_name":"long-token", "tx_block_template_vars":{"api_token":"private-value-long"}}
            ]}
        });
        let ordinary = context.post_json("/api/tx/workflow", request.clone()).await;
        assert_eq!(
            ordinary.assert_ok()["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
            "send private-value"
        );
        request["preview_commands"] = json!(true);
        let preview = context.post_json("/api/tx/workflow", request).await;
        let body = preview.assert_ok();
        for block in body["workflow"]["blocks"].as_array().unwrap() {
            assert_eq!(block["steps"][0]["run"]["command"], "send ******");
            assert_eq!(
                block["steps"][0]["run"]["interaction"]["prompts"][0]["response"],
                "******"
            );
            assert_eq!(block["steps"][0]["rollback"]["command"], "undo ******");
        }
        assert!(!body.to_string().contains("private-value"));
        assert!(
            context
                .get_json("/api/session-history?limit=10")
                .await
                .assert_ok()
                .as_array()
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn http_orchestration_preview_preserves_types_when_tokens_and_passwords_match_them() {
    run_route_test(|context| async move {
        for password in ["preview-login", "command", "User"] {
            let credential = create_credential(&DeviceCredentialInput {
                name: format!("preview-{password}"),
                username: "admin".into(),
                password: Some(password.into()),
                ..Default::default()
            })
            .unwrap();
            save_connection(
                "preview-target",
                &SavedConnection {
                    host: Some("192.0.2.10".into()),
                    credential_id: Some(credential.id),
                    device_profile: Some("linux".into()),
                    enabled: true,
                    port: Some(22),
                    connect_timeout_secs: None,
                    device_model: None,
                    software_version: None,
                    serial_number: None,
                    ssh_security: None,
                    linux_shell_flavor: None,
                    output_encoding: Default::default(),
                    labels: Vec::new(),
                    groups: Vec::new(),
                    vars: json!({}),
                },
            )
            .unwrap();
            let response = context.post_json("/api/orchestrate", json!({
                "dry_run":true, "preview_commands":true, "plan_vars":{"api_token":"command"},
                "plan":{"name":"preview", "stages":[{"name":"stage", "strategy":"serial", "jobs":[{
                    "name":"job", "strategy":"parallel", "targets":["preview-target"],
                    "action":{"kind":"tx_workflow", "workflow":{"name":"workflow", "fail_fast":true, "blocks":[{
                        "name":"block", "fail_fast":true, "rollback_policy":"none", "steps":[{
                            "run":{"kind":"command", "mode":"User", "multiline_mode":"whole",
                                "command":"echo {{ vars.api_token }}", "interaction":{"prompts":[{
                                    "patterns":["Password:"], "response":password
                                }]}}
                        }]
                    }]}}
                }]}]}
            })).await;
            let body = response.assert_ok();
            let run = &body["rendered_workflows"][0]["workflow"]["blocks"][0]["steps"][0]["run"];
            assert_eq!(run["kind"], "command");
            assert_eq!(run["mode"], "User");
            assert_eq!(run["multiline_mode"], "whole");
            assert_eq!(
                run["command"],
                if password == "command" {
                    "echo ***"
                } else {
                    "echo ******"
                }
            );
            assert_eq!(run["interaction"]["prompts"][0]["response"], "***");
            assert_eq!(
                body["plan"]["stages"][0]["jobs"][0]["action"]["kind"],
                "tx_workflow"
            );
        }
    });
}

#[test]
fn http_workflow_dry_run_rejects_empty_workflows_and_invalid_blocks() {
    run_route_test(|context| async move {
        for blocks in [
            json!([]),
            json!([{
                "name": "empty-block", "rollback_policy": "none", "fail_fast": true, "steps": []
            }]),
        ] {
            let response = context
                .post_json(
                    "/api/tx/workflow",
                    json!({
                        "dry_run": true,
                        "workflow": {"name": "invalid", "fail_fast": true, "blocks": blocks}
                    }),
                )
                .await;
            assert_eq!(
                response.status,
                StatusCode::BAD_REQUEST,
                "{}",
                response.body
            );
        }
    });
}
