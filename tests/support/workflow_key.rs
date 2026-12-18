use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::timeout;

fn command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rauto"));
    command.env_clear();
    #[cfg(target_os = "linux")]
    command.env("HOME", home).env("XDG_RUNTIME_DIR", home);
    #[cfg(target_os = "macos")]
    command.env(
        "HOME",
        std::env::var_os("HOME").expect("isolated macOS home"),
    );
    command
        .env("RAUTO_HOME", home)
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

struct Service {
    process: Child,
    base: String,
    http: Client,
}

impl Service {
    async fn start(home: &Path, password: &str) -> Result<Self> {
        let mut process = command(home)
            .args(["serve", "--bind", "127.0.0.1", "--port", "0"])
            .env("RUST_LOG", "info")
            .stdout(Stdio::piped())
            .spawn()?;
        let mut lines =
            BufReader::new(process.stdout.as_mut().context("missing service output")?).lines();
        let port = timeout(Duration::from_secs(15), async {
            while let Some(line) = lines.next_line().await? {
                if let Some((_, port)) =
                    line.split_once("HTTP service started at http://127.0.0.1:")
                {
                    return Ok::<_, anyhow::Error>(port.trim().parse::<u16>()?);
                }
            }
            anyhow::bail!("rauto exited during startup")
        })
        .await??;
        let base = format!("http://127.0.0.1:{port}/api");
        let client = || {
            Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
        };
        let login = client()
            .build()?
            .post(format!("{base}/auth/login"))
            .json(&json!({"password":password}))
            .send()
            .await?
            .error_for_status()?;
        let cookie = login
            .headers()
            .get(header::SET_COOKIE)
            .context("missing session")?
            .to_str()?
            .split(';')
            .next()
            .context("invalid session cookie")?;
        let mut headers = header::HeaderMap::new();
        headers.insert(header::COOKIE, cookie.parse()?);
        let http = client().default_headers(headers).build()?;
        Ok(Self {
            process,
            base,
            http,
        })
    }

    async fn request(&self, method: Method, route: &str, body: Value) -> Result<Value> {
        let mut request = self.http.request(method, format!("{}{route}", self.base));
        if !body.is_null() {
            request = request.json(&body);
        }
        Ok(request.send().await?.error_for_status()?.json().await?)
    }

    async fn setup(&self) -> Result<()> {
        let credential = self
            .request(
                Method::POST,
                "/credentials",
                json!({
                    "name":"fixture", "username":"demo", "auth_type":"agent"
                }),
            )
            .await?;
        self.request(
            Method::PUT,
            "/connections/edge",
            json!({"connection":{
                "connection_name":"edge", "host":"127.0.0.1", "port":22,
                "device_profile":"cisco_ios", "credential_id":credential["id"]
            }}),
        )
        .await?;
        let workflow = json!({"name":"report", "fail_fast":true, "blocks":[{
            "name":"preview", "fail_fast":true, "rollback_policy":"none",
            "steps":[{"run":{"kind":"command", "mode":"User", "command":"show version"}}]
        }]});
        self.request(
            Method::POST,
            "/tx-workflow-templates",
            json!({
                "name":"report", "content":workflow.to_string()
            }),
        )
        .await?;
        Ok(())
    }

    async fn preview(&self, status: StatusCode) -> Result<Value> {
        let workflows = self
            .request(Method::GET, "/integrations/v1/workflows", Value::Null)
            .await?;
        let inventory = self
            .request(Method::GET, "/integrations/v1/connections", Value::Null)
            .await?;
        let target = &inventory["items"][0];
        let request = json!({
            "workflow_id":workflows[0]["workflow_id"],
            "workflow_revision":workflows[0]["workflow_revision"],
            "targets":[{"connection_id":target["connection_id"], "revision":target["revision"]}],
            "parameters":{}
        });
        let response = self
            .http
            .post(format!("{}/integrations/v1/workflow-plans", self.base))
            .json(&request)
            .send()
            .await?;
        let actual = response.status();
        let body = response.json::<Value>().await?;
        assert_eq!(actual, status, "trace_id={}", body["trace_id"]);
        if status.is_success() {
            assert_eq!(body["blockers"], json!([]));
            assert!(body["plan_id"].is_string());
        }
        Ok(body)
    }
}

