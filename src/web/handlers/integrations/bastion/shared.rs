use super::*;
use crate::application::shared_sessions::{
    Attachment, ControlChange, SharedSession, TerminalProfile, TerminalStream,
};
use crate::config::template_loader;
use crate::web::models::ConnectionRequest;
use bytes::Bytes;
use rneter::session::live::{LiveError, LiveSharedSession};
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, broadcast};

pub(super) fn open(
    state: Arc<AppState>,
    session: Session,
    lifetime: SessionLifetime,
    owner: [u8; 32],
    resume: Option<String>,
    permit: Option<OwnedSemaphorePermit>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let registry = state.bastion.sessions.clone();
    let config = state.bastion.options;
    let grace = Duration::from_secs(config.shared_session_detach_grace_secs.into());
    if let Some(id) = resume {
        let attachment = match registry.resume(&owner, &id, &session.target, grace) {
            Ok(attachment) => attachment,
            Err(reason) => {
                return error(
                    reason.http_status(),
                    reason.code(),
                    "Cannot resume shared terminal",
                );
            }
        };
        return upgrade.on_upgrade(move |socket| async move {
            let Mode::Terminal { size, .. } = session.mode else {
                return;
            };
            if matches!(
                timeout(WRITE_TIMEOUT, attachment.session.live.resize(size)).await,
                Ok(Ok(()))
            ) {
                session.attach(socket, attachment, lifetime).await;
            }
        });
    }
    let Some(reservation) = registry.reserve(owner, &session.target.id) else {
        return error(
            StatusCode::CONFLICT,
            "shared_session_unavailable",
            "Terminal already open",
        );
    };
    upgrade.on_upgrade(move |mut socket| async move {
        let mut shutdown = state.subscribe_shutdown();
        let idle = Duration::from_secs(config.proxy_idle_timeout_secs.get().into());
        let expires = Instant::now() + Duration::from_secs(config.proxy_max_lifetime_secs.get().into());
        let result = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => Err("server_shutdown"),
            _ = lifetime.clone().ended() => Err("session_expired"),
            _ = sleep_until(expires) => Err("max_lifetime"),
            _ = sleep(idle) => Err("idle_timeout"),
            _ = socket.recv() => return,
            result = session.connect_live(&state) => result,
        };
        let (live, output, profile) = match result {
            Ok(connected) => connected,
            Err(code) => {
                session.audit("closed", code, Duration::ZERO);
                send(&mut socket, Event::Error { code, message: "Cannot open shared terminal", trace_id: &session.trace_id }).await;
                return;
            }
        };
        let Ok(attachment) = registry.register(&state.defaults.engine, &reservation, session.target.clone(), profile, live, output) else {
            send(&mut socket, Event::Error { code: "shared_session_unavailable", message: "Cannot register shared terminal", trace_id: &session.trace_id }).await;
            return;
        };
        let active = attachment.session.clone();
        let login = lifetime.clone();
        let trace_id = session.trace_id.clone();
        tokio::spawn(async move {
            let _slot = permit;
            let _reservation = reservation;
            let reason = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => "server_shutdown",
                _ = login.ended() => "session_expired",
                _ = sleep_until(expires) => "max_lifetime",
                _ = active.wait_detached(grace) => "detach_timeout",
                _ = wait_idle(&active, idle) => "idle_timeout",
                _ = active.live.closed() => "eof",
            };
            registry.remove(&active.id, reason);
            let _ = timeout(WRITE_TIMEOUT, active.live.close()).await;
            tracing::info!(%trace_id, shared_session_id=%active.id, connection_id=%active.target.id, reason, "shared terminal closed");
        });
        session.attach(socket, attachment, lifetime).await;
    })
}

async fn wait_idle(active: &SharedSession, idle: Duration) {
    loop {
        if timeout(idle, active.traffic.notified()).await.is_err() && active.current().is_none() {
            return;
        }
    }
}

impl Session {
    async fn connect_live(
        &self,
        state: &AppState,
    ) -> Result<
        (
            LiveSharedSession,
            broadcast::Receiver<Bytes>,
            TerminalProfile,
        ),
        &'static str,
    > {
        let conn = state
            .resolve_connection(Some(ConnectionRequest {
                connection_name: Some(self.target.name.clone()),
                ..Default::default()
            }))
            .await
            .map_err(|_| "credential_unavailable")?;
        let profile =
            TerminalProfile::resolve(&self.target, &conn).map_err(|_| "snapshot_changed")?;
        if template_loader::is_autodetect_profile_name(&conn.device_profile) {
            return Err("device_profile_required");
        }
        let mut handler = template_loader::load_device_profile_for_connection(
            &conn.device_profile,
            conn.linux_shell_flavor,
        )
        .map_err(|_| "device_profile_unavailable")?;
        if let Some(password) = conn.enable_password {
            handler
                .dyn_param
                .insert("EnablePassword".into(), format!("{password}\n"));
        }
        let Upstream::Terminal(shell) = Upstream::connect(
            &self.target,
            &self.mode,
            Some(conn.ssh_security),
            state.bastion.options.host_key_policy,
            &self.trace_id,
        )
        .await
        .map_err(|failure| failure.code())?
        else {
            return Err("invalid_query");
        };
        let (live, output) =
            LiveSharedSession::start(*shell, handler, conn.output_encoding.to_text_encoding());
        Ok((live, output, profile))
    }

