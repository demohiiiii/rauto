use netfact_protocol::agent::v1::{
    AgentInfoRequest, ListConnectionsRequest, ListCredentialsRequest,
    agent_task_service_client::AgentTaskServiceClient,
};
use sha2::{Digest, Sha256};
use std::future::pending;
use std::process::Command;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::timeout;

#[cfg(all(feature = "cli", any(target_os = "linux", target_os = "macos")))]
#[path = "support/credential_key.rs"]
mod credential_key;

const INTEGRATION_TOKEN: &str = "embedded-test-only";

fn integration_config() -> Vec<u8> {
    serde_json::json!({"clients":[{
        "id":"embedded", "token_sha256":hex::encode(Sha256::digest(INTEGRATION_TOKEN)),
        "scopes":["inventory.read", "credentials.metadata.read"], "expires_at":"2099-01-01T00:00:00Z"
    }]})
    .to_string()
    .into_bytes()
}

fn authorized<Input>(input: Input) -> anyhow::Result<tonic::Request<Input>> {
    let mut request = tonic::Request::new(input);
    request.metadata_mut().insert(
        "authorization",
        format!("Bearer {INTEGRATION_TOKEN}").parse()?,
    );
    Ok(request)
}

async fn check_grpc_access(base: &str, enabled: bool) -> anyhow::Result<()> {
    let mut client = AgentTaskServiceClient::connect(base.to_owned()).await?;
    let result = client
        .get_agent_info(authorized(AgentInfoRequest {})?)
        .await;
    if enabled {
        assert_eq!(
            result?.into_inner().capabilities,
            ["inventory.read", "credentials.metadata.read"]
        );
    } else {
        assert!(result.is_err());
    }
    Ok(())
}

#[test]
fn embedded_service_lifecycle() -> anyhow::Result<()> {
    if std::env::var_os("RAUTO_EMBEDDED_TEST_DIR").is_some() {
        return run_in_isolated_home();
    }
    let root = std::env::temp_dir().join(format!("rauto-embedded-{:016x}", rand::random::<u64>()));
    std::fs::create_dir(&root)?;
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", "embedded_service_lifecycle"])
        .env("RAUTO_HOME", &root)
        .env_remove("RAUTO_INTEGRATION_GRPC_CONFIG")
        .env("RAUTO_EMBEDDED_TEST_DIR", &root)
        .status()?;
    std::fs::remove_dir_all(&root)?;
    assert!(status.success());
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn run_in_isolated_home() -> anyhow::Result<()> {
    let root = std::env::var_os("RAUTO_EMBEDDED_TEST_DIR").unwrap();
    assert_eq!(Some(&root), std::env::var_os("RAUTO_HOME").as_ref());
    let root = std::path::PathBuf::from(root);
    let bind = || TcpListener::bind("127.0.0.1:0");
    let password = format!("test-{:016x}", rand::random::<u64>());
    let invalid = rauto::serve(bind().await?, "   ".into(), pending()).await;
    assert!(matches!(invalid, Err(rauto::ServeError::EmptyPassword)));
    assert!(!root.join("rauto.db").exists());
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    for cancel in [false, true] {
        let listener = bind().await?;
        let base = format!("http://{}", listener.local_addr()?);
        let (stop, stopped) = oneshot::channel::<()>();
        let shutdown = async {
            let _ = stopped.await;
        };
        let service = if cancel {
            let mut options = rauto::ServeOptions::default();
            options.integration_grpc = Some(rauto::IntegrationGrpcConfig::from_json(
                &integration_config(),
            )?);
            tokio::spawn(rauto::serve_with_options(
                listener,
                password.clone(),
                options,
                shutdown,
            ))
        } else {
            tokio::spawn(rauto::serve(listener, password.clone(), shutdown))
        };
        assert_eq!(
            client.get(format!("{base}/health")).send().await?.status(),
            200
        );
        check_grpc_access(&base, cancel).await?;
        assert_eq!(
            client
                .get(format!("{base}/api/templates"))
                .send()
                .await?
                .status(),
            401
        );
        let login = client
            .post(format!("{base}/api/auth/login"))
            .json(&serde_json::json!({"password": password}))
            .send()
            .await?;
        assert!(login.status().is_success());
        let cookie = login.headers()[reqwest::header::SET_COOKIE]
            .to_str()?
            .split(';')
            .next()
            .unwrap();
        if cancel {
            check_credential_metadata(&client, &base, cookie).await?;
        } else {
            check_online_restore(&client, &base, cookie, &root).await?;
        }
        assert!(root.join("rauto.db").exists());
        assert!(!root.join("config.toml").exists());
        let duplicate = timeout(
            Duration::from_secs(5),
            rauto::serve(bind().await?, password.clone(), pending()),
        )
        .await?;
        assert!(matches!(duplicate, Err(rauto::ServeError::HomeInUse)));
        if cancel {
            service.abort();
            assert!(service.await.unwrap_err().is_cancelled());
        } else {
            drop(stop);
            timeout(Duration::from_secs(10), service).await???;
        }
        wait_for_shutdown(&root).await?;
    }
    #[cfg(feature = "cli")]
    check_cli_cancellation(&root, &password).await?;
    let database = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(root.join("rauto.db")))
        .await?;
    sqlx::query(
        "INSERT INTO netfact_sinks (id, config_json, enabled, registration_id) VALUES (?, ?, 1, ?)",
    )
    .bind("existing")
    .bind("{}")
    .bind("registration")
    .execute(&database)
    .await?;
    let result = rauto::serve(bind().await?, password, std::future::ready(())).await;
    assert!(matches!(result, Err(rauto::ServeError::ActiveDelivery)));
    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM netfact_sinks WHERE id = ?")
        .bind("existing")
        .fetch_one(&database)
        .await?;
    assert!(enabled);
    database.close().await;
    Ok(())
}