async fn publish(home: &Path, executable: bool) -> Result<()> {
    let file = home.join("publication.json");
    let publication = json!({
        "description":"Test preview", "risk":"read_only", "parameters":{}, "allow_submit":executable
    });
    std::fs::write(&file, publication.to_string())?;
    let mut publish = command(home);
    publish
        .args(["tx-workflow", "publish", "report", "--file"])
        .arg(file)
        .stdout(Stdio::null());
    ensure!(
        timeout(Duration::from_secs(15), publish.status())
            .await??
            .success(),
        "publication failed"
    );
    Ok(())
}

#[cfg_attr(
    target_os = "macos",
    ignore = "requires an isolated macOS account without a default user keychain"
)]
#[tokio::test]
async fn headless_workflow_key_recovery() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
        let probe = SecKeychain::default_for_domain(SecPreferencesDomain::User);
        ensure!(
            matches!(probe, Err(error) if error.code() == -25307),
            "expected no default user keychain (-25307); refusing to access the keyring"
        );
    }
    let root = tempfile::tempdir()?;
    let home = root.path();
    let key = home.join("keys/master.key");
    let backup = home.join("original.key");
    let password = format!("fixture-{:032x}", rand::random::<u128>());
    std::fs::write(
        home.join("config.toml"),
        format!("[web]\npassword = '{password}'\n"),
    )?;
    let mut service = Service::start(home, &password).await?;
    service.setup().await?;
    publish(home, false).await?;
    assert_eq!(service.preview(StatusCode::OK).await?["can_submit"], false);
    assert!(!key.try_exists()?);
    publish(home, true).await?;
    let plan = service.preview(StatusCode::OK).await?;
    assert_eq!(plan["can_submit"], true);
    assert_eq!(
        home.join("keys").metadata()?.permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(key.metadata()?.permissions().mode() & 0o777, 0o600);
    service.process.kill().await?;

    let options = SqliteConnectOptions::new().filename(home.join("rauto.db"));
    let mut database = SqliteConnection::connect_with(&options).await?;
    let snapshots =
        || sqlx::query_scalar::<_, String>("SELECT snapshot FROM workflow_plans ORDER BY rowid");
    let before = snapshots().fetch_all(&mut database).await?;
    assert_eq!(before.len(), 1);
    assert!(before[0].starts_with("enc:v1:"));
    let verification =
        || sqlx::query_scalar::<_, String>("SELECT ciphertext FROM master_key_verification");
    let original = verification().fetch_one(&mut database).await?;
    std::fs::rename(&key, &backup)?;
    let mut restarted = Service::start(home, &password).await?;
    let failure = restarted.preview(StatusCode::INTERNAL_SERVER_ERROR).await?;
    assert_eq!(failure["code"], "workflow_read_failed");
    assert!(
        failure["message"]
            .as_str()
            .is_some_and(|message| message.contains("(missing)"))
    );
    assert!(failure.get("plan_id").is_none());
    assert!(!key.try_exists()?);
    assert!(snapshots().fetch_all(&mut database).await? == before);
    assert!(verification().fetch_one(&mut database).await? == original);
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs")
        .fetch_one(&mut database)
        .await?;
    assert_eq!(tasks, 0);
    std::fs::rename(&backup, &key)?;
    assert_eq!(restarted.preview(StatusCode::OK).await?["can_submit"], true);
    restarted.process.kill().await?;
    assert!(verification().fetch_one(&mut database).await? == original);
    let after = snapshots().fetch_all(&mut database).await?;
    assert_eq!(after.len(), 2);
    assert!(after[0] == before[0]);

    verify_legacy_snapshots(home, &password, &mut database, &after).await
}

async fn verify_legacy_snapshots(
    home: &Path,
    password: &str,
    database: &mut SqliteConnection,
    original: &[String],
) -> Result<()> {
    sqlx::query("DELETE FROM master_key_verification")
        .execute(&mut *database)
        .await?;
    let mut legacy = Service::start(home, password).await?;
    assert_eq!(legacy.preview(StatusCode::OK).await?["can_submit"], true);
    legacy.process.kill().await?;
    let marker: String = sqlx::query_scalar("SELECT ciphertext FROM master_key_verification")
        .fetch_one(&mut *database)
        .await?;
    assert!(marker.starts_with("enc:v1:"));
    let snapshots: Vec<String> =
        sqlx::query_scalar("SELECT snapshot FROM workflow_plans ORDER BY rowid")
            .fetch_all(database)
            .await?;
    assert_eq!(snapshots.len(), original.len() + 1);
    assert!(snapshots.starts_with(original));
    Ok(())
}