    async fn attach(
        &self,
        mut socket: WebSocket,
        mut attachment: Attachment,
        lifetime: SessionLifetime,
    ) {
        let active = &attachment.session;
        tracing::info!(trace_id=%self.trace_id, session_id=%self.session_id, shared_session_id=%active.id, connection_id=%active.target.id, "shared terminal attached");
        let reason = tokio::select! {
            biased;
            _ = lifetime.ended() => "session_expired",
            reason = self.bridge_live(&mut socket, active, &mut attachment.stream) => reason,
        };
        tracing::info!(trace_id=%self.trace_id, session_id=%self.session_id, shared_session_id=%active.id, connection_id=%active.target.id, reason, "shared terminal detached");
        drop(attachment);
        if reason != "client_closed" {
            send(&mut socket, Event::Closed { reason }).await;
        }
        let _ = timeout(WRITE_TIMEOUT, SinkExt::close(&mut socket)).await;
    }

    async fn bridge_live(
        &self,
        socket: &mut WebSocket,
        active: &SharedSession,
        stream: &mut TerminalStream,
    ) -> &'static str {
        let TerminalStream {
            running,
            changes,
            position,
            output,
        } = stream;
        let ready = json!({
            "type":"ready", "mode":"shared", "session_id":self.session_id,
            "shared_session_id":active.id, "connection_id":active.target.id,
            "protocol":"ssh", "device_name":active.target.name, "device_profile":active.profile.name,
            "owner":if running.is_some() {"automated"} else {"interactive"},
            "device_mode":running.as_ref().map(|run| &run.mode)
        });
        if !text(socket, ready).await {
            return "client_closed";
        }
        if let Some(run) = running.as_ref()
            && !change(socket, run).await
        {
            return "client_closed";
        }
        loop {
            tokio::select! {
                biased;
                event = changes.recv() => {
                    let Ok(event) = event else {return "resync_required"};
                    while *position < event.position {
                        let Ok(data) = output.try_recv() else {return "resync_required"};
                        if !send_frame(socket, Message::Binary(data)).await {return "client_closed";}
                        *position += 1;
                    }
                    if !change(socket, &event).await {return "client_closed";}
                    *running = event.status.is_none().then_some(event);
                }
                frame = socket.recv() => match frame {
                    Some(Ok(Message::Binary(data))) if !data.is_empty() => {
                        let run = running.clone().or_else(||active.current());
                        let result = if run.is_some() {
                            Err(LiveError::AutomatedRunning)
                        } else {
                            match timeout(WRITE_TIMEOUT, active.live.write_interactive(data)).await {
                                Ok(result) => result,
                                Err(_) => return "upstream_error",
                            }
                        };
                        match result {
                            Ok(()) => active.traffic.notify_one(),
                            Err(LiveError::AutomatedRunning) => {
                                let id = run.or_else(||active.current()).map(|run|run.run_id);
                                if !text(socket, json!({"type":"input_rejected","reason":"automated_running","run_id":id})).await {return "client_closed";}
                            }
                            Err(_) => return "upstream_error",
                        }
                    }
                    Some(Ok(Message::Text(data))) => match serde_json::from_str(&data) {
                        Ok(Control::Ping {ts}) => if !send(socket, Event::Pong{ts}).await { return "client_closed"; },
                        Ok(Control::Resize{cols,rows}) => {
                            let Some(size) = dimensions(cols,rows) else {return "protocol_error"};
                            if !matches!(timeout(WRITE_TIMEOUT, active.live.resize(size)).await, Ok(Ok(()))) { return "upstream_error"; }
                        }
                        Ok(Control::CancelExec {run_id}) => {
                            let accepted = active.cancel(&run_id);
                            let message = if accepted {"cancellation_requested"} else {"run_not_active"};
                            if !text(socket, json!({"type":"exec_notice","run_id":run_id,"level":"info","message":message})).await {return "client_closed";}
                        }
                        Err(_) => return "protocol_error",
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_))) => (),
                    _ => return "client_closed",
                },
                frame = output.recv() => {
                    let data = match frame {
                        Ok(data) => data,
                        Err(broadcast::error::RecvError::Lagged(_)) => return "resync_required",
                        Err(broadcast::error::RecvError::Closed) => return active.close_reason(),
                    };
                    active.traffic.notify_one();
                    if !send_frame(socket, Message::Binary(data)).await { return "client_closed"; }
                    *position += 1;
                }
            }
        }
    }
}

async fn text(socket: &mut WebSocket, value: serde_json::Value) -> bool {
    send_frame(socket, Message::Text(value.to_string().into())).await
}

async fn change(socket: &mut WebSocket, run: &ControlChange) -> bool {
    let event = if let Some(status) = run.status {
        json!({"type":"control_changed","owner":"interactive","run_id":run.run_id,"status":status,"device_mode":run.mode})
    } else {
        json!({"type":"control_changed","owner":"automated","run_id":run.run_id,"operation":run.operation,"title":run.operation,"cancellable":true})
    };
    text(socket, event).await
}
