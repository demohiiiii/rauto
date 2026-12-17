use super::{AppState, build_web_app, tests::web_test_defaults};
use crate::IntegrationGrpcConfig;
use crate::infrastructure::db;
use netfact_protocol::agent::v1::{
    AgentInfoRequest, AgentInfoResponse, ConnectionMeta, CreateBackupRequest,
    DeleteConnectionRequest, DeviceCredential, ExecuteCommandRequest, GetCredentialRequest,
    ListConnectionsRequest, ListCredentialsRequest,
    agent_task_service_client::AgentTaskServiceClient,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek};
use std::time::Duration;
use tokio::net::TcpListener;
use tonic::{Code, Request, Status, transport::Channel};

const FULL: &str = "redact-integration-bearer";
const BASIC: &str = "redact-inventory-only";
const PASSWORD: &str = "redact-web-password";

fn client_entry(id: &str, token: &str, scopes: &[&str]) -> Value {
    json!({
        "id":id, "token_sha256":hex::encode(Sha256::digest(token)), "scopes":scopes,
        "expires_at":"2099-01-01T00:00:00Z"
    })
}

fn config() -> IntegrationGrpcConfig {
    let mut expired = client_entry("expired", "expired", &["inventory.read"]);
    expired["expires_at"] = json!("2000-01-01T00:00:00Z");
    let file = json!({"clients":[
        client_entry("netterm-east", FULL, &["inventory.read", "credentials.metadata.read"]),
        client_entry("viewer", BASIC, &["inventory.read"]),
        client_entry("no-inventory", "no-inventory", &["credentials.metadata.read"]),
        expired
    ]});
    IntegrationGrpcConfig::from_json(file.to_string().as_bytes()).unwrap()
}

#[test]
fn integration_grpc_config_rejects_invalid_clients_without_exposing_values() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("redact-filename");
    let missing = IntegrationGrpcConfig::from_file(&path).err().unwrap();
    assert!(!missing.to_string().contains("redact-"));
    let entry = client_entry("one", FULL, &["inventory.read"]);
    let mut invalid = vec![
        json!({"clients":[]}),
        json!({"clients":[entry],"unknown":"redact-extra"}),
        json!({"clients":[entry,client_entry("one", BASIC, &["inventory.read"])]}),
        json!({"clients":[entry,client_entry("two", FULL, &["inventory.read"])]}),
    ];
    for (field, value) in [
        ("id", json!("")),
        ("id", json!("redact-\n")),
        ("token_sha256", json!("")),
        ("token_sha256", json!("redact-invalid")),
        ("token_sha256", json!("AB".repeat(32))),
        ("token_sha256", json!(hex::encode(Sha256::digest(b"")))),
        ("scopes", json!([])),
        ("scopes", json!(["redact-unknown"])),
        ("scopes", json!(["inventory.read", "inventory.read"])),
        ("expires_at", json!("redact-expiry")),
        ("token", json!(FULL)),
    ] {
        let mut bad = entry.clone();
        bad[field] = value;
        invalid.push(json!({"clients":[bad]}));
    }
    for file in invalid {
        std::fs::write(&path, file.to_string())?;
        let error = IntegrationGrpcConfig::from_file(&path).err().unwrap();
        assert!(!format!("{error} {error:?}").contains("redact-"));
    }
    Ok(())
}

struct Service {
    base: String,
    client: AgentTaskServiceClient<Channel>,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
    _guard: db::TestDbPathGuard,
    root: tempfile::TempDir,
}

impl Service {
    async fn start(config: Option<IntegrationGrpcConfig>) -> anyhow::Result<Self> {
        let root = tempfile::tempdir()?;
        let guard = db::override_test_db_path(root.path().join("rauto.db"));
        db::init().await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let app = build_web_app(AppState::new(web_test_defaults()), PASSWORD, config);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let channel = Channel::from_shared(base.clone())?
            .timeout(Duration::from_secs(10))
            .connect()
            .await?;
        Ok(Self {
            base,
            client: AgentTaskServiceClient::new(channel),
            server,
            _guard: guard,
            root,
        })
    }

    async fn stop(self) {
        self.server.abort();
        let _ = self.server.await;
        db::close_test_db(&db::db_path()).await;
    }
}

