use super::{AppState, InventoryAccess, error};
use crate::application::bastion::{Mode, Upstream};
use crate::infrastructure::{db::inventory_catalog::BastionTarget, runtime::new_id};
use crate::web::auth::SessionLifetime;
use axum::{
    Extension, RequestPartsExt, Router,
    extract::{
        ConnectInfo, Path, Query, Request, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{StatusCode, header},
    response::Response,
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use rneter::session::interactive::{InteractiveShell, PtySize};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until, timeout};

const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

mod shared;

#[derive(Clone, Copy)]
enum Endpoint {
    Terminal,
    Tunnel,
}

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/integrations/v1/terminals/{connection_id}",
            get(open).layer(Extension(Endpoint::Terminal)),
        )
        .route(
            "/api/integrations/v1/tunnels/{connection_id}",
            get(open).layer(Extension(Endpoint::Tunnel)),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    mode: Option<TerminalMode>,
    resume_session_id: Option<String>,
    expected_revision: Option<i64>,
    cols: Option<u16>,
    rows: Option<u16>,
    term: Option<String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum TerminalMode {
    Isolated,
    Shared,
}

fn dimensions(cols: u16, rows: u16) -> Option<PtySize> {
    if !(1..=4096).contains(&cols) || !(1..=4096).contains(&rows) {
        return None;
    }
    Some(PtySize {
        cols: cols.into(),
        rows: rows.into(),
        width: 0,
        height: 0,
    })
}

impl Options {
    fn mode(self, endpoint: Endpoint) -> Option<Mode> {
        if matches!(endpoint, Endpoint::Tunnel) {
            return (self.mode.is_none()
                && self.cols.is_none()
                && self.rows.is_none()
                && self.term.is_none())
            .then_some(Mode::Tunnel);
        }
        let size = dimensions(self.cols.unwrap_or(120), self.rows.unwrap_or(36))?;
        let term = self.term.unwrap_or_else(|| "xterm-256color".into());
        if !(1..=64).contains(&term.len())
            || !term
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._+".contains(&byte))
        {
            return None;
        }
        Some(Mode::Terminal { term, size })
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Ping { ts: u64 },
    Resize { cols: u16, rows: u16 },
    CancelExec { run_id: String },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event<'a> {
    Ready {
        session_id: &'a str,
        connection_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        protocol: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        device_name: Option<&'a str>,
    },
    Pong {
        ts: u64,
    },
    Error {
        code: &'static str,
        message: &'static str,
        trace_id: &'a str,
    },
    Closed {
        reason: &'static str,
    },
}

struct Session {
    trace_id: String,
    session_id: String,
    target: BastionTarget,
    mode: Mode,
    peer: Option<SocketAddr>,
}

async fn open(
    State(state): State<Arc<AppState>>,
    Extension(access): Extension<InventoryAccess>,
    Extension(lifetime): Extension<SessionLifetime>,
    Extension(endpoint): Extension<Endpoint>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let (mut parts, _) = request.into_parts();
    let config = state.bastion.options;
    let enabled = match endpoint {
        Endpoint::Terminal => config.enable_terminal_proxy,
        Endpoint::Tunnel => config.enable_connection_tunnel,
    };
    if !enabled
        || access != InventoryAccess::WebManager
        || parts.headers.contains_key(header::ORIGIN)
    {
        return error(StatusCode::FORBIDDEN, "forbidden", "Bastion access denied");
    }
    let invalid = || {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "Invalid proxy options",
        )
    };
    let Ok(Query(mut options)) = Query::<Options>::try_from_uri(&parts.uri) else {
        return invalid();
    };
    let expected = options.expected_revision;
    let shared = matches!(options.mode, Some(TerminalMode::Shared));
    let resume = options.resume_session_id.take();
    if resume.is_some() && !shared {
        return invalid();
    }
    let Some(mode) = options.mode(endpoint) else {
        return invalid();
    };
    if shared && !config.enable_shared_terminal_session {
        return error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Shared terminal disabled",
        );
    }
    let permit = if resume.is_some() {
        None
    } else if let Some(slot) = state.bastion.reserve() {
        Some(slot)
    } else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_sessions",
            "Proxy session limit reached",
        );
    };
    let target = match mode.target(&id).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                "connection_not_found",
                "Enabled SSH connection not found",
            );
        }
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "inventory_read_failed",
                "Cannot read proxy target",
            );
        }
    };
    if expected.is_some_and(|revision| revision != target.revision) {
        return error(
            StatusCode::CONFLICT,
            "snapshot_changed",
            "Connection revision changed",
        );
    }
    let Ok(upgrade) = parts.extract::<WebSocketUpgrade>().await else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_upgrade",
            "WebSocket upgrade required",
        );
    };
    let prefix = match endpoint {
        Endpoint::Terminal => "term",
        Endpoint::Tunnel => "tun",
    };
    let session = Session {
        session_id: format!("{prefix}_{}", new_id()),
        trace_id: format!("trace_{}", new_id()),
        target,
        mode,
        peer: parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|info| info.0),
    };
    let upgrade = upgrade.max_message_size(65536).max_frame_size(65536);
    if shared {
        let Some(owner) = parts.extensions.get::<super::WebSubject>() else {
            return error(StatusCode::FORBIDDEN, "forbidden", "Web session required");
        };
        return shared::open(state, session, lifetime, owner.0, resume, permit, upgrade);
    }
    upgrade.on_upgrade(move |socket| async move {
        let _slot = permit;
        session.run(socket, state, lifetime).await;
    })
}

