use super::{AppState, WebAuth, inventory_tests::Client, web_routes};
use crate::{BastionOptions, domain::credential::DeviceCredentialInput, infrastructure::db};
use axum::http::{StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use rneter::{
    session::interactive::{InteractiveConnection, KnownHosts, SshEndpoint},
    testkit::{DEFAULT_PASSWORD, DEFAULT_USERNAME, DevicePersona, FakeSshDevice},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

const BASE: &str = "/api/integrations/v1";
const WAIT: Duration = Duration::from_secs(5);
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn save(addr: SocketAddr, credential: Option<&str>) -> anyhow::Result<(String, i64)> {
    sqlx::query("INSERT INTO connections(name,host,port,credential_id,created_at_ms,updated_at_ms) VALUES ('edge',?,?,?,1,1)")
        .bind(addr.ip().to_string()).bind(addr.port()).bind(credential).execute(db::pool()).await?;
    Ok(
        sqlx::query_as("SELECT connection_id,revision FROM connections WHERE name='edge'")
            .fetch_one(db::pool())
            .await?,
    )
}

struct Server {
    client: Client,
    state: Arc<AppState>,
    auth: Arc<WebAuth>,
    addr: SocketAddr,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Server {
    async fn start(options: BastionOptions) -> anyhow::Result<Self> {
        let state = AppState::for_web(Default::default(), options, false);
        let auth = Arc::new(WebAuth::new("test-password"));
        let app = web_routes(state.clone(), auth.clone());
        let client = Client::login_to(app.clone()).await;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
        Ok(Self {
            client,
            state,
            auth,
            addr,
            task,
        })
    }

    async fn open(&self, path: &str) -> anyhow::Result<Socket> {
        let mut request = format!("ws://{}{BASE}/{path}", self.addr).into_client_request()?;
        request
            .headers_mut()
            .insert(header::COOKIE, self.client.cookie.parse()?);
        Ok(timeout(WAIT, connect_async(request)).await??.0)
    }

    async fn denied(&self, path: &str, status: StatusCode, code: &str) {
        let response = self
            .client
            .call("GET", &format!("{BASE}/{path}"), Value::Null, status)
            .await;
        assert_eq!(response["code"], code);
        assert!(response["trace_id"].as_str().unwrap().starts_with("trace_"));
    }

    async fn stop(self) {
        self.state.begin_shutdown();
        self.task.abort();
        let _ = self.task.await;
        self.state.bastion.drain().await;
        db::close_test_db(&db::db_path()).await;
    }
}

async fn next(socket: &mut Socket) -> anyhow::Result<Message> {
    Ok(timeout(WAIT, socket.next())
        .await?
        .expect("WebSocket frame")?)
}

async fn control(socket: &mut Socket) -> anyhow::Result<Value> {
    let Message::Text(text) = next(socket).await? else {
        anyhow::bail!("expected control event")
    };
    Ok(serde_json::from_str(&text)?)
}

#[tokio::test]
async fn capabilities_and_web_manager_gates_are_independent() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    for (terminal, tunnel) in [(false, false), (true, false), (false, true), (true, true)] {
        db::init().await?;
        let mut server = Server::start(BastionOptions {
            enable_terminal_proxy: terminal,
            enable_connection_tunnel: tunnel,
            ..Default::default()
        })
        .await?;
        let plain = server.client.get(&format!("{BASE}/capabilities")).await;
        assert_eq!(plain["limits"], json!({"max_page_size":200}));
        assert_eq!(plain["capabilities"], json!(["inventory.read"]));
        let caps = format!("{BASE}/capabilities?include=bastion");
        let extended = server.client.get(&caps).await;
        let names = extended["capabilities"].as_array().unwrap();
        assert_eq!(names.contains(&json!("terminal.proxy")), terminal);
        assert_eq!(names.contains(&json!("tunnel.connect")), tunnel);
        if terminal || tunnel {
            assert_eq!(
                extended["limits"],
                json!({"max_page_size":200,"max_proxy_sessions":32,"proxy_idle_timeout_secs":1800,"proxy_max_lifetime_secs":28800})
            );
        } else {
            assert_eq!(extended, plain);
        }
        for (path, enabled) in [("terminals/missing", terminal), ("tunnels/missing", tunnel)] {
            let cookie = std::mem::take(&mut server.client.cookie);
            server
                .denied(path, StatusCode::UNAUTHORIZED, "unauthorized")
                .await;
            server.client.cookie = cookie;
            if enabled {
                server
                    .denied(path, StatusCode::NOT_FOUND, "connection_not_found")
                    .await;
            } else {
                server
                    .denied(path, StatusCode::FORBIDDEN, "forbidden")
                    .await;
            }
        }
        server
            .auth
            .restrict_inventory(server.client.session_value());
        assert_eq!(server.client.get(&caps).await, plain);
        for path in ["terminals/missing", "tunnels/missing"] {
            server
                .denied(path, StatusCode::FORBIDDEN, "forbidden")
                .await;
        }
        server.stop().await;
    }
    Ok(())
}

#[tokio::test]
async fn rejects_overrides_browser_origins_and_stale_or_disabled_connections() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    db::init().await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        enable_connection_tunnel: true,
        ..Default::default()
    })
    .await?;
    let (id, revision) = save("127.0.0.1:22".parse()?, None).await?;
    let target = Mode::Tunnel.target(&id).await?.unwrap();
    for path in [
        format!("tunnels/{id}?host=other"),
        format!("tunnels/{id}?port=23"),
        format!("tunnels/{id}?term=other"),
        format!("terminals/{id}?cols=0"),
        format!("terminals/{id}?term=bad%0Aterm"),
    ] {
        server
            .denied(&path, StatusCode::BAD_REQUEST, "invalid_query")
            .await;
    }
    for mode in ["tunnels", "terminals"] {
        server
            .denied(
                &format!("{mode}/{id}?expected_revision={}", revision + 1),
                StatusCode::CONFLICT,
                "snapshot_changed",
            )
            .await;
        let response = reqwest::Client::new()
            .get(format!("http://{}{BASE}/{mode}/{id}", server.addr))
            .header(header::ORIGIN, "https://example.invalid")
            .header(header::COOKIE, &server.client.cookie)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    sqlx::query("UPDATE connections SET enabled=0")
        .execute(db::pool())
        .await?;
    for mode in ["tunnels", "terminals"] {
        server
            .denied(
                &format!("{mode}/{id}"),
                StatusCode::NOT_FOUND,
                "connection_not_found",
            )
            .await;
    }
    use crate::application::bastion::{Failure, Mode, Upstream};
    assert!(matches!(
        Upstream::connect(&target, &Mode::Tunnel, None).await,
        Err(Failure::Changed)
    ));
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn tunnel_transfers_bytes_without_credentials_and_releases_shared_quota() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    db::init().await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        enable_connection_tunnel: true,
        max_proxy_sessions: 1.try_into()?,
        proxy_idle_timeout_secs: 1.try_into()?,
        ..Default::default()
    })
    .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let (id, revision) = save(listener.local_addr()?, None).await?;
    let path = format!("tunnels/{id}?expected_revision={revision}");
    for scenario in ["client", "idle", "eof", "shutdown"] {
        let mut socket = server.open(&path).await?;
        let ready = control(&mut socket).await?;
        assert_eq!(ready["type"], "ready");
        assert_eq!(ready["connection_id"], id);
        assert!(ready["session_id"].as_str().unwrap().starts_with("tun_"));
        let (mut tcp, _) = timeout(WAIT, listener.accept()).await??;
        server
            .denied(
                &format!("terminals/{id}"),
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_sessions",
            )
            .await;
        match scenario {
            "client" => {
                let bytes = [0, 255, 0, 128, 42].repeat(12000);
                for _ in 0..3 {
                    socket.send(Message::Binary(bytes.clone().into())).await?;
                    let mut actual = vec![0; bytes.len()];
                    timeout(WAIT, tcp.read_exact(&mut actual)).await??;
                    assert_eq!(actual, bytes);
                    tcp.write_all(&bytes).await?;
                    let mut output = Vec::new();
                    while output.len() < bytes.len() {
                        let Message::Binary(frame) = next(&mut socket).await? else {
                            anyhow::bail!("unexpected frame")
                        };
                        output.extend_from_slice(&frame);
                    }
                    assert_eq!(output, bytes);
                }
                socket.close(None).await?;
                assert!(matches!(next(&mut socket).await?, Message::Close(_)));
            }
            "idle" => {
                socket.send(Message::Ping(vec![42].into())).await?;
                assert!(matches!(next(&mut socket).await?, Message::Pong(_)));
                assert!(matches!(next(&mut socket).await?, Message::Close(_)));
            }
            "eof" => {
                tcp.shutdown().await?;
                assert!(matches!(next(&mut socket).await?, Message::Close(_)));
            }
            _ => server.state.begin_shutdown(),
        }
        assert_eq!(timeout(WAIT, tcp.read(&mut [0])).await??, 0);
        server.state.bastion.drain().await;
        assert!(server.state.bastion.reserve().is_some());
    }
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn terminal_requires_a_pin_bridges_pty_and_revokes_on_logout_without_logging_input()
-> anyhow::Result<()> {
    let Some(mut logs) = super::isolated_audit_log()? else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    db::init().await?;
    let device = FakeSshDevice::spawn(DevicePersona::builtin("cisco_ios")?).await?;
    let credential = db::device_credential_store::create(&DeviceCredentialInput {
        name: "login".into(),
        username: DEFAULT_USERNAME.into(),
        password: Some(DEFAULT_PASSWORD.into()),
        ..Default::default()
    })
    .await?;
    let (id, revision) = save(device.addr(), Some(&credential.meta.id)).await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        ..Default::default()
    })
    .await?;
    let path = format!("terminals/{id}?expected_revision={revision}&term=xterm&cols=80&rows=24");
    let mut rejected = server.open(&path).await?;
    let error = control(&mut rejected).await?;
    assert_eq!(error["code"], "host_key_untrusted");
    assert!(error["trace_id"].as_str().unwrap().starts_with("trace_"));
    assert!(!error.to_string().contains(DEFAULT_PASSWORD));
    let pins = root.path().join("bastion_known_hosts");
    assert!(!pins.exists());
    let mut fixture = InteractiveConnection::connect(
        SshEndpoint {
            user: DEFAULT_USERNAME.into(),
            host: device.addr().ip().to_string(),
            port: device.port(),
        },
        KnownHosts::new(&pins),
        Default::default(),
    )
    .await?;
    fixture.accept_host_key()?;
    drop(fixture);
    let verified = std::fs::read_to_string(&pins)?;
    let changed = verified.replace("SHA256:", "SHA256:changed");
    std::fs::write(&pins, &changed)?;
    let mut mismatch = server.open(&path).await?;
    assert_eq!(control(&mut mismatch).await?["type"], "error");
    assert_eq!(std::fs::read_to_string(&pins)?, changed);
    std::fs::write(&pins, verified)?;
    let mut socket = server.open(&path).await?;
    let ready = control(&mut socket).await?;
    assert_eq!(ready["type"], "ready", "{ready}");
    assert_eq!(ready["connection_id"], id);
    assert_eq!(ready["protocol"], "ssh");
    assert_eq!(ready["device_name"], "edge");
    assert!(!ready.to_string().contains(DEFAULT_PASSWORD));
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    socket
        .send(Message::Text(
            r#"{"type":"resize","cols":140,"rows":42}"#.into(),
        ))
        .await?;
    socket
        .send(Message::Text(r#"{"type":"ping","ts":7}"#.into()))
        .await?;
    assert_eq!(control(&mut socket).await?, json!({"type":"pong","ts":7}));
    socket
        .send(Message::Binary(b"show clock\r\n".as_slice().into()))
        .await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    assert!(
        device
            .received_commands()
            .iter()
            .any(|command| command == "show clock")
    );
    server
        .client
        .call("POST", "/api/auth/logout", Value::Null, StatusCode::OK)
        .await;
    assert_eq!(
        control(&mut socket).await?,
        json!({"type":"closed","reason":"session_expired"})
    );
    server.state.bastion.drain().await;
    logs.rewind()?;
    let mut audit = String::new();
    logs.read_to_string(&mut audit)?;
    for field in [
        "session_expired",
        "host_key_untrusted",
        "terminal_proxy",
        "127.0.0.1",
        "started",
        "closed",
        &id,
        ready["session_id"].as_str().unwrap(),
        error["trace_id"].as_str().unwrap(),
    ] {
        assert!(audit.contains(field), "missing {field}");
    }
    for secret in [
        DEFAULT_PASSWORD,
        "show clock",
        server.client.session_value(),
    ] {
        assert!(!audit.contains(secret));
    }
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn terminal_rechecks_the_login_after_a_delayed_handshake() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    db::init().await?;
    let device = FakeSshDevice::spawn(DevicePersona::builtin("cisco_ios")?).await?;
    let relay = TcpListener::bind("127.0.0.1:0").await?;
    let addr = relay.local_addr()?;
    let fixture = InteractiveConnection::connect(
        SshEndpoint {
            user: DEFAULT_USERNAME.into(),
            host: device.addr().ip().to_string(),
            port: device.port(),
        },
        KnownHosts::new(root.path().join("fixture_hosts")),
        Default::default(),
    )
    .await?;
    let identity = fixture.host_identity();
    std::fs::write(
        root.path().join("bastion_known_hosts"),
        format!("{addr} {} {}\n", identity.algorithm, identity.fingerprint),
    )?;
    drop(fixture);
    let credential = db::device_credential_store::create(&DeviceCredentialInput {
        name: "login".into(),
        username: DEFAULT_USERNAME.into(),
        password: Some(DEFAULT_PASSWORD.into()),
        ..Default::default()
    })
    .await?;
    let (id, revision) = save(addr, Some(&credential.meta.id)).await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        ..Default::default()
    })
    .await?;
    for change in [
        "UPDATE device_credentials SET password_ref=password_ref",
        "UPDATE connections SET credential_id=NULL",
    ] {
        let mut socket = server
            .open(&format!("terminals/{id}?expected_revision={revision}"))
            .await?;
        let (mut upstream, _) = timeout(WAIT, relay.accept()).await??;
        sqlx::query(change).execute(db::pool()).await?;
        let mut downstream = TcpStream::connect(device.addr()).await?;
        let forward = tokio::spawn(async move {
            tokio::io::copy_bidirectional(&mut upstream, &mut downstream).await
        });
        let error = control(&mut socket).await?;
        assert_eq!(error["code"], "snapshot_changed");
        timeout(WAIT, forward).await???;
    }
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn stalled_ssh_handshake_is_cancelled_on_disconnect_or_lifetime_limit() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    db::init().await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        proxy_max_lifetime_secs: 1.try_into()?,
        max_proxy_sessions: 1.try_into()?,
        ..Default::default()
    })
    .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let credential = db::device_credential_store::create(&DeviceCredentialInput {
        name: "login".into(),
        username: DEFAULT_USERNAME.into(),
        password: Some(DEFAULT_PASSWORD.into()),
        ..Default::default()
    })
    .await?;
    let (id, _) = save(listener.local_addr()?, Some(&credential.meta.id)).await?;
    for disconnect in [true, false] {
        let mut socket = server.open(&format!("terminals/{id}")).await?;
        let (mut upstream, _) = timeout(WAIT, listener.accept()).await??;
        if disconnect {
            socket.close(None).await?;
            assert!(matches!(next(&mut socket).await?, Message::Close(_)));
        } else {
            assert_eq!(
                control(&mut socket).await?,
                json!({"type":"closed","reason":"max_lifetime"})
            );
        }
        let mut banner = Vec::new();
        timeout(WAIT, upstream.read_to_end(&mut banner)).await??;
        assert!(!String::from_utf8_lossy(&banner).contains(DEFAULT_PASSWORD));
        server.state.bastion.drain().await;
        assert!(server.state.bastion.reserve().is_some());
    }
    server.stop().await;
    Ok(())
}
