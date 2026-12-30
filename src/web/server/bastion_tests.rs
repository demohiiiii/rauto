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
        format!("tunnels/{id}?mode=shared"),
        format!("terminals/{id}?resume_session_id=shs_other"),
        format!("terminals/{id}?cols=0"),
        format!("terminals/{id}?term=bad%0Aterm"),
    ] {
        server
            .denied(&path, StatusCode::BAD_REQUEST, "invalid_query")
            .await;
    }
    server
        .denied(
            &format!("terminals/{id}?mode=shared"),
            StatusCode::FORBIDDEN,
            "forbidden",
        )
        .await;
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
        Upstream::connect(
            &target,
            &Mode::Tunnel,
            None,
            crate::HostKeyPolicy::default(),
            "trace_test"
        )
        .await,
        Err(Failure::Changed)
    ));
    server.stop().await;
    Ok(())
}

async fn shared_fixture() -> anyhow::Result<(Server, FakeSshDevice, String)> {
    shared_fixture_with_enable(None).await
}

async fn shared_fixture_with_enable(
    enable_password: Option<&str>,
) -> anyhow::Result<(Server, FakeSshDevice, String)> {
    db::init().await?;
    let persona = DevicePersona::builtin("cisco_ios")?
        .with_challenge("check public", "Continue:", "yes")
        .with_challenge("check private", "Continue:", "fixture-private")
        .with_faults(
            rneter::testkit::FaultInjection::new().with_command_delay(Duration::from_millis(100)),
        );
    let device = FakeSshDevice::spawn(persona).await?;
    let credential = db::device_credential_store::create(&DeviceCredentialInput {
        name: "login".into(),
        username: DEFAULT_USERNAME.into(),
        password: Some(DEFAULT_PASSWORD.into()),
        enable_enabled: enable_password.is_some(),
        enable_password: enable_password.map(str::to_owned),
        ..Default::default()
    })
    .await?;
    let (id, _) = save(device.addr(), Some(&credential.meta.id)).await?;
    sqlx::query("UPDATE connections SET device_profile='cisco_ios' WHERE name='edge'")
        .execute(db::pool())
        .await?;
    let server = Server::start(BastionOptions {
        enable_terminal_proxy: true,
        enable_shared_terminal_session: true,
        shared_session_detach_grace_secs: 1,
        max_proxy_sessions: 1.try_into()?,
        ..Default::default()
    })
    .await?;
    Ok((server, device, id))
}

async fn finish_control(
    socket: &mut Socket,
    start: &Value,
    status: &str,
) -> anyhow::Result<String> {
    assert_eq!(start["owner"], "automated", "{start}");
    let mut output = Vec::new();
    loop {
        match next(socket).await? {
            Message::Binary(data) => output.extend_from_slice(&data),
            Message::Text(text) => {
                let end: Value = serde_json::from_str(&text)?;
                assert_eq!(end["owner"], "interactive", "{end}");
                assert_eq!(end["status"], status);
                assert_eq!(end["run_id"], start["run_id"]);
                break;
            }
            _ => anyhow::bail!("unexpected terminal frame"),
        }
    }
    Ok(String::from_utf8(output)?)
}