impl Session {
    fn audit(&self, phase: &str, reason: &str, elapsed: Duration) {
        tracing::info!(trace_id = %self.trace_id, session_id = %self.session_id,
            connection_id = %self.target.id, mode = self.mode.name(), client = ?self.peer,
            phase, reason, elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX), "bastion session");
    }

    async fn run(self, mut socket: WebSocket, state: Arc<AppState>, lifetime: SessionLifetime) {
        let options = state.bastion.options;
        let mut shutdown = state.subscribe_shutdown();
        let started = Instant::now();
        self.audit("started", "opening", Duration::ZERO);
        let mut upstream = None;
        let reason = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => "server_shutdown",
            _ = lifetime.ended() => "session_expired",
            _ = sleep(Duration::from_secs(options.proxy_max_lifetime_secs.get().into())) => "max_lifetime",
            reason = self.bridge(&mut socket, &mut upstream, &state) => reason,
        };
        if let Some(upstream) = upstream {
            upstream.close().await;
        }
        let _ = timeout(Duration::from_secs(1), async {
            if matches!(self.mode, Mode::Terminal { .. }) && reason != "client_closed" {
                let _ = send(&mut socket, Event::Closed { reason }).await;
            }
            let _ = SinkExt::close(&mut socket).await;
        })
        .await;
        self.audit("closed", reason, started.elapsed());
    }

    async fn bridge(
        &self,
        socket: &mut WebSocket,
        upstream: &mut Option<Upstream>,
        state: &AppState,
    ) -> &'static str {
        let idle = Duration::from_secs(state.bastion.options.proxy_idle_timeout_secs.get().into());
        let connect_deadline = Instant::now() + idle;
        let connecting = Upstream::connect(
            &self.target,
            &self.mode,
            state.defaults.ssh_security,
            state.bastion.options.host_key_policy,
            &self.trace_id,
        );
        tokio::pin!(connecting);
        let connected = loop {
            tokio::select! {
                _ = sleep_until(connect_deadline) => return "idle_timeout",
                result = &mut connecting => break result,
                frame = socket.recv() => match frame {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Text(_) | Message::Binary(_))) => return "protocol_error",
                    _ => return "client_closed",
                }
            }
        };
        let stream = match connected {
            Ok(stream) => upstream.insert(stream),
            Err(failure) => {
                let _ = send(
                    socket,
                    Event::Error {
                        code: failure.code(),
                        message: "Cannot open upstream session",
                        trace_id: &self.trace_id,
                    },
                )
                .await;
                return failure.code();
            }
        };
        let terminal = matches!(self.mode, Mode::Terminal { .. });
        if !send(
            socket,
            Event::Ready {
                session_id: &self.session_id,
                connection_id: &self.target.id,
                protocol: terminal.then_some("ssh"),
                device_name: terminal.then_some(&self.target.name),
            },
        )
        .await
        {
            return "client_closed";
        }
        match stream {
            Upstream::Tunnel(tcp) => tunnel(socket, tcp, idle).await,
            Upstream::Terminal(shell) => terminal_io(socket, shell, idle).await,
        }
    }
}