fn authorized<Input>(message: Input, token: &str) -> Request<Input> {
    let mut request = Request::new(message);
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

fn check_error(status: Status, expected: Code) -> String {
    assert_eq!(status.code(), expected);
    assert!(!format!("{status:?}").contains("redact-"));
    assert!(status.metadata().contains_key("x-rauto-error-code"));
    let trace = status
        .metadata()
        .get("x-rauto-trace-id")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(trace.len(), 32);
    trace.to_owned()
}

async fn seed() -> anyhow::Result<()> {
    sqlx::raw_sql(r#"
        INSERT INTO device_credentials(id,name,username,password_ref,auth_type,created_at_ms,updated_at_ms)
        VALUES ('cred-east','East','ops','','agent',1,1),('unused','unused','redact-unused','redact-ref','password',1,1),
               ('hidden','hidden','redact-hidden','redact-ref','password',1,1);
        INSERT INTO connections(name,host,port,credential_id,enabled,created_at_ms,updated_at_ms)
        VALUES ('core-b','192.0.2.11',22,'cred-east',1,1,1),('core-a',' 192.0.2.10 ',22,'cred-east',1,1,1),
               ('lab-c','192.0.2.12',22,NULL,1,1,1),('disabled','192.0.2.13',22,'hidden',0,1,1),
               ('incomplete','192.0.2.14',NULL,'hidden',1,1,1),('blank','   ',22,'hidden',1,1,1);
        UPDATE connections SET vars_json='{"password":"redact-var"}';
    "#).execute(db::pool()).await?;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_disabled_by_default() -> anyhow::Result<()> {
    let mut service = Service::start(None).await?;
    let result = service
        .client
        .get_agent_info(authorized(AgentInfoRequest {}, FULL))
        .await;
    assert!(result.is_err());
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()?
        .post(format!(
            "{}/netfact.agent.v1.AgentTaskService/GetAgentInfo",
            service.base
        ))
        .send()
        .await?;
    assert_eq!(response.status(), 404);
    assert!(!response.headers().contains_key("grpc-status"));
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_reports_expired_and_invalid_deadlines() -> anyhow::Result<()> {
    let app = crate::interfaces::grpc::routes(config());
    let mut client = AgentTaskServiceClient::new(app);
    let mut expired = authorized(ListConnectionsRequest {}, FULL);
    expired.set_timeout(Duration::ZERO);
    let error = client.list_connections(expired).await.unwrap_err();
    assert_eq!(
        error.metadata().get("x-rauto-error-code").unwrap(),
        "deadline_exceeded"
    );
    check_error(error, Code::DeadlineExceeded);

    let mut invalid = authorized(AgentInfoRequest {}, BASIC);
    invalid.metadata_mut().insert("grpc-timeout", "1s".parse()?);
    check_error(
        client.get_agent_info(invalid).await.unwrap_err(),
        Code::InvalidArgument,
    );

    let mut valid = authorized(AgentInfoRequest {}, BASIC);
    valid.set_timeout(Duration::from_secs(1));
    assert_eq!(
        client
            .get_agent_info(valid)
            .await?
            .into_inner()
            .capabilities,
        ["inventory.read"]
    );
    Ok(())
}

#[tokio::test]
async fn integration_grpc_http_and_grpc_share_port_but_not_authorization() -> anyhow::Result<()> {
    let mut service = Service::start(Some(config())).await?;
    let client = &mut service.client;
    let http = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .timeout(Duration::from_secs(10))
        .build()?;
    let inventory = format!("{}/api/integrations/v1/connections", service.base);
    let unauthorized = http.get(&inventory).bearer_auth(FULL).send().await?;
    assert_eq!(unauthorized.status(), 401);
    let login = http
        .post(format!("{}/api/auth/login", service.base))
        .json(&json!({"password":PASSWORD}))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(login.version(), reqwest::Version::HTTP_11);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()?
        .split(';')
        .next()
        .unwrap();
    let page = http
        .get(inventory)
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(page["scope_id"], "web_inventory_v1");
    let mut cookie_only = Request::new(AgentInfoRequest {});
    cookie_only.metadata_mut().insert("cookie", cookie.parse()?);
    let mut api_key = Request::new(AgentInfoRequest {});
    api_key.metadata_mut().insert("x-api-key", FULL.parse()?);
    let mut duplicate = authorized(AgentInfoRequest {}, FULL);
    duplicate
        .metadata_mut()
        .append("authorization", format!("Bearer {BASIC}").parse()?);
    for request in [
        Request::new(AgentInfoRequest {}),
        cookie_only,
        api_key,
        duplicate,
        authorized(AgentInfoRequest {}, "wrong"),
        authorized(AgentInfoRequest {}, "expired"),
        authorized(AgentInfoRequest {}, PASSWORD),
        authorized(AgentInfoRequest {}, "agent-token"),
    ] {
        check_error(
            client.get_agent_info(request).await.unwrap_err(),
            Code::Unauthenticated,
        );
    }
    check_error(
        client
            .list_connections(ListConnectionsRequest {})
            .await
            .unwrap_err(),
        Code::Unauthenticated,
    );
    check_error(
        client
            .list_credentials(ListCredentialsRequest {})
            .await
            .unwrap_err(),
        Code::Unauthenticated,
    );
    check_error(
        client
            .get_agent_info(authorized(AgentInfoRequest {}, "no-inventory"))
            .await
            .unwrap_err(),
        Code::PermissionDenied,
    );
    check_error(
        client
            .list_connections(authorized(ListConnectionsRequest {}, "no-inventory"))
            .await
            .unwrap_err(),
        Code::PermissionDenied,
    );
    for token in [BASIC, "no-inventory"] {
        check_error(
            client
                .list_credentials(authorized(ListCredentialsRequest {}, token))
                .await
                .unwrap_err(),
            Code::PermissionDenied,
        );
    }
    for (token, capabilities) in [
        (BASIC, vec!["inventory.read".into()]),
        (
            FULL,
            vec!["inventory.read".into(), "credentials.metadata.read".into()],
        ),
    ] {
        let info = client
            .get_agent_info(authorized(AgentInfoRequest {}, token))
            .await?
            .into_inner();
        assert_eq!(
            info,
            AgentInfoResponse {
                name: "rauto".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                capabilities,
                ..Default::default()
            }
        );
    }
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_shared_credential_is_visible_only_with_both_scopes() -> anyhow::Result<()>
{
    let mut service = Service::start(Some(config())).await?;
    let client = &mut service.client;
    assert!(
        client
            .list_connections(authorized(ListConnectionsRequest {}, FULL))
            .await?
            .into_inner()
            .connections
            .is_empty()
    );
    assert!(
        client
            .list_credentials(authorized(ListCredentialsRequest {}, FULL))
            .await?
            .into_inner()
            .credentials
            .is_empty()
    );
    seed().await?;
    let basic = client
        .list_connections(authorized(ListConnectionsRequest {}, BASIC))
        .await?
        .into_inner()
        .connections;
    let mut expected = vec![];
    for (name, host) in [
        ("core-a", "192.0.2.10"),
        ("core-b", "192.0.2.11"),
        ("lab-c", "192.0.2.12"),
    ] {
        expected.push(ConnectionMeta {
            name: name.into(),
            host: host.into(),
            port: 22,
            ..Default::default()
        });
    }
    assert_eq!(basic, expected);
    for item in &mut expected[..2] {
        item.credential_id = "cred-east".into();
        item.credential_name = "East".into();
    }
    let connections = client
        .list_connections(authorized(ListConnectionsRequest {}, FULL))
        .await?
        .into_inner()
        .connections;
    assert_eq!(connections, expected);
    let credentials = client
        .list_credentials(authorized(ListCredentialsRequest {}, FULL))
        .await?
        .into_inner()
        .credentials;
    assert_eq!(
        credentials,
        vec![DeviceCredential {
            id: "cred-east".into(),
            name: "East".into(),
            username: "ops".into(),
            auth_type: "agent".into(),
            ..Default::default()
        }]
    );
    let usernames = connections
        .iter()
        .map(|connection| {
            credentials
                .iter()
                .find(|credential| credential.id == connection.credential_id)
                .map(|credential| credential.username.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(usernames, [Some("ops"), Some("ops"), None]);
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_batches_only_distinct_visible_credentials() -> anyhow::Result<()> {
    let mut service = Service::start(Some(config())).await?;
    sqlx::raw_sql(
        "WITH RECURSIVE numbers(num) AS (
             VALUES (0) UNION ALL SELECT num + 1 FROM numbers WHERE num < 513
         )
         INSERT INTO device_credentials(id,name,username,password_ref,auth_type,created_at_ms,updated_at_ms)
         SELECT printf('id-%03d',num),printf('user-%03d',num),'ops','','agent',1,1 FROM numbers;
         INSERT INTO connections(name,host,port,credential_id,created_at_ms,updated_at_ms)
         SELECT name || suffix, CASE WHEN id = 'id-513' THEN char(9, 12288) ELSE '192.0.2.10' END,
                22,id,1,1 FROM device_credentials CROSS JOIN (SELECT '-a' AS suffix UNION ALL SELECT '-b');",
    )
    .execute(db::pool())
    .await?;
    let credentials = service
        .client
        .list_credentials(authorized(ListCredentialsRequest {}, FULL))
        .await?
        .into_inner()
        .credentials;
    assert_eq!(credentials.len(), 513);
    for (index, item) in credentials.iter().enumerate() {
        assert_eq!(item.id, format!("id-{index:03}"));
    }
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_has_no_management_execution_or_backup_routes() -> anyhow::Result<()> {
    let mut service = Service::start(Some(config())).await?;
    seed().await?;
    let client = &mut service.client;
    let output = service.root.path().join("never-created.tar.gz");
    for error in [
        client
            .delete_connection(authorized(
                DeleteConnectionRequest {
                    name: "core-a".into(),
                },
                FULL,
            ))
            .await
            .unwrap_err(),
        client
            .get_credential(authorized(
                GetCredentialRequest {
                    id: "cred-east".into(),
                },
                FULL,
            ))
            .await
            .unwrap_err(),
        client
            .execute_command_async(authorized(ExecuteCommandRequest::default(), FULL))
            .await
            .unwrap_err(),
        client
            .create_backup(authorized(
                CreateBackupRequest {
                    output: output.display().to_string(),
                },
                FULL,
            ))
            .await
            .unwrap_err(),
    ] {
        check_error(error, Code::Unimplemented);
    }
    assert!(!output.exists());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM task_runs")
            .fetch_one(db::pool())
            .await?,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM connections WHERE name='core-a'")
            .fetch_one(db::pool())
            .await?,
        1
    );
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_projects_only_metadata_and_redacts_failures_and_logs()
-> anyhow::Result<()> {
    const AUDIT_HOME: &str = "RAUTO_GRPC_AUDIT_TEST_HOME";
    if std::env::var_os(AUDIT_HOME).is_none() {
        let home = tempfile::tempdir()?;
        let test = std::thread::current().name().unwrap().to_owned();
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", &test])
            .env(AUDIT_HOME, home.path())
            .env("RAUTO_HOME", home.path())
            .output()?;
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "isolated gRPC audit test failed"
        );
        return Ok(());
    }
    let mut logs = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.try_clone()?)
        .finish();
    tracing::subscriber::set_global_default(subscriber)?;
    let mut service = Service::start(Some(config())).await?;
    let client = &mut service.client;
    sqlx::raw_sql(r#"
        INSERT INTO device_credentials(id,name,username,password_ref,auth_type,enable_enabled,enable_password_ref,auth_metadata_json,created_at_ms,updated_at_ms)
        VALUES ('a','Alpha',' Admin ','redact-password','password',1,'redact-enable','{}',1,1),
               ('b','Bravo','Ops','redact-key','private_key',0,NULL,'redact-invalid-json',1,1),
               ('c','Charlie','Ops','','private_key_file',0,NULL,'{"private_key_path":"/redact-path"}',1,1),
               ('d','Delta','Ops','','agent',0,NULL,'{}',1,1);
        INSERT INTO connections(name,host,port,credential_id,vars_json,created_at_ms,updated_at_ms)
        SELECT name,'192.0.2.10',22,id,'{"private":"redact-secret"}',1,1 FROM device_credentials;
    "#).execute(db::pool()).await?;
    let connections = client
        .list_connections(authorized(ListConnectionsRequest {}, FULL))
        .await?
        .into_inner()
        .connections;
    let credentials = client
        .list_credentials(authorized(ListCredentialsRequest {}, FULL))
        .await?
        .into_inner()
        .credentials;
    assert_eq!(connections.len(), 4);
    assert_eq!(credentials.len(), 4);
    assert!(!format!("{connections:?} {credentials:?}").contains("redact-"));
    for (position, (id, name, username, kind, has_auth_secret)) in [
        ("a", "Alpha", "Admin", "password", true),
        ("b", "Bravo", "Ops", "private_key", true),
        ("c", "Charlie", "Ops", "private_key_file", false),
        ("d", "Delta", "Ops", "agent", false),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            credentials[position],
            DeviceCredential {
                id: id.into(),
                name: name.into(),
                username: username.into(),
                auth_type: kind.into(),
                has_auth_secret,
                ..Default::default()
            }
        );
        assert_eq!(
            connections[position],
            ConnectionMeta {
                name: name.into(),
                host: "192.0.2.10".into(),
                port: 22,
                credential_id: id.into(),
                credential_name: name.into(),
                ..Default::default()
            }
        );
    }
    sqlx::query("UPDATE device_credentials SET auth_type='redact-corrupt' WHERE id='d'")
        .execute(db::pool())
        .await?;
    let trace = check_error(
        client
            .list_credentials(authorized(ListCredentialsRequest {}, FULL))
            .await
            .unwrap_err(),
        Code::DataLoss,
    );
    logs.rewind()?;
    let mut output = String::new();
    logs.read_to_string(&mut output)?;
    for field in [
        trace.as_str(),
        "netterm-east",
        "ListCredentials",
        "DataLoss",
        "elapsed_ms",
    ] {
        assert!(output.contains(field), "missing audit field {field}");
    }
    assert!(!output.contains("redact-"));
    assert!(!output.contains(&hex::encode(Sha256::digest(FULL))));
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_corrupt_rows_or_dangling_bindings_reject_the_entire_list()
-> anyhow::Result<()> {
    let mut service = Service::start(Some(config())).await?;
    seed().await?;
    for statement in [
        "UPDATE connections SET port=0 WHERE name='core-b'",
        "UPDATE connections SET port=-1 WHERE name='core-b'",
        "UPDATE connections SET port=22, labels_json='redact-invalid' WHERE name='core-b'",
        "PRAGMA foreign_keys=OFF; UPDATE connections SET labels_json='[]', credential_id='redact-missing' WHERE name='core-b'; PRAGMA foreign_keys=ON;",
    ] {
        sqlx::raw_sql(statement).execute(db::pool()).await?;
        for token in [FULL, BASIC] {
            check_error(
                service
                    .client
                    .list_connections(authorized(ListConnectionsRequest {}, token))
                    .await
                    .unwrap_err(),
                Code::DataLoss,
            );
        }
        check_error(
            service
                .client
                .list_credentials(authorized(ListCredentialsRequest {}, FULL))
                .await
                .unwrap_err(),
            Code::DataLoss,
        );
    }
    service.stop().await;
    Ok(())
}

#[tokio::test]
async fn integration_grpc_oversized_messages_are_rejected_without_truncation() -> anyhow::Result<()>
{
    let mut service = Service::start(Some(config())).await?;
    seed().await?;
    let client = &mut service.client;
    sqlx::query("UPDATE connections SET device_model = ? WHERE name LIKE 'core-%'")
        .bind("x".repeat(2 * 1024 * 1024))
        .execute(db::pool())
        .await?;
    check_error(
        client
            .list_connections(authorized(ListConnectionsRequest {}, BASIC))
            .await
            .unwrap_err(),
        Code::ResourceExhausted,
    );
    sqlx::query("UPDATE device_credentials SET username = ? WHERE id = 'cred-east'")
        .bind("x".repeat(4 * 1024 * 1024))
        .execute(db::pool())
        .await?;
    check_error(
        client
            .list_credentials(authorized(ListCredentialsRequest {}, FULL))
            .await
            .unwrap_err(),
        Code::ResourceExhausted,
    );
    use tower::ServiceExt;
    let request = axum::http::Request::post("/netfact.agent.v1.AgentTaskService/GetAgentInfo")
        .header("authorization", format!("Bearer {FULL}"))
        .header("content-type", "application/grpc")
        .body(tonic::body::Body::new(axum::body::Body::from(vec![
            0, 0, 64, 0, 1,
        ])))?;
    let response = Channel::from_shared(service.base.clone())?
        .connect()
        .await?
        .oneshot(request)
        .await?;
    let status = Status::from_header_map(response.headers()).unwrap();
    check_error(status, Code::ResourceExhausted);
    service.stop().await;
    Ok(())
}
