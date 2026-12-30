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

fn command(home: &Path, binary: &Path) -> Command {
    let mut command = Command::new(binary);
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
    async fn start(home: &Path, password: &str, binary: &Path) -> Result<Self> {
        let mut process = command(home, binary)
            .args(["serve", "--bind", "127.0.0.1", "--port", "0"])
            .arg("--allow-credential-secret-export")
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
                    "name":"fixture", "username":"demo", "password":"test-secret"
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
            "steps":[{"run":{"kind":"command", "mode":"User", "command":"show {{ vars.object }}"}}]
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

    async fn verify_credential(&self, status: StatusCode) -> Result<()> {
        let response = self
            .http
            .post(format!("{}/integrations/v1/credentials/export", self.base))
            .json(&json!({"credential_ids":[]}))
            .send()
            .await?;
        assert_eq!(response.status(), status);
        let body = response.json::<Value>().await?;
        if status.is_success() {
            ensure!(
                body["items"][0]["password"] == "test-secret",
                "credential mismatch"
            );
        } else {
            assert_eq!(body["code"], "credential_secret_read_failed");
            assert!(body.get("items").is_none());
        }
        Ok(())
    }
}

#[cfg_attr(
    target_os = "macos",
    ignore = "requires an isolated macOS account without a default user keychain"
)]
#[tokio::test]
async fn headless_credential_key_recovery() -> Result<()> {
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
    let current = Path::new(env!("CARGO_BIN_EXE_rauto"));
    let previous = std::env::var_os("RAUTO_TEST_UPGRADE_FROM").map(std::path::PathBuf::from);
    let mut service =
        Service::start(home, &password, previous.as_deref().unwrap_or(current)).await?;
    service.setup().await?;
    assert_eq!(
        home.join("keys").metadata()?.permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(key.metadata()?.permissions().mode() & 0o777, 0o600);
    service.process.kill().await?;

    let options = SqliteConnectOptions::new().filename(home.join("rauto.db"));
    let mut database = SqliteConnection::connect_with(&options).await?;
    let evidence = || {
        sqlx::query_as::<_, (String, String)>(
            "SELECT password_ref,ciphertext FROM device_credentials CROSS JOIN master_key_verification",
        )
    };
    let original = evidence().fetch_one(&mut database).await?;
    assert!(original.0.starts_with("enc:v1:") && original.1.starts_with("enc:v1:"));
    std::fs::rename(&key, &backup)?;
    let mut restarted = Service::start(home, &password, current).await?;
    restarted
        .verify_credential(StatusCode::INTERNAL_SERVER_ERROR)
        .await?;
    assert!(!key.try_exists()?);
    assert!(evidence().fetch_one(&mut database).await? == original);
    std::fs::rename(&backup, &key)?;
    restarted.verify_credential(StatusCode::OK).await?;
    let templates = restarted
        .request(Method::GET, "/tx-workflow-templates", Value::Null)
        .await?;
    assert_eq!(templates[0]["name"], "report");
    let detail = restarted
        .request(Method::GET, "/tx-workflow-templates/report", Value::Null)
        .await?;
    assert!(
        detail["content"]
            .as_str()
            .unwrap()
            .contains("{{ vars.object }}")
    );
    let preview = restarted
        .request(
            Method::POST,
            "/tx-workflow-templates/report/preview",
            json!({"workflow_vars":{"object":"version"}}),
        )
        .await?;
    assert_eq!(
        preview["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
        "show version"
    );
    let result = restarted
        .request(
            Method::POST,
            "/tx/workflow",
            json!({
                "workflow_template_name":"report", "workflow_vars":{"object":"version"},
                "connection":{"connection_name":"edge"}, "dry_run":true, "preview_commands":true
            }),
        )
        .await?;
    assert_eq!(result["success"], true);
    assert_eq!(
        result["data"]["workflow"]["blocks"][0]["steps"][0]["run"]["command"],
        "show version"
    );
    restarted.process.kill().await?;
    assert!(evidence().fetch_one(&mut database).await? == original);
    sqlx::query("DELETE FROM master_key_verification")
        .execute(&mut database)
        .await?;
    let mut legacy = Service::start(home, &password, current).await?;
    legacy.verify_credential(StatusCode::OK).await?;
    legacy.process.kill().await?;
    let restored = evidence().fetch_one(&mut database).await?;
    assert!(restored.0 == original.0 && restored.1.starts_with("enc:v1:"));
    Ok(())
}
