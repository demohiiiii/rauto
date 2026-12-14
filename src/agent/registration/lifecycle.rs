use super::*;

impl AgentRegistrar {
    pub fn agent_name(&self) -> &str {
        &self.config.agent.name
    }

    pub fn new(config: AgentConfig) -> Self {
        Self {
            grpc: NetfactGrpcClient::new(config.clone()),
            config,
            runtime: Arc::new(Mutex::new(RegistrarRuntime::default())),
            syncing_inventory: Arc::new(AtomicBool::new(false)),
            updating_status: Arc::new(AtomicBool::new(false)),
        }
    }

    pub async fn snapshot(&self) -> RegistrarSnapshot {
        let runtime = self.runtime.lock().await;
        RegistrarSnapshot {
            registered_at: runtime.registered_at.clone(),
            last_heartbeat_at: runtime.last_heartbeat_at.clone(),
        }
    }

    pub async fn register(&self, bind: &str, port: u16) -> Result<()> {
        {
            let mut runtime = self.runtime.lock().await;
            runtime.bind = Some(bind.to_string());
            runtime.port = Some(port);
        }

        let mut delay_secs = 5u64;
        let mut attempts = 0u64;
        loop {
            attempts += 1;
            match self.try_register_once(bind, port).await {
                Ok(()) => {
                    if let Err(err) = self.sync_device_inventory().await {
                        warn!("initial device inventory sync failed: {}", err);
                    }
                    if let Err(err) = self.update_device_statuses(5).await {
                        warn!("initial device status update failed: {}", err);
                    }
                    info!(
                        "agent '{}' registered to netfact-db over gRPC",
                        self.config.agent.name
                    );
                    return Ok(());
                }
                Err(err) => {
                    warn!("agent registration attempt {} failed: {}", attempts, err);
                    sleep(Duration::from_secs(delay_secs)).await;
                    delay_secs = (delay_secs.saturating_mul(2)).min(60);
                }
            }
        }
    }

    pub async fn start_heartbeat_loop(self: Arc<Self>, state: Arc<AppState>) {
        let mut ticker = interval(Duration::from_secs(self.config.agent.heartbeat_interval));
        let mut consecutive_failures = 0u32;

        loop {
            ticker.tick().await;
            match self.send_heartbeat(&state).await {
                Ok(()) => {
                    consecutive_failures = 0;
                    if let Err(err) = self.trigger_device_inventory_sync_if_changed(5).await {
                        warn!("device inventory change detection failed: {}", err);
                    }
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
                        let (bind, port) = {
                            let runtime = self.runtime.lock().await;
                            (runtime.bind.clone(), runtime.port)
                        };
                        if let (Some(bind), Some(port)) = (bind, port) {
                            if let Err(register_err) = self.register(&bind, port).await {
                                error!("agent re-registration failed: {}", register_err);
                            } else {
                                consecutive_failures = 0;
                            }
                        }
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

    pub async fn start_probe_report_loop(self: Arc<Self>) {
        let interval_secs = self.config.agent.probe_report_interval;
        if interval_secs == 0 {
            info!(
                "periodic device probe reporting disabled for agent '{}'",
                self.config.agent.name
            );
            return;
        }

        info!(
            "periodic device probe reporting enabled for agent '{}' every {}s",
            self.config.agent.name, interval_secs
        );
        let mut ticker = interval(Duration::from_secs(interval_secs));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        ticker.tick().await;

        loop {
            ticker.tick().await;
            match self.update_device_statuses_if_idle(5).await {
                Ok(true) => {}
                Ok(false) => {}
                Err(err) => warn!("periodic device probe report failed: {}", err),
            }
        }
    }

    async fn try_register_once(&self, bind: &str, port: u16) -> Result<()> {
        let advertise_host = resolve_advertise_host(bind, &self.config.netfact.endpoint)
            .with_context(|| format!("failed to resolve advertise host from bind '{}'", bind))?;
        let version = env!("CARGO_PKG_VERSION").to_string();
        let capabilities = list_agent_capabilities()?;
        let connections_count = count_connections()?;
        let templates_count = count_templates().map_err(|e| anyhow!(e.message))?;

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
        self.grpc.register_agent(payload).await?;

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
        let connections_count = count_connections()?;
        let templates_count = count_templates().map_err(|e| anyhow!(e.message))?;
        let uptime_seconds = state.uptime_seconds();

        let payload = GrpcHeartbeatRequest {
            name: self.config.agent.name.clone(),
            status,
            running_tasks,
            connections_count,
            templates_count,
            uptime_seconds,
        };
        self.grpc.send_heartbeat(payload).await?;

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
