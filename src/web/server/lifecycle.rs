use super::{AppState, Arc, Future, Result, Router, RuntimeLock, Sink, TcpListener};
use crate::interfaces::runtime::start_control_server;
use tokio::task::JoinHandle;

pub(super) async fn serve(
    listener: TcpListener,
    app: Router,
    state: Arc<AppState>,
    runtime_lock: &RuntimeLock,
    sink: Option<Sink>,
    registration: Option<futures_util::future::BoxFuture<'static, ()>>,
    stop: impl Future + Send + 'static,
) -> Result<()> {
    let addr = listener.local_addr()?;
    let delivery = crate::application::netfact::start_with_sink(Arc::clone(&state), sink).await?;
    let control = match start_control_server(Arc::clone(&state), runtime_lock).await {
        Ok(control) => control,
        Err(error) => {
            state.begin_shutdown();
            if let Some(delivery) = delivery {
                let _ = delivery.await;
            }
            return Err(error);
        }
    };
    let scheduler = crate::scheduler::spawn_scheduler(Arc::clone(&state));
    let registration = registration.map(tokio::spawn);
    tracing::info!("HTTP service started at http://{}", addr);
    let (http, control, scheduler, registration, delivery) = tokio::join!(
        serve_http(listener, app, &state, stop),
        supervise(&state, "local control server", control),
        supervise(&state, "scheduler", scheduler),
        async {
            match registration {
                Some(task) => supervise(&state, "agent registration", task).await,
                None => Ok(()),
            }
        },
        async {
            match delivery {
                Some(task) => supervise(&state, "netfact delivery", task).await,
                None => Ok(()),
            }
        },
    );
    state.bastion.drain().await;
    state.finish_discovery_runs().await;
    #[cfg(feature = "agent")]
    if let Some(registrar) = state.registrar() {
        state.agent_tasks().drain().await;
        registrar.shutdown_notify().await;
    }
    let closed = state.defaults.engine.close_all().await;
    http?;
    control?;
    scheduler?;
    registration?;
    delivery?;
    closed?;
    Ok(())
}

async fn serve_http(
    listener: TcpListener,
    app: Router,
    state: &Arc<AppState>,
    stop: impl Future + Send + 'static,
) -> std::io::Result<()> {
    let shutdown_state = Arc::clone(state);
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let mut shutdown = shutdown_state.subscribe_shutdown();
        tokio::select! {
            _ = stop => shutdown_state.begin_shutdown(),
            _ = shutdown.wait_for(|stop| *stop) => (),
        }
    })
    .await;
    state.begin_shutdown();
    result
}

async fn supervise(state: &AppState, name: &'static str, task: JoinHandle<()>) -> Result<()> {
    if task.await.is_err() || !*state.subscribe_shutdown().borrow() {
        tracing::error!(
            worker = name,
            "critical task exited unexpectedly; stopping service"
        );
        state.begin_shutdown();
        anyhow::bail!("{name} stopped unexpectedly");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn early_worker_exit_stops_http_and_drains_siblings() -> Result<()> {
        let state = AppState::new(Default::default());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut shutdown = state.subscribe_shutdown();
        let sibling = tokio::spawn(async move {
            shutdown.wait_for(|stop| *stop).await.unwrap();
        });
        let (http, worker, sibling) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                serve_http(
                    listener,
                    Router::new(),
                    &state,
                    std::future::pending::<()>()
                ),
                supervise(&state, "worker", tokio::spawn(async {})),
                supervise(&state, "sibling", sibling),
            )
        })
        .await?;
        http?;
        sibling?;
        assert_eq!(
            worker.unwrap_err().to_string(),
            "worker stopped unexpectedly"
        );
        Ok(())
    }

    #[tokio::test]
    async fn normal_shutdown_does_not_mask_a_failed_join() {
        let state = AppState::new(Default::default());
        state.begin_shutdown();
        supervise(&state, "worker", tokio::spawn(async {}))
            .await
            .unwrap();
        let cancelled = tokio::spawn(std::future::pending::<()>());
        cancelled.abort();
        assert!(supervise(&state, "worker", cancelled).await.is_err());
    }
}