async fn tunnel(socket: &mut WebSocket, tcp: &mut TcpStream, idle: Duration) -> &'static str {
    let (mut sender, mut receiver) = socket.split();
    let (mut reader, mut writer) = tcp.split();
    let activity = Notify::new();
    let upload = async {
        loop {
            match receiver.next().await {
                Some(Ok(Message::Binary(bytes))) if !bytes.is_empty() => {
                    if !matches!(
                        timeout(WRITE_TIMEOUT, writer.write_all(&bytes)).await,
                        Ok(Ok(()))
                    ) {
                        return "upstream_error";
                    }
                    activity.notify_one();
                }
                Some(Ok(Message::Text(_))) => return "protocol_error",
                Some(Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => (),
                _ => return "client_closed",
            }
        }
    };
    let download = async {
        loop {
            let mut buffer = bytes::BytesMut::with_capacity(32768);
            match reader.read_buf(&mut buffer).await {
                Ok(0) => return "eof",
                Ok(_) => {
                    if !matches!(
                        timeout(WRITE_TIMEOUT, sender.send(Message::Binary(buffer.freeze()))).await,
                        Ok(Ok(()))
                    ) {
                        return "client_closed";
                    }
                    activity.notify_one();
                }
                Err(_) => return "upstream_error",
            }
        }
    };
    let inactivity = async { while timeout(idle, activity.notified()).await.is_ok() {} };
    tokio::select! {
        reason = upload => reason,
        reason = download => reason,
        _ = inactivity => "idle_timeout",
    }
}

async fn terminal_io(
    socket: &mut WebSocket,
    shell: &mut InteractiveShell,
    idle: Duration,
) -> &'static str {
    let mut deadline = Instant::now() + idle;
    loop {
        let input = tokio::select! {
            _ = sleep_until(deadline) => return "idle_timeout",
            output = shell.read() => {
                let Some(bytes) = output else { return "eof" };
                if !send_frame(socket, Message::Binary(bytes)).await {
                    return "client_closed";
                }
                deadline = Instant::now() + idle;
                continue;
            },
            input = socket.recv() => input,
        };
        match input {
            Some(Ok(Message::Binary(bytes))) if !bytes.is_empty() => {
                if !matches!(timeout(WRITE_TIMEOUT, shell.write(bytes)).await, Ok(Ok(()))) {
                    return "upstream_error";
                }
                deadline = Instant::now() + idle;
            }
            Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                Ok(Control::Ping { ts }) => {
                    if !send(socket, Event::Pong { ts }).await {
                        return "client_closed";
                    }
                }
                Ok(Control::Resize { cols, rows }) => {
                    let Some(size) = dimensions(cols, rows) else {
                        return "protocol_error";
                    };
                    if !matches!(timeout(WRITE_TIMEOUT, shell.resize(size)).await, Ok(Ok(()))) {
                        return "upstream_error";
                    }
                }
                Ok(Control::CancelExec { .. }) | Err(_) => return "protocol_error",
            },
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_))) => (),
            _ => return "client_closed",
        }
    }
}

async fn send(socket: &mut WebSocket, event: Event<'_>) -> bool {
    let Ok(text) = serde_json::to_string(&event) else {
        return false;
    };
    send_frame(socket, Message::Text(text.into())).await
}

async fn send_frame(socket: &mut WebSocket, frame: Message) -> bool {
    matches!(timeout(WRITE_TIMEOUT, socket.send(frame)).await, Ok(Ok(())))
}