#[tokio::test]
async fn shared_terminal_orders_both_batch_routes_and_preserves_dirty_line_across_resume()
-> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let caps = server
        .client
        .get(&format!("{BASE}/capabilities?include=bastion"))
        .await;
    assert!(
        caps["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("terminal.shared_session"))
    );
    assert_eq!(caps["limits"]["shared_session_detach_grace_secs"], 1);
    let path = format!("terminals/{id}?mode=shared");
    let pins = root.path().join("bastion_known_hosts");
    assert!(!pins.exists());
    let mut socket = server.open(&path).await?;
    let ready = control(&mut socket).await?;
    assert_eq!(ready["mode"], "shared", "{ready}");
    assert!(std::fs::read_to_string(pins)?.starts_with(&format!("{} ", device.addr())));
    let shared = ready["shared_session_id"].as_str().unwrap();
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let exec = "/api/exec/batch-execute";
    let request = json!({"command":"show clock","mode":"Login","targets":["edge"],"shared_session_id":shared,"shared_session_policy":"require_shared"});
    let other = Client::login_to(web_routes(server.state.clone(), server.auth.clone())).await;
    other
        .call("POST", exec, request.clone(), StatusCode::FORBIDDEN)
        .await;
    let missing = server.client.call("POST",exec,json!({"command":"show clock","targets":["edge"],"shared_session_policy":"require_shared"}),StatusCode::CONFLICT).await;
    assert_eq!(missing["error"]["code"], "shared_session_unavailable");
    for (route, body, expected) in [
        (exec, request.clone(), "show clock"),
        (
            "/api/interactive/batch-execute",
            json!({"targets":["edge"],"shared_session_policy":"attach_if_active","content":"name = 'demo'\nmode = 'Login'\ncommand = 'show inventory'"}),
            "show inventory",
        ),
    ] {
        let response = server
            .client
            .call("POST", route, body, StatusCode::OK)
            .await;
        assert_eq!(response["success"], true, "{response}");
        let start = control(&mut socket).await?;
        let output = finish_control(&mut socket, &start, "success").await?;
        assert!(output.contains(expected), "{output}");
    }
    let private = server.client.call("POST",exec,json!({"template_content":"show {{ secret }}", "vars":{"secret":"fixture-masked"},"mode":"Login","targets":["edge"],"shared_session_id":shared}), StatusCode::OK).await;
    assert_eq!(private["success"], true, "{private}");
    assert!(!private.to_string().contains("fixture-masked"));
    let start = control(&mut socket).await?;
    assert!(
        finish_control(&mut socket, &start, "success")
            .await?
            .is_empty()
    );
    socket.send(Message::Binary("show ip".into())).await?;
    socket
        .send(Message::Text(r#"{"type":"ping","ts":42}"#.into()))
        .await?;
    assert_eq!(control(&mut socket).await?["ts"], 42);
    socket.close(None).await?;
    assert!(matches!(next(&mut socket).await?, Message::Close(_)));
    let resume = format!("{path}&resume_session_id={shared}");
    let mut socket = server.open(&resume).await?;
    assert_eq!(control(&mut socket).await?["shared_session_id"], shared);
    let rejected = server
        .client
        .call("POST", exec, request, StatusCode::CONFLICT)
        .await;
    assert_eq!(rejected["error"]["code"], "terminal_input_dirty");
    let rejected = server
        .client
        .call(
            "POST",
            "/api/tx/workflow",
            json!({
                "connection":{"connection_name":"edge"},"shared_session_id":shared,
                "shared_session_policy":"require_shared","pre_exec_policy":"reject_dirty_line",
                "workflow":{"name":"report","fail_fast":true,"blocks":[{
                    "name":"read","fail_fast":true,"rollback_policy":"none",
                    "steps":[{"run":{"kind":"command","mode":"Login","command":"show version"}}]
                }]}
            }),
            StatusCode::CONFLICT,
        )
        .await;
    assert_eq!(rejected["error"]["code"], "terminal_input_dirty");
    assert_eq!(
        device.received_commands(),
        ["show clock", "show inventory", "show fixture-masked"]
    );
    assert_eq!(device.shell_count(), 1);
    socket.close(None).await?;
    server.state.bastion.drain().await;
    assert!(server.state.bastion.reserve().is_some());
    assert!(server.open(&resume).await.is_err());
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_keeps_public_confirmations_but_mutes_sensitive_template_answers()
-> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    for (command, key, answer) in [
        ("check public", "answer", "yes"),
        ("check private", "secret", "fixture-private"),
    ] {
        let content = format!(
            r#"name = "check"
mode = "Login"
command = "{command}"
timeout_secs = 3
[[prompts]]
patterns = ["Continue:$"]
response = "{{{{{key}}}}}"
append_newline = true
record_input = true"#
        );
        let body = json!({
            "targets": ["edge"], "shared_session_id": ready["shared_session_id"],
            "content": content, "vars": {(key):answer},
        });
        let response = server
            .client
            .call(
                "POST",
                "/api/interactive/batch-execute",
                body,
                StatusCode::OK,
            )
            .await;
        assert_eq!(response["success"], true, "{response}");
        assert!(!response.to_string().contains("fixture-private"));
        let start = control(&mut socket).await?;
        let output = finish_control(&mut socket, &start, "success").await?;
        if key == "secret" {
            assert!(output.is_empty());
        } else {
            assert!(
                output.contains("Continue:") && output.ends_with("Router>"),
                "{output:?}"
            );
        }
    }
    assert_eq!(device.shell_count(), 1);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_checks_all_interactive_lines_before_writing() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    db::command_blacklist::add_pattern("show inventory").await?;
    let content = r#"name = "check"
mode = "Login"
command = "show clock\nshow {{item}}""#;
    let batch = "/api/interactive/batch-execute";
    for (route, mut body) in [
        ("/api/interactive/render", json!({})),
        (
            "/api/interactive/execute",
            json!({"connection":{"connection_name":"edge"}}),
        ),
        (batch, json!({"targets":["edge"]})),
        (
            batch,
            json!({"targets":["edge"],"shared_session_id":ready["shared_session_id"]}),
        ),
    ] {
        body["content"] = json!(content);
        body["vars"] = json!({"item":"inventory"});
        let response = server
            .client
            .call("POST", route, body, StatusCode::BAD_REQUEST)
            .await;
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("blocked by blacklist")
        );
    }
    assert!(device.received_commands().is_empty());
    let response = server
        .client
        .call(
            "POST",
            batch,
            json!({
                "targets":["edge"], "shared_session_id":ready["shared_session_id"],
                "content":content, "vars":{"item":"version"}
            }),
            StatusCode::OK,
        )
        .await;
    let outputs = &response["data"]["results"][0]["outputs"];
    assert_eq!(outputs[0]["command"], "show clock");
    assert_eq!(outputs[1]["command"], "show version");
    assert_eq!(device.received_commands(), ["show clock", "show version"]);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_masks_workflow_variables_without_changing_transaction_states()
-> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture_with_enable(Some("succeeded")).await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let block = json!({"name":"check","fail_fast":true,"rollback_policy":"none","steps":[{
        "run":{"kind":"command","mode":"Login","command":"show {{ vars.secret }}","timeout":5}
    }]});
    let workflow = json!({"name":"report","fail_fast":true,"blocks":[block,{
        "tx_block_template_content":block.to_string(),"tx_block_template_vars":{"secret":"nested-marker"}
    }]});
    let plan = json!({"name":"plan","stages":[{"name":"stage","strategy":"serial","jobs":[{
        "strategy":"serial","targets":["edge"],"action":{"kind":"tx_workflow","workflow":workflow}
    }]}]});
    for (route, mut body) in [
        (
            "/api/tx/workflow",
            json!({"connection":{"connection_name":"edge"},"workflow":workflow,"workflow_vars":{"secret":"workflow-marker"}}),
        ),
        (
            "/api/orchestrate",
            json!({"plan":plan,"plan_vars":{"secret":"plan-marker"}}),
        ),
    ] {
        body["shared_session_id"] = ready["shared_session_id"].clone();
        let response = server
            .client
            .call("POST", route, body, StatusCode::OK)
            .await;
        assert_eq!(response["success"], true);
        let start = control(&mut socket).await?;
        assert!(
            finish_control(&mut socket, &start, "success")
                .await?
                .is_empty()
        );
        assert!(!response.to_string().contains("-marker"));
        if route == "/api/tx/workflow" {
            let result = &response["data"]["tx_workflow_result"];
            assert_eq!(result["committed"], true);
            let step = &result["block_results"][0]["step_results"][0];
            assert_eq!(step["execution_state"], "succeeded");
            assert_eq!(step["rollback_state"], "not_needed");
        }
    }
    assert_eq!(
        device.received_commands(),
        [
            "show workflow-marker",
            "show nested-marker",
            "show plan-marker",
            "show nested-marker"
        ]
    );
    let recordings: Vec<String> = sqlx::query_scalar("SELECT record_jsonl FROM history_entries")
        .fetch_all(db::pool())
        .await?;
    assert_eq!(recordings.len(), 2);
    for recording in recordings {
        assert!(recording.contains("show ******"));
        assert!(!recording.contains("-marker"));
    }
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_rejects_keys_and_cancels_at_step_boundary() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let request = json!({"command":"show clock\nshow inventory","multiline_mode":"split_lines","mode":"Login","targets":["edge"],"shared_session_id":ready["shared_session_id"]});
    let pending = server
        .client
        .call("POST", "/api/exec/batch-execute", request, StatusCode::OK);
    let cancel = async {
        let start = control(&mut socket).await?;
        socket.send(Message::Binary("unexpected\r".into())).await?;
        socket
            .send(Message::Text(
                json!({"type":"cancel_exec","run_id":start["run_id"]})
                    .to_string()
                    .into(),
            ))
            .await?;
        let rejected = control(&mut socket).await?;
        assert_eq!(rejected["type"], "input_rejected");
        assert_eq!(rejected["run_id"], start["run_id"]);
        let notice = control(&mut socket).await?;
        assert_eq!(notice["type"], "exec_notice");
        assert_eq!(notice["run_id"], start["run_id"]);
        assert_eq!(notice["message"], "cancellation_requested");
        finish_control(&mut socket, &start, "cancelled").await
    };
    let (result, output) = tokio::join!(pending, cancel);
    output?;
    assert_eq!(result["success"], false);
    assert!(
        !device
            .received_commands()
            .iter()
            .any(|cmd| cmd == "unexpected" || cmd == "show inventory")
    );
    server
        .client
        .call("POST", "/api/auth/logout", Value::Null, StatusCode::OK)
        .await;
    assert_eq!(control(&mut socket).await?["reason"], "session_expired");
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_cancels_while_waiting_for_device_without_sending_commands()
-> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let blocker = server
        .state
        .defaults
        .engine
        .acquire(&device.addr().ip().to_string(), device.port())
        .await;
    let workflow = json!({"name":"waiting","fail_fast":true,"blocks":[{
        "name":"first","fail_fast":true,"rollback_policy":"none",
        "steps":[{"run":{"kind":"command","mode":"Login","command":"show clock"}}]
    }]});
    let plan = json!({"name":"plan","stages":[{"name":"stage","strategy":"serial","jobs":[{
        "strategy":"serial","targets":["edge"],"action":{"kind":"tx_workflow","workflow":workflow}
    }]}]});
    for (route, mut request, expected) in [
        (
            "/api/exec/batch-execute",
            json!({"command":"show clock","mode":"Login","targets":["edge"]}),
            StatusCode::OK,
        ),
        (
            "/api/interactive/batch-execute",
            json!({"targets":["edge"],"content":"name = 'check'\nmode = 'Login'\ncommand = 'show clock'"}),
            StatusCode::OK,
        ),
        (
            "/api/tx/workflow",
            json!({"connection":{"connection_name":"edge"},"workflow":workflow}),
            StatusCode::CONFLICT,
        ),
        ("/api/orchestrate", json!({"plan":plan}), StatusCode::OK),
    ] {
        request["shared_session_id"] = ready["shared_session_id"].clone();
        let pending = server.client.call("POST", route, request, expected);
        let cancel = async {
            let start = control(&mut socket).await?;
            assert_eq!(start["owner"], "automated");
            for (run_id, message) in [
                (json!("stale_run"), "run_not_active"),
                (start["run_id"].clone(), "cancellation_requested"),
            ] {
                socket
                    .send(Message::Text(
                        json!({"type":"cancel_exec","run_id":run_id})
                            .to_string()
                            .into(),
                    ))
                    .await?;
                let notice = control(&mut socket).await?;
                assert_eq!(notice["message"], message);
                assert_eq!(notice["run_id"], run_id);
            }
            finish_control(&mut socket, &start, "cancelled").await
        };
        let (result, output) = timeout(WAIT, async { tokio::join!(pending, cancel) }).await?;
        assert!(output?.is_empty());
        assert_eq!(result["success"], false, "{route}: {result}");
    }
    assert!(device.received_commands().is_empty());
    drop(blocker);
    socket.send(Message::Binary("show clock\r".into())).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    assert_eq!(device.received_commands(), ["show clock"]);
    assert_eq!(device.shell_count(), 1);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_reports_shutdown_and_releases_slot() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    assert_eq!(control(&mut socket).await?["type"], "ready");
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    assert!(server.state.bastion.reserve().is_none());
    server.state.begin_shutdown();
    assert_eq!(
        control(&mut socket).await?,
        json!({"type":"closed","reason":"server_shutdown"})
    );
    assert!(matches!(next(&mut socket).await?, Message::Close(_)));
    server.state.bastion.drain().await;
    assert!(server.state.bastion.reserve().is_some());
    assert!(device.received_commands().is_empty());
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_resume_retains_handoff_during_upgrade() -> anyhow::Result<()> {
    use crate::application::bastion::Mode;
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let shared_id = ready["shared_session_id"].as_str().unwrap();
    let owner = Sha256::digest(server.client.session_value().as_bytes()).into();
    let registry = &server.state.bastion.sessions;
    let target = Mode::terminal_target(&id).await?.unwrap();
    let session = registry
        .lookup(&owner, Some(shared_id), "edge")
        .unwrap()
        .unwrap();
    let mut run = session.acquire("exec", false).await.unwrap();
    let start = control(&mut socket).await?;
    socket.close(None).await?;
    assert!(matches!(next(&mut socket).await?, Message::Close(_)));
    let mut resumed = registry.resume(&owner, shared_id, &target, WAIT).unwrap();
    assert!(registry.resume(&owner, shared_id, &target, WAIT).is_err());
    run.finish(true);
    drop(run);
    assert_eq!(
        resumed.stream.running.as_ref().unwrap().run_id,
        start["run_id"]
    );
    let end = resumed.stream.changes.try_recv()?;
    assert_eq!(end.run_id, start["run_id"]);
    assert_eq!(end.status, Some("success"));
    assert_eq!(end.position, resumed.stream.position);
    assert!(resumed.stream.output.try_recv().is_err());
    assert_eq!(device.shell_count(), 1);
    drop(resumed);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_rejects_stale_settings_for_saved_workflows() -> anyhow::Result<()> {
    use crate::domain::device::{DeviceEncoding, LinuxShellFlavor};
    use db::connection_store::{require_connection, store_connection};

    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let mut socket = server.open(&format!("terminals/{id}?mode=shared")).await?;
    let ready = control(&mut socket).await?;
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let workflow = json!({"name":"report","fail_fast":true,"blocks":[{
        "name":"check","fail_fast":true,"rollback_policy":"none",
        "steps":[{"run":{"kind":"command","mode":"Login","command":"show clock","timeout":5}}]
    }]});
    db::content_store::Content::TxWorkflow
        .create("report", &workflow.to_string())
        .await?;
    let original = require_connection("edge").await?;
    let mut changed_encoding = original.clone();
    changed_encoding.output_encoding = DeviceEncoding::Gbk;
    let mut changed_shell = original.clone();
    changed_shell.linux_shell_flavor = Some(LinuxShellFlavor::Fish);
    for settings in [changed_encoding, changed_shell] {
        store_connection("edge", settings).await?;
        let request = json!({"connection":{"connection_name":"edge"},"workflow_template_name":"report",
            "shared_session_id":ready["shared_session_id"],"shared_session_policy":"require_shared"});
        let error = server
            .client
            .call("POST", "/api/tx/workflow", request, StatusCode::CONFLICT)
            .await;
        assert_eq!(error["error"]["code"], "shared_session_unavailable");
    }
    assert!(device.received_commands().is_empty());
    assert_eq!(device.shell_count(), 1);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn shared_terminal_workflows_and_orchestration_reuse_pty_through_rollback()
-> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id) = shared_fixture().await?;
    let path = format!("terminals/{id}?mode=shared");
    let mut socket = server.open(&path).await?;
    let ready = control(&mut socket).await?;
    let shared = ready["shared_session_id"].as_str().unwrap();
    assert!(matches!(next(&mut socket).await?, Message::Binary(_)));
    let command = |text: &str| json!({"kind":"command","mode":"Login","command":text,"timeout":5});
    let mut workflow = json!({"name":"report","fail_fast":true,"blocks":[{
        "name":"first","fail_fast":true,"rollback_policy":"per_step",
        "steps":[{"run":command("show clock"),"rollback":command("show version")}]
    }]});
    let plan = json!({"name":"plan","stages":[{"name":"stage","strategy":"serial","jobs":[{
        "strategy":"serial","targets":["edge"],"action":{"kind":"tx_workflow","workflow":workflow}
    }]}]});
    for (field, value) in [
        ("ssh_security", "secure"),
        ("output_encoding", "gbk"),
        ("linux_shell_flavor", "fish"),
    ] {
        let body = json!({
            "connection":{"connection_name":"edge", (field):value},
            "workflow":workflow,
            "shared_session_id":shared,
        });
        let result = server
            .client
            .call("POST", "/api/tx/workflow", body, StatusCode::CONFLICT)
            .await;
        assert_eq!(result["error"]["code"], "shared_session_unavailable");
    }
    assert!(device.received_commands().is_empty());
    for (route, mut body) in [
        (
            "/api/tx/workflow",
            json!({"connection":{"connection_name":"edge"},"workflow":workflow}),
        ),
        ("/api/orchestrate", json!({"plan":plan})),
    ] {
        body["shared_session_id"] = json!(shared);
        body["shared_session_policy"] = json!("require_shared");
        let result = server
            .client
            .call("POST", route, body, StatusCode::OK)
            .await;
        assert_eq!(result["success"], true, "{result}");
        let start = control(&mut socket).await?;
        if route == "/api/tx/workflow" {
            let recording = result["data"]["recording_jsonl"].as_str().unwrap();
            let entry: Value = serde_json::from_str(recording.lines().next().unwrap())?;
            assert_eq!(entry["source"], "automated");
            assert_eq!(entry["run_id"], start["run_id"]);
        }
        assert!(
            finish_control(&mut socket, &start, "success")
                .await?
                .contains("show clock")
        );
    }
    workflow["blocks"].as_array_mut().unwrap().push(json!({"name":"fail","fail_fast":true,"rollback_policy":"none","steps":[{"run":command("make-error")}]}));
    db::content_store::Content::TxWorkflow
        .create("report", &workflow.to_string())
        .await?;
    let body = json!({"connection":{"connection_name":"edge"},"workflow_template_name":"report",
        "shared_session_id":shared,"shared_session_policy":"require_shared","pre_exec_policy":"reject_dirty_line"});
    let process = server
        .client
        .call("POST", "/api/tx/workflow", body.clone(), StatusCode::OK);
    let reconnect = async {
        let start = control(&mut socket).await?;
        assert_eq!(start["operation"], "tx_workflow");
        socket.close(None).await?;
        assert!(matches!(next(&mut socket).await?, Message::Close(_)));
        let mut resumed = server
            .open(&format!("{path}&resume_session_id={shared}"))
            .await?;
        let ready = control(&mut resumed).await?;
        assert_eq!(ready["owner"], "automated");
        let resumed_start = control(&mut resumed).await?;
        assert_eq!(resumed_start["run_id"], start["run_id"]);
        let bytes = finish_control(&mut resumed, &start, "failed").await?;
        assert!(
            bytes.contains("make-error") && bytes.contains("show version"),
            "{bytes}"
        );
        Ok::<_, anyhow::Error>(resumed)
    };
    let (response, resumed) = tokio::join!(process, reconnect);
    assert_eq!(response["success"], false);
    let result = &response["data"]["tx_workflow_result"];
    assert_eq!(result["committed"], false);
    assert_eq!(
        result["block_results"][0]["step_results"][0]["rollback_state"],
        "succeeded"
    );
    let mut socket = resumed?;
    socket.close(None).await?;
    server.state.bastion.drain().await;
    let error = server
        .client
        .call("POST", "/api/tx/workflow", body, StatusCode::CONFLICT)
        .await;
    assert_eq!(error["error"]["code"], "shared_session_unavailable");
    assert_eq!(device.shell_count(), 1);
    assert_eq!(
        device.received_commands(),
        [
            "show clock",
            "show clock",
            "show clock",
            "make-error",
            "show version"
        ]
    );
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

async fn terminal_fixture(
    options: BastionOptions,
) -> anyhow::Result<(Server, FakeSshDevice, String, i64)> {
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
    sqlx::query("UPDATE connections SET device_profile='cisco_ios' WHERE name='edge'")
        .execute(db::pool())
        .await?;
    Ok((Server::start(options).await?, device, id, revision))
}

fn check_pin(
    pins: &std::path::Path,
    device: &FakeSshDevice,
    id: &str,
    audit: &str,
) -> anyhow::Result<()> {
    let verified = std::fs::read_to_string(pins)?;
    assert_eq!(verified.lines().count(), 1);
    let fields: Vec<_> = verified.split_whitespace().collect();
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0], device.addr().to_string());
    assert!(fields[2].starts_with("SHA256:"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(pins)?.permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(audit.matches("host_key_tofu_pinned").count(), 1);
    let pinned = audit
        .lines()
        .find(|line| line.contains("host_key_tofu_pinned"))
        .unwrap();
    for field in [
        format!("connection_id={id}"),
        format!("host={}", device.addr().ip()),
        format!("port={}", device.port()),
        format!("algorithm={}", fields[1]),
        format!("fingerprint={}", fields[2]),
    ] {
        assert!(pinned.contains(&field), "missing {field}");
    }
    assert!(pinned.contains("trace_id="));
    Ok(())
}

#[tokio::test]
async fn terminal_pins_once_bridges_pty_and_revokes_on_logout_without_logging_input()
-> anyhow::Result<()> {
    let Some(mut logs) = super::isolated_audit_log()? else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id, revision) = terminal_fixture(BastionOptions {
        enable_terminal_proxy: true,
        ..Default::default()
    })
    .await?;
    let path = format!("terminals/{id}?expected_revision={revision}&term=xterm&cols=80&rows=24");
    let pins = root.path().join("bastion_known_hosts");
    assert!(!pins.exists());
    let mut sockets =
        futures_util::future::try_join_all((0..8).map(|_| server.open(&path))).await?;
    for first in &mut sockets {
        assert_eq!(control(first).await?["type"], "ready");
        first.close(None).await?;
    }
    let verified = std::fs::read_to_string(&pins)?;
    let mut socket = server.open(&path).await?;
    let ready = control(&mut socket).await?;
    assert_eq!(ready["type"], "ready", "{ready}");
    assert_eq!(std::fs::read_to_string(&pins)?, verified);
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
    check_pin(&pins, &device, &id, &audit)?;
    for field in [
        "session_expired",
        "terminal_proxy",
        "127.0.0.1",
        "started",
        "closed",
        &id,
        ready["session_id"].as_str().unwrap(),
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
async fn strict_terminals_require_an_existing_pin_in_both_modes() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id, _) = terminal_fixture(BastionOptions {
        enable_terminal_proxy: true,
        enable_shared_terminal_session: true,
        host_key_policy: crate::HostKeyPolicy::Strict,
        ..Default::default()
    })
    .await?;
    let pins = root.path().join("bastion_known_hosts");
    for mode in ["isolated", "shared"] {
        let mut socket = server.open(&format!("terminals/{id}?mode={mode}")).await?;
        let error = control(&mut socket).await?;
        assert_eq!(error["code"], "host_key_untrusted", "{error}");
        assert!(!pins.exists());
    }
    assert_eq!(device.shell_count(), 0);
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
    let verified = std::fs::read(&pins)?;
    let mut socket = server.open(&format!("terminals/{id}")).await?;
    assert_eq!(control(&mut socket).await?["type"], "ready");
    assert_eq!(std::fs::read(pins)?, verified);
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn terminal_store_failure_is_traced_without_disclosing_contents() -> anyhow::Result<()> {
    let Some(mut logs) = super::isolated_audit_log()? else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id, _) = terminal_fixture(BastionOptions {
        enable_terminal_proxy: true,
        ..Default::default()
    })
    .await?;
    let pins = root.path().join("bastion_known_hosts");
    let invalid = "malformed-private-record";
    std::fs::write(&pins, invalid)?;
    let mut socket = server.open(&format!("terminals/{id}")).await?;
    let error = control(&mut socket).await?;
    assert_eq!(error["code"], "host_key_untrusted");
    assert_eq!(device.shell_count(), 0);
    assert_eq!(std::fs::read_to_string(pins)?, invalid);
    logs.rewind()?;
    let mut audit = String::new();
    logs.read_to_string(&mut audit)?;
    let trace = error["trace_id"].as_str().unwrap();
    assert!(
        audit
            .lines()
            .any(|line| line.contains("host_key_store_failed")
                && line.contains(trace)
                && line.contains("InvalidData")
                && line.contains(&id))
    );
    for sensitive in [
        invalid,
        DEFAULT_PASSWORD,
        "malformed host-key record",
        "bastion_known_hosts",
    ] {
        assert!(!audit.contains(sensitive));
        assert!(!error.to_string().contains(sensitive));
    }
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn terminal_lock_wait_ends_on_expiry_or_logout_without_authentication() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, device, id, _) = terminal_fixture(BastionOptions {
        enable_terminal_proxy: true,
        proxy_max_lifetime_secs: 1.try_into()?,
        ..Default::default()
    })
    .await?;
    let pins = root.path().join("bastion_known_hosts");
    let lock = std::fs::File::create_new(&pins)?;
    lock.lock()?;
    for reason in ["max_lifetime", "session_expired"] {
        let mut socket = server.open(&format!("terminals/{id}")).await?;
        if reason == "session_expired" {
            server
                .client
                .call("POST", "/api/auth/logout", Value::Null, StatusCode::OK)
                .await;
        }
        assert_eq!(
            control(&mut socket).await?,
            json!({"type":"closed", "reason":reason})
        );
    }
    server.state.bastion.drain().await;
    drop(lock);
    server.stop().await;
    assert!(std::fs::read(pins)?.is_empty());
    assert_eq!(device.shell_count(), 0);
    Ok(())
}

#[tokio::test]
async fn terminal_rejects_replacement_device_without_overwriting_the_pin() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let _guard = db::override_test_db_path(root.path().join("rauto.db"));
    let (server, original, id) = shared_fixture().await?;
    let replacement = FakeSshDevice::spawn(DevicePersona::builtin("cisco_ios")?).await?;
    let relay = TcpListener::bind("127.0.0.1:0").await?;
    sqlx::query("UPDATE connections SET port=? WHERE name='edge'")
        .bind(relay.local_addr()?.port())
        .execute(db::pool())
        .await?;
    let pins = root.path().join("bastion_known_hosts");
    let mut verified = None;
    for (mode, device) in [
        ("isolated", &original),
        ("shared", &replacement),
        ("isolated", &replacement),
    ] {
        let mut socket = server.open(&format!("terminals/{id}?mode={mode}")).await?;
        let (mut upstream, _) = timeout(WAIT, relay.accept()).await??;
        let mut downstream = TcpStream::connect(device.addr()).await?;
        let forward = tokio::spawn(async move {
            tokio::io::copy_bidirectional(&mut upstream, &mut downstream).await
        });
        let event = control(&mut socket).await?;
        if let Some(expected) = &verified {
            assert_eq!(event["type"], "error");
            assert_eq!(event["code"], "host_key_untrusted", "{event}");
            assert!(event["trace_id"].as_str().unwrap().starts_with("trace_"));
            assert!(!event.to_string().contains(DEFAULT_PASSWORD));
            assert_eq!(&std::fs::read(&pins)?, expected);
        } else {
            assert_eq!(event["type"], "ready");
            verified = Some(std::fs::read(&pins)?);
            socket.close(None).await?;
        }
        server.state.bastion.drain().await;
        forward.abort();
    }
    assert_eq!(original.shell_count(), 1);
    assert_eq!(replacement.shell_count(), 0);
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
        assert!(!root.path().join("bastion_known_hosts").exists());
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
