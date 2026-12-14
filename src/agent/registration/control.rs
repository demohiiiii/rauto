use super::{AgentRegistrar, AppState, Arc, Duration, Result, info, sleep, timeout};
use std::collections::HashMap;

use netfact_protocol::agent::v1::{ControlHello, ControlReply, ControlResult, control_reply};
use netfact_protocol::control::{MAX_CONTROL_INFLIGHT, MAX_CONTROL_TIMEOUT_MS};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

impl AgentRegistrar {
    pub async fn start_control_loop(self: Arc<Self>, state: Arc<AppState>) {
        let mut shutdown = state.subscribe_shutdown();
        let mut delay = 1u64;
        loop {
            if *shutdown.borrow() {
                return;
            }
            let result = tokio::select! {
                _ = shutdown.changed() => return,
                result = self.control_session(state.clone()) => result,
            };
            if let Err(error) = result {
                tracing::warn!(code = ?error.code(), "netfact Agent control channel disconnected");
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                () = sleep(Duration::from_secs(delay)) => {},
            }
            delay = (delay * 2).min(30);
        }
    }

    async fn control_session(&self, state: Arc<AppState>) -> Result<(), Status> {
        let client = self
            .grpc
            .client()
            .await
            .map_err(|_| Status::unavailable("netfact client unavailable"))?;
        let (sender, receiver) = mpsc::channel(MAX_CONTROL_INFLIGHT + 1);
        sender
            .try_send(ControlReply {
                frame: Some(control_reply::Frame::Hello(ControlHello {
                    agent_id: self.config.agent.name.clone(),
                })),
            })
            .expect("empty control channel");
        let mut commands = open_control(&client, receiver, Duration::from_secs(10)).await?;
        info!(agent_id = %self.config.agent.name, "netfact Agent control channel connected");
        let mut tasks = JoinSet::new();
        let mut running: HashMap<String, AbortHandle> = HashMap::new();
        loop {
            tokio::select! {
                command = commands.message() => {
                    let Some(command) = command? else { return Ok(()); };
                    if command.cancel {
                        if let Some(handle) = running.remove(&command.request_id) { handle.abort(); }
                        continue;
                    }
                    if command.ready || command.request_id.is_empty() || command.request_id.len() > 128
                        || command.timeout_ms == 0 || command.timeout_ms > MAX_CONTROL_TIMEOUT_MS
                        || running.contains_key(&command.request_id) {
                        return Err(Status::invalid_argument("invalid control command"));
                    }
                    if running.len() >= MAX_CONTROL_INFLIGHT {
                        sender.try_send(result_reply(command.request_id, Err(Status::resource_exhausted("Agent concurrency limit"))))
                            .map_err(|_| Status::resource_exhausted("control reply queue is full"))?;
                        continue;
                    }
                    let id = command.request_id;
                    let task_id = id.clone();
                    let task_state = state.clone();
                    let handle = tasks.spawn(async move {
                        let result = timeout(Duration::from_millis(command.timeout_ms),
                            crate::agent::task_grpc_server::dispatch_control(task_state, &command.method, &command.payload)
                        ).await.unwrap_or_else(|_| Err(Status::deadline_exceeded("Agent task timed out; execution may have started")));
                        (task_id, result)
                    });
                    running.insert(id, handle);
                }
                completed = tasks.join_next(), if !tasks.is_empty() => {
                    match completed {
                        Some(Ok((id, result))) => {
                            running.remove(&id);
                            sender.try_send(result_reply(id, result))
                                .map_err(|_| Status::resource_exhausted("control reply queue is full"))?;
                        }
                        Some(Err(error)) if !error.is_cancelled() => {
                            if let Some(id) = running.iter().find(|(_, handle)| handle.id() == error.id())
                                .map(|(id, _)| id.clone()) {
                                running.remove(&id);
                                sender.try_send(result_reply(id, Err(Status::internal("Agent task terminated"))))
                                    .map_err(|_| Status::resource_exhausted("control reply queue is full"))?;
                            }
                        }
                        _ => {},
                    }
                }
            }
        }
    }
}

async fn open_control(
    client: &netfact_protocol::client::Client,
    receiver: mpsc::Receiver<ControlReply>,
    deadline: Duration,
) -> Result<tonic::Streaming<netfact_protocol::agent::v1::ControlCommand>, Status> {
    timeout(deadline, async {
        let mut commands = client
            .agent_reporting()
            .open_control_channel(client.request(ReceiverStream::new(receiver), false))
            .await?
            .into_inner();
        if !commands.message().await?.is_some_and(|frame| frame.ready) {
            return Err(Status::failed_precondition("control handshake failed"));
        }
        Ok(commands)
    })
    .await
    .map_err(|_| Status::deadline_exceeded("control handshake timed out"))?
}

fn result_reply(id: String, result: Result<Vec<u8>, Status>) -> ControlReply {
    let result = match result {
        Ok(payload) => ControlResult {
            request_id: id,
            payload,
            status_code: 0,
            status_message: String::new(),
        },
        Err(error) => ControlResult {
            request_id: id,
            payload: vec![],
            status_code: error.code() as i32,
            status_message: error.message().chars().take(1024).collect(),
        },
    };
    ControlReply {
        frame: Some(control_reply::Frame::Result(result)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netfact_protocol::client::{Client, ConnectOptions, Credentials};

    #[tokio::test]
    async fn silent_peer_cannot_stall_control_open_before_headers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let options = ConnectOptions {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            ca_pem: None,
            server_name: None,
            allow_insecure: true,
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(2),
        };
        let client = Client::connect_with_credentials(
            options,
            Credentials::None {
                agent_id: Some("test".into()),
            },
            "test",
        )
        .await
        .unwrap();
        let (_socket, _) = listener.accept().await.unwrap();
        let (_sender, receiver) = mpsc::channel(1);
        let result = timeout(
            Duration::from_secs(2),
            open_control(&client, receiver, Duration::from_millis(50)),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().code(), tonic::Code::DeadlineExceeded);
    }
}
