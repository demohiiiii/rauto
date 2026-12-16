use std::future::pending;
use std::process::Command;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::timeout;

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
        let service = tokio::spawn(rauto::serve(listener, password.clone(), async {
            let _ = stopped.await;
        }));
        assert_eq!(
            client.get(format!("{base}/health")).send().await?.status(),
            200
        );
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
        if !cancel {
            let cookie = login.headers()[reqwest::header::SET_COOKIE]
                .to_str()?
                .split(';')
                .next()
                .unwrap();
            check_online_restore(&client, &base, cookie).await?;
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

async fn check_online_restore(
    client: &reqwest::Client,
    base: &str,
    cookie: &str,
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
    let backup = client
        .post(format!("{base}/api/backups"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&serde_json::json!({}))
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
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
