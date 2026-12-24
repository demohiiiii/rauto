use super::*;

impl AgentRegistrar {
    pub fn agent_name(&self) -> &str {
        &self.config.agent.name
    }

    pub fn new(config: AgentConfig) -> Self {
        Self {
            grpc: NetfactGrpcClient::new(config.clone()),
            config,
            runtime: Mutex::new(RegistrarRuntime::default()),
            inventory_updates: watch::Sender::new(0),
        }
    }

    pub async fn snapshot(&self) -> RegistrarSnapshot {
        let runtime = self.runtime.lock().await;
        RegistrarSnapshot {
            registered_at: runtime.registered_at.clone(),
            last_heartbeat_at: runtime.last_heartbeat_at.clone(),
        }
    }

    pub(crate) async fn run(self: Arc<Self>, state: Arc<AppState>, bind: String, port: u16) {
        let mut shutdown = state.subscribe_shutdown();
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return,
            () = self.register(&bind, port) => (),
        }
        let mut workers = tokio::task::JoinSet::new();
        workers.spawn(Arc::clone(&self).start_control_loop(Arc::clone(&state)));
        workers.spawn(Arc::clone(&self).start_heartbeat_loop(state, bind, port));
        workers.spawn(self.start_device_sync_loop());
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => (),
            _ = workers.join_next() => (),
        }
        workers.shutdown().await;
    }

    async fn register(&self, bind: &str, port: u16) {
        let mut delay_secs = 5u64;
        let mut attempts = 0u64;
        loop {
            attempts += 1;
            match self.try_register_once(bind, port).await {
                Ok(()) => {
                    self.inventory_updates
                        .send_modify(|generation| *generation = generation.wrapping_add(1));
                    info!(
                        "agent '{}' registered to netfact-db over gRPC",
                        self.config.agent.name
                    );
                    return;
                }
                Err(err) => {
                    warn!("agent registration attempt {} failed: {}", attempts, err);
                    sleep(Duration::from_secs(delay_secs)).await;
                    delay_secs = (delay_secs.saturating_mul(2)).min(60);
                }
            }
        }
    }

    async fn start_heartbeat_loop(self: Arc<Self>, state: Arc<AppState>, bind: String, port: u16) {
        let mut ticker = interval(Duration::from_secs(self.config.agent.heartbeat_interval));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut consecutive_failures = 0u32;

        loop {
            ticker.tick().await;
            match self.send_heartbeat(&state).await {
                Ok(()) => {
                    consecutive_failures = 0;
                    self.inventory_changed();
                }
                Err(err) => {
                    consecutive_failures += 1;
                    if consecutive_failures >= 5
                        || err
                            .downcast_ref::<tonic::Status>()
                            .is_some_and(|s| s.code() == tonic::Code::NotFound)
                    {
                        error!(
                            "agent heartbeat failed {} times, retrying registration: {}",
                            consecutive_failures, err
                        );
                        self.register(&bind, port).await;
                        consecutive_failures = 0;
                    } else if consecutive_failures >= 3 {
                        error!(
                            "agent heartbeat failed {} times: {}",
                            consecutive_failures, err
                        );
                    } else {
                        warn!("agent heartbeat failed: {}", err);
                    }
                }
            }
        }
    }

    async fn try_register_once(&self, bind: &str, port: u16) -> Result<()> {
        let advertise_host = resolve_advertise_host(bind, &self.config.netfact.endpoint)
            .with_context(|| format!("failed to resolve advertise host from bind '{}'", bind))?;
        let version = env!("CARGO_PKG_VERSION").to_string();
        let capabilities = list_agent_capabilities().await?;
        let (connections_count, templates_count, _) = agent_counts().await?;

        let payload = GrpcRegisterAgentRequest {
            name: self.config.agent.name.clone(),
            host: advertise_host.clone(),
            port: port as u32,
            version,
            capabilities,
            connections_count,
            templates_count,
            heartbeat_interval_seconds: self.config.agent.heartbeat_interval as u32,
        };
        anyhow::ensure!(
            self.grpc.register_agent(payload).await?.success,
            "Agent registration rejected"
        );

        info!(
            "agent '{}' registration advertised address {}:{}",
            self.config.agent.name, advertise_host, port
        );
        let mut runtime = self.runtime.lock().await;
        runtime.registered_at = Some(Utc::now().to_rfc3339());
        Ok(())
    }

    async fn send_heartbeat(&self, state: &Arc<AppState>) -> Result<()> {
        let running_tasks = state.running_task_count();
        let status = "online".to_string();
        let (connections_count, templates_count, _) = agent_counts().await?;
        let uptime_seconds = state.uptime_seconds();

        let payload = GrpcHeartbeatRequest {
            name: self.config.agent.name.clone(),
            status,
            running_tasks,
            connections_count,
            templates_count,
            uptime_seconds,
        };
        anyhow::ensure!(
            self.grpc.send_heartbeat(payload).await?.success,
            "Agent heartbeat rejected"
        );

        let mut runtime = self.runtime.lock().await;
        runtime.last_heartbeat_at = Some(Utc::now().to_rfc3339());
        Ok(())
    }

    pub async fn shutdown_notify(&self) {
        let request = self.grpc.notify_offline(GrpcOfflineRequest {
            name: self.config.agent.name.clone(),
        });
        match timeout(Duration::from_secs(3), request).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => warn!("agent shutdown notification failed: {}", err),
            Err(err) => warn!("agent shutdown notification timed out: {}", err),
        }
    }
}