#[cfg(feature = "cli")]
#[tokio::test]
async fn integration_grpc_cli_starts_with_explicit_config_only() -> anyhow::Result<()> {
    use std::process::Stdio;
    for command in ["serve", "web"] {
        if command == "web" && !cfg!(feature = "web") {
            continue;
        }
        let root = tempfile::tempdir()?;
        let path = root.path().join("redact-config.json");
        std::fs::write(
            root.path().join("config.toml"),
            "[web]\npassword = 'integration-test'\n",
        )?;
        let mut process = tokio::process::Command::new(env!("CARGO_BIN_EXE_rauto"));
        let address = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
        process
            .env("RAUTO_HOME", root.path())
            .env_remove("RAUTO_INTEGRATION_GRPC_CONFIG")
            .args([command, "--port", &address.port().to_string()])
            .kill_on_drop(true);
        if command == "serve" {
            process.arg("--integration-grpc-config").arg(&path);
        } else {
            process.env("RAUTO_INTEGRATION_GRPC_CONFIG", &path);
        }
        std::fs::write(&path, "{\"clients\":[\"redact-invalid\"]}")?;
        let failure = timeout(Duration::from_secs(15), process.output()).await??;
        assert!(!failure.status.success());
        let logs = [failure.stdout, failure.stderr].concat();
        let logs = String::from_utf8_lossy(&logs);
        assert!(logs.contains("integration-grpc-config"));
        assert!(!logs.contains("redact-"));
        std::fs::write(&path, integration_config())?;
        let mut child = process
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let base = format!("http://{address}");
        let http = reqwest::Client::builder().no_proxy().http1_only().build()?;
        timeout(Duration::from_secs(15), async {
            loop {
                if child.try_wait()?.is_some() {
                    anyhow::bail!("service exited during startup");
                }
                if let Ok(response) = http.get(format!("{base}/health")).send().await {
                    response.error_for_status()?;
                    return check_grpc_access(&base, true).await;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await??;
        child.kill().await?;
    }
    Ok(())
}

async fn check_credential_metadata(
    client: &reqwest::Client,
    base: &str,
    cookie: &str,
) -> anyhow::Result<()> {
    use reqwest::header::COOKIE;
    use serde_json::{Value, json};
    let created = client
        .post(format!("{base}/api/credentials"))
        .header(COOKIE, cookie)
        .json(&json!({"name":"local-agent", "username":"Demo", "auth_type":"agent"}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    for (port, expected) in [(22, 200), (0, 400)] {
        let response = client
            .put(format!("{base}/api/connections/demo"))
            .header(COOKIE, cookie)
            .json(&json!({"connection":{"connection_name":"demo","host":"192.0.2.10","port":port,"credential_id":created["id"]}}))
            .send()
            .await?;
        assert_eq!(response.status(), expected);
    }
    let mut grpc = AgentTaskServiceClient::connect(base.to_owned()).await?;
    let endpoints = grpc
        .list_connections(authorized(ListConnectionsRequest {})?)
        .await?
        .into_inner()
        .connections;
    let accounts = grpc
        .list_credentials(authorized(ListCredentialsRequest {})?)
        .await?
        .into_inner()
        .credentials;
    assert_eq!(endpoints.len(), 1);
    assert_eq!(accounts.len(), 1);
    assert_eq!(endpoints[0].port, 22);
    assert_eq!(endpoints[0].credential_id, accounts[0].id);
    assert_eq!(accounts[0].id, created["id"]);
    let read = async |resource: &str| {
        client
            .get(format!("{base}/api/integrations/v1/{resource}"))
            .header(COOKIE, cookie)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await
    };
    let caps = read("capabilities?include=credentials").await?;
    assert_eq!(
        caps["capabilities"],
        json!(["inventory.read", "credentials.metadata.read"])
    );
    let bindings = read("connections?include=credentials").await?;
    let credentials = read("credentials").await?;
    assert_eq!(bindings["items"][0]["credential_id"], created["id"]);
    assert_eq!(
        credentials["items"],
        json!([{
            "credential_id":created["id"], "revision":1, "name":"local-agent", "username":"Demo",
            "auth_type":"agent", "has_auth_secret":false
        }])
    );
    for field in [
        "instance_id",
        "catalog_epoch",
        "scope_id",
        "catalog_revision",
        "credential_catalog_revision",
    ] {
        assert_eq!(bindings[field], credentials[field]);
    }
    assert_eq!(bindings["credential_catalog_revision"], 2);
    let catalog = client
        .get(format!("{base}/api/credentials"))
        .header(COOKIE, cookie)
        .header("x-rauto-expected-credential-catalog-revision", "2")
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(
        catalog.headers()["x-rauto-instance-id"],
        caps["instance_id"].as_str().unwrap()
    );
    assert_eq!(
        catalog.headers()["x-rauto-catalog-epoch"],
        caps["catalog_epoch"].as_str().unwrap()
    );
    assert_eq!(
        catalog.headers()["x-rauto-credential-catalog-revision"],
        "2"
    );
    let items = catalog.json::<Value>().await?;
    assert_eq!(items[0]["auth_type"], "agent");
    assert_eq!(items[0]["id"], created["id"]);
    assert_eq!(items[0]["connection_count"], 1);
    Ok(())
}

async fn check_online_restore(
    client: &reqwest::Client,
    base: &str,
    cookie: &str,
    root: &std::path::Path,
) -> anyhow::Result<()> {
    let read = || async {
        client
            .get(format!("{base}/api/integrations/v1/capabilities"))
            .header(reqwest::header::COOKIE, cookie)
            .send()
            .await?
            .error_for_status()?
            .json::<serde_json::Value>()
            .await
    };
    let before = read().await?;
    let mut payload = vec![0_u8; 150_000];
    rand::Rng::fill_bytes(&mut rand::rng(), &mut payload);
    std::fs::write(root.join("uploads/fixture"), payload)?;
    let backup = client
        .post(format!("{base}/api/backups"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&serde_json::json!({}))
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    let name = backup["path"].as_str().unwrap();
    let archive = std::fs::read(root.join("backups").join(name))?;
    let download = client
        .get(format!("{base}/api/backups/{name}/download"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(download.content_length(), Some(archive.len() as u64));
    assert_eq!(
        download.headers()[reqwest::header::CONTENT_TYPE],
        "application/gzip"
    );
    assert!(download.bytes().await?.as_ref() == archive);
    for replace in [false, true] {
        let response = client
            .post(format!("{base}/api/backups/restore"))
            .header(reqwest::header::COOKIE, cookie)
            .json(&serde_json::json!({"archive": backup["path"], "replace": replace}))
            .send()
            .await?;
        assert_eq!(response.status(), 409);
        for _ in 0..6 {
            assert_eq!(read().await?, before);
        }
    }
    Ok(())
}

async fn wait_for_shutdown(root: &std::path::Path) -> anyhow::Result<()> {
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("runtime.lock"))?;
    timeout(Duration::from_secs(10), async {
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(()),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    })
    .await??;
    assert_eq!(std::fs::metadata(root.join("runtime.json"))?.len(), 0);
    Ok(())
}

#[cfg(feature = "cli")]
async fn check_cli_cancellation(root: &std::path::Path, password: &str) -> anyhow::Result<()> {
    std::fs::write(
        root.join("config.toml"),
        format!("[web]\npassword = '{password}'\n"),
    )?;
    for _ in 0..2 {
        let mut service = Box::pin(rauto::run_cli_from(["rauto", "serve", "--port", "0"]));
        let ready = async {
            loop {
                let bytes = std::fs::read(root.join("runtime.json"))?;
                if let Ok(metadata) = serde_json::from_slice::<serde_json::Value>(&bytes)
                    && let Some(endpoint) = metadata["endpoint"].as_str()
                {
                    return Ok::<_, std::io::Error>(endpoint.to_owned());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let endpoint = tokio::select! {
            result = &mut service => panic!("service exited before cancellation: {result:?}"),
            result = timeout(Duration::from_secs(10), ready) => result??,
        };
        drop(service);
        wait_for_shutdown(root).await?;
        let _listener = TcpListener::bind(endpoint.strip_prefix("http://").unwrap()).await?;
    }
    Ok(())
}

#[tokio::test]
async fn rejects_single_thread_runtime_before_initialization() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let result = rauto::serve(listener, "test".into(), pending()).await;
    assert!(matches!(result, Err(rauto::ServeError::RuntimeRequired)));
    Ok(())
}
