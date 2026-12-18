#[cfg(feature = "agent")]
use crate::agent::config::AgentConfig;
#[cfg(feature = "agent")]
use crate::agent::registration::AgentRegistrar;
#[cfg(feature = "agent")]
use crate::agent::task_grpc_server::build_agent_task_grpc_router;
use crate::application::options::ConnectionDefaults;
use crate::domain::netfact::Sink;
use crate::infrastructure::runtime::RuntimeLock;
use crate::scheduler::spawn_scheduler;
#[cfg(feature = "agent")]
use crate::web::agent_handlers::{agent_info, agent_status, probe_devices};
#[cfg(feature = "web")]
use crate::web::assets::{static_response, svelte_index_response};
use crate::web::auth::{WebAuth, web_auth_middleware, web_auth_status, web_login, web_logout};
#[cfg(feature = "agent")]
use crate::web::auth::{agent_auth_status, auth_middleware};
use crate::web::handlers::{
    add_blacklist_pattern, add_config_volatile_pattern, cancel_device_discovery_run,
    check_blacklist_command, connect_connection, create_backup, create_credential,
    create_device_discovery_run, create_interactive_template, create_or_update_custom_profile,
    create_orchestration_template, create_schedule, create_template, create_textfsm_template,
    create_tx_block_template, create_tx_workflow_template, delete_binding,
    delete_blacklist_pattern, delete_config_command, delete_connection, delete_connection_history,
    delete_credential, delete_custom_profile, delete_custom_show_object,
    delete_device_config_snapshot, delete_interactive_template, delete_inventory_group,
    delete_inventory_label, delete_orchestration_template, delete_schedule, delete_session_history,
    delete_template, delete_textfsm_mapping, delete_textfsm_template, delete_tx_block_template,
    delete_tx_workflow_template, detect_connection_facts, diagnose_profile, disable_schedule,
    discard_delivery, disconnect_connection, download_backup, download_connection_import_template,
    download_credential_import_template, enable_schedule, exec_command, execute_exec_batch,
    execute_interactive, execute_interactive_batch, execute_orchestration, execute_show,
    execute_show_batch, execute_template, execute_tx_workflow, execute_upload,
    export_textfsm_excel, fetch_config, fetch_config_batch, get_builtin_interactive_template,
    get_builtin_profile_detail, get_builtin_profile_form, get_connection, get_connection_history,
    get_connection_history_detail, get_credential, get_custom_profile, get_custom_profile_form,
    get_device_config_snapshot, get_device_discovery_run, get_interactive_template,
    get_inventory_group, get_inventory_label, get_orchestration_template, get_profile_modes,
    get_schedule, get_session_history_detail, get_task_run_detail, get_template,
    get_textfsm_template, get_tx_block_template, get_tx_workflow_template, health,
    import_connections, import_credentials, import_device_discovery_results,
    inspect_command_template, inspect_interactive_template, list_backups, list_bindings,
    list_blacklist_patterns, list_builtin_interactive_templates, list_config_commands,
    list_config_volatile_patterns, list_connections, list_credentials, list_custom_show_objects,
    list_deliveries, list_device_config_history, list_device_config_history_devices,
    list_device_discovery_runs, list_interactive_templates, list_inventory_groups,
    list_inventory_labels, list_orchestration_templates, list_profiles, list_schedule_runs,
    list_schedules, list_session_history, list_session_history_devices, list_show_objects,
    list_sinks, list_task_runs, list_templates, list_textfsm_mappings, list_textfsm_templates,
    list_tx_block_templates, list_tx_workflow_templates, preview_schedule,
    preview_tx_workflow_template, profiles_overview, remove_config_volatile_pattern,
    render_template, replay_session, restore_backup, retry_delivery, run_schedule_now, status,
    test_connection, update_credential, update_interactive_template, update_orchestration_template,
    update_schedule, update_template, update_textfsm_template, update_tx_block_template,
    update_tx_workflow_template, upsert_binding, upsert_config_command, upsert_connection,
    upsert_custom_profile_form, upsert_custom_show_object, upsert_inventory_group,
    upsert_inventory_label, upsert_textfsm_mapping,
};
use crate::web::handlers::{
    bind_normalizer, get_normalizer, list_normalizers, register_normalizer,
};
#[cfg(feature = "agent")]
use crate::web::handlers::{
    exec_command_async, execute_orchestration_async, execute_template_async,
    execute_tx_workflow_async,
};
use crate::web::state::AppState;
use anyhow::Result;
#[cfg(feature = "agent")]
use anyhow::anyhow;
#[cfg(feature = "web")]
use axum::extract::Path;
use axum::{
    Json, Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use std::future::Future;
#[cfg(any(feature = "agent", test))]
use std::net::IpAddr;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::info;

pub(crate) async fn run_web_server(
    listener: TcpListener,
    password: String,
    defaults: ConnectionDefaults,
    netfact_sink: Option<Sink>,
    integration_grpc: Option<crate::IntegrationGrpcConfig>,
    runtime_lock: &RuntimeLock,
    shutdown: impl Future + Send + 'static,
) -> Result<()> {
    let addr = listener.local_addr()?;
    let state = AppState::new(defaults);
    crate::application::workflow_runs::recover().await?;
    let delivery =
        crate::application::netfact::start_with_sink(state.clone(), netfact_sink).await?;
    let control =
        match crate::interfaces::runtime::RuntimeServer::start(state.clone(), runtime_lock).await {
            Ok(control) => control,
            Err(error) => {
                state.begin_shutdown();
                let _ = delivery.await;
                return Err(error);
            }
        };
    let app = build_web_app(state.clone(), &password, integration_grpc);
    let scheduler = spawn_scheduler(state.clone());
    let worker = tokio::spawn(crate::application::workflow_runs::run(state.clone()));
    let result = serve_app(listener, addr, app, state.clone(), shutdown).await;
    state.begin_shutdown();
    if worker.await.is_err() {
        tracing::error!("workflow worker failed to join");
    }
    if let Err(error) = scheduler.await {
        tracing::warn!("cron scheduler failed to join: {error}");
    }
    let _ = delivery.await;
    control.finish().await;
    state.finish_discovery_runs().await;
    let closed = state.defaults.engine.close_all().await;
    result?;
    closed?;
    Ok(())
}

#[cfg(feature = "agent")]
pub(crate) async fn run_agent_server(
    bind: String,
    port: u16,
    api_token: Option<String>,
    agent_config: AgentConfig,
    defaults: ConnectionDefaults,
    runtime_lock: &RuntimeLock,
    shutdown: impl Future + Send + 'static,
) -> Result<()> {
    if api_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .is_none()
        && !bind_is_loopback_only(&bind)
    {
        return Err(anyhow!(
            "agent mode listening on non-loopback address '{}' requires --agent-token (or RAUTO_AGENT_TOKEN)",
            bind
        ));
    }
    let (addr, listener) = bind_listener(&bind, port).await?;
    let registrar = Arc::new(AgentRegistrar::new(agent_config.clone()));
    let state = AppState::managed(defaults, registrar.clone(), api_token);
    let delivery = crate::application::netfact::start_with_sink(
        state.clone(),
        Some(agent_config.netfact.clone()),
    )
    .await?;
    let control =
        match crate::interfaces::runtime::RuntimeServer::start(state.clone(), runtime_lock).await {
            Ok(control) => control,
            Err(error) => {
                state.begin_shutdown();
                let _ = delivery.await;
                return Err(error);
            }
        };
    let app = build_managed_app(state.clone());

    let registration_state = state.clone();
    let registration_bind = bind;
    let registration_port = addr.port();
    let registration = tokio::spawn(async move {
        let mut shutdown = registration_state.subscribe_shutdown();
        if *shutdown.borrow() {
            return;
        }
        tokio::select! {
            _ = shutdown.changed() => return,
            result = registrar.register(&registration_bind, registration_port) => {
                if let Err(error) = result { tracing::error!("Agent registration stopped: {error}"); return; }
            }
        }
        let mut workers = tokio::task::JoinSet::new();
        let control = registrar.clone();
        let control_state = registration_state.clone();
        workers.spawn(async move {
            control.start_control_loop(control_state).await;
        });
        let heartbeat = registrar.clone();
        workers.spawn(async move {
            heartbeat.start_heartbeat_loop(registration_state).await;
        });
        workers.spawn(async move {
            registrar.start_probe_report_loop().await;
        });
        let _ = shutdown.changed().await;
        workers.abort_all();
        while workers.join_next().await.is_some() {}
    });

    info!("Agent mode enabled as '{}'", agent_config.agent.name);

    let scheduler = spawn_scheduler(state.clone());
    let result = serve_app(listener, addr, app, state.clone(), shutdown).await;
    state.begin_shutdown();
    let _ = scheduler.await;
    let _ = registration.await;
    let _ = delivery.await;
    control.finish().await;
    state.finish_discovery_runs().await;
    let closed = state.defaults.engine.close_all().await;
    result?;
    closed?;
    Ok(())
}

fn build_web_app(
    state: Arc<AppState>,
    password: &str,
    integration_grpc: Option<crate::IntegrationGrpcConfig>,
) -> Router {
    let app = web_routes(state, Arc::new(WebAuth::new(password)));
    match integration_grpc {
        Some(config) => app.merge(crate::interfaces::grpc::routes(config)),
        None => app,
    }
}

fn web_routes(state: Arc<AppState>, auth: Arc<WebAuth>) -> Router {
    use crate::web::handlers::integrations;
    let protected_routes = local_api_routes()
        .merge(schedule_api_routes())
        .route(
            "/api/integrations/v1/capabilities",
            get(integrations::capabilities),
        )
        .route(
            "/api/integrations/v1/connections",
            get(integrations::connections),
        )
        .route(
            "/api/integrations/v1/credentials",
            get(integrations::credentials),
        )
        .route(
            "/api/integrations/v1/credentials/export",
            post(integrations::deny_credential_export),
        )
        .route(
            "/api/integrations/v1/workflows",
            get(integrations::workflows),
        )
        .route(
            "/api/integrations/v1/workflows/{id}",
            get(integrations::workflow),
        )
        .route(
            "/api/integrations/v1/workflow-plans",
            post(integrations::plan).layer(axum::extract::DefaultBodyLimit::max(65536)),
        )
        .route(
            "/api/integrations/v1/workflow-runs",
            post(integrations::submit).layer(axum::extract::DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/integrations/v1/workflow-runs/by-request/{request_id}",
            get(integrations::receipt),
        )
        .route(
            "/api/integrations/v1/tasks/{task_id}",
            get(integrations::task),
        )
        .route(
            "/api/integrations/v1/tasks/{task_id}/cancel",
            post(integrations::cancel),
        )
        .layer(middleware::from_fn_with_state(
            auth.clone(),
            web_auth_middleware,
        ));
    Router::new()
        .merge(public_web_routes().layer(axum::Extension(auth)))
        .merge(protected_routes)
        .fallback(any(not_found))
        .layer(middleware::from_fn(disable_cache))
        .with_state(state)
}

#[cfg(test)]
fn build_local_app(state: Arc<AppState>) -> Router {
    local_api_routes()
        .merge(schedule_api_routes())
        .with_state(state)
}

fn schedule_api_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/timers",
            get(crate::web::handlers::list_timers).post(crate::web::handlers::create_timer),
        )
        .route(
            "/api/timers/{id}",
            get(crate::web::handlers::get_timer)
                .put(crate::web::handlers::update_timer)
                .delete(crate::web::handlers::delete_timer),
        )
        .route(
            "/api/timers/{id}/enable",
            post(crate::web::handlers::enable_timer),
        )
        .route(
            "/api/timers/{id}/disable",
            post(crate::web::handlers::disable_timer),
        )
        .route("/api/schedules", get(list_schedules).post(create_schedule))
        .route("/api/schedules/preview", post(preview_schedule))
        .route(
            "/api/schedules/{id}",
            get(get_schedule)
                .put(update_schedule)
                .delete(delete_schedule),
        )
        .route("/api/schedules/{id}/enable", post(enable_schedule))
        .route("/api/schedules/{id}/disable", post(disable_schedule))
        .route("/api/schedules/{id}/run", post(run_schedule_now))
        .route("/api/schedules/{id}/runs", get(list_schedule_runs))
}

#[cfg(feature = "agent")]
fn build_managed_app(state: Arc<AppState>) -> Router {
    let grpc_routes = build_agent_task_grpc_router(state.clone());
    let protected_routes = Router::new()
        .route("/api/agent/status", get(agent_status))
        .route("/api/devices/probe", post(probe_devices))
        .route("/api/exec/async", post(exec_command_async))
        .route("/api/template/execute/async", post(execute_template_async))
        .route("/api/tx/workflow/async", post(execute_tx_workflow_async))
        .route("/api/orchestrate/async", post(execute_orchestration_async))
        .merge(local_api_routes())
        .merge(schedule_api_routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        .merge(public_agent_routes())
        .merge(grpc_routes)
        .merge(protected_routes)
        .fallback(any(not_found))
        .layer(middleware::from_fn(disable_cache))
        .with_state(state)
}

fn public_web_routes() -> Router<Arc<AppState>> {
    ui_routes()
        .route("/health", get(health))
        .route("/api/auth/status", get(web_auth_status))
        .route("/api/auth/login", post(web_login))
        .route("/api/auth/logout", post(web_logout))
}

#[cfg(feature = "agent")]
fn public_agent_routes() -> Router<Arc<AppState>> {
    ui_routes()
        .route("/health", get(health))
        .route("/api/auth/status", get(agent_auth_status))
        .route("/api/agent/info", get(agent_info))
}

fn ui_routes() -> Router<Arc<AppState>> {
    let routes = Router::new();
    #[cfg(feature = "web")]
    let routes = routes
        .route("/", get(svelte_index))
        .route("/app", get(svelte_index))
        .route("/app/{*path}", get(svelte_index))
        .route("/favicon.ico", get(favicon))
        .route("/static/{*path}", get(static_file));
    routes
}

fn local_api_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/backups", get(list_backups).post(create_backup))
        .route(
            "/api/blacklist",
            get(list_blacklist_patterns).post(add_blacklist_pattern),
        )
        .route("/api/blacklist/check", post(check_blacklist_command))
        .route(
            "/api/blacklist/{pattern}",
            axum::routing::delete(delete_blacklist_pattern),
        )
        .route("/api/backups/restore", post(restore_backup))
        .route("/api/backups/{name}/download", get(download_backup))
        .route("/api/device-profiles", get(list_profiles))
        .route("/api/device-profiles/all", get(profiles_overview))
        .route("/api/device-profiles/{name}/modes", get(get_profile_modes))
        .route(
            "/api/device-profiles/builtin/{name}",
            get(get_builtin_profile_detail),
        )
        .route(
            "/api/device-profiles/builtin/{name}/form",
            get(get_builtin_profile_form),
        )
        .route(
            "/api/device-profiles/custom/{name}",
            get(get_custom_profile)
                .put(create_or_update_custom_profile)
                .delete(delete_custom_profile),
        )
        .route(
            "/api/device-profiles/custom/{name}/form",
            get(get_custom_profile_form).put(upsert_custom_profile_form),
        )
        .route("/api/device-profiles/diagnose", post(diagnose_profile))
        .route("/api/render", post(render_template))
        .route("/api/textfsm/export/xlsx", post(export_textfsm_excel))
        .route("/api/interactive/execute", post(execute_interactive))
        .route("/api/connections", get(list_connections))
        .route(
            "/api/netfact/normalizers",
            get(list_normalizers).post(register_normalizer),
        )
        .route(
            "/api/netfact/normalizers/bindings",
            axum::routing::put(bind_normalizer),
        )
        .route(
            "/api/netfact/normalizers/{id}/{version}",
            get(get_normalizer),
        )
        .route("/api/netfact/sinks", get(list_sinks))
        .route("/api/netfact/status", get(status))
        .route("/api/netfact/deliveries", get(list_deliveries))
        .route("/api/netfact/deliveries/{id}/retry", post(retry_delivery))
        .route(
            "/api/netfact/deliveries/{id}/discard",
            post(discard_delivery),
        )
        .route(
            "/api/netfact/collect",
            post(crate::web::handlers::collect_binding),
        )
        .route(
            "/api/netfact/bindings/inherit",
            post(crate::web::handlers::inherit_binding),
        )
        .route(
            "/api/netfact/binding-rules",
            get(crate::web::handlers::list_binding_rules)
                .post(crate::web::handlers::upsert_binding_rule)
                .delete(crate::web::handlers::delete_binding_rule),
        )
        .route(
            "/api/netfact/binding-rules/preview",
            post(crate::web::handlers::preview_binding_rule),
        )
        .route(
            "/api/netfact/bindings",
            get(list_bindings)
                .post(upsert_binding)
                .delete(delete_binding),
        )
        .route(
            "/api/credentials",
            get(list_credentials).post(create_credential),
        )
        .route(
            "/api/credentials/{id}",
            get(get_credential)
                .put(update_credential)
                .delete(delete_credential),
        )
        .route("/api/credentials/import", post(import_credentials))
        .route(
            "/api/credentials/import-template",
            get(download_credential_import_template),
        )
        .route("/api/inventory/groups", get(list_inventory_groups))
        .route("/api/inventory/labels", get(list_inventory_labels))
        .route(
            "/api/device-discovery/runs",
            get(list_device_discovery_runs).post(create_device_discovery_run),
        )
        .route(
            "/api/device-discovery/runs/{run_id}",
            get(get_device_discovery_run),
        )
        .route(
            "/api/device-discovery/runs/{run_id}/cancel",
            post(cancel_device_discovery_run),
        )
        .route(
            "/api/device-discovery/runs/{run_id}/import",
            post(import_device_discovery_results),
        )
        .route("/api/connections/import", post(import_connections))
        .route("/api/tasks", get(list_task_runs))
        .route("/api/tasks/{task_id}", get(get_task_run_detail))
        .route("/api/session-history", get(list_session_history))
        .route(
            "/api/session-history/devices",
            get(list_session_history_devices),
        )
        .route(
            "/api/session-history/{id}",
            get(get_session_history_detail).delete(delete_session_history),
        )
        .route(
            "/api/connections/import-template",
            get(download_connection_import_template),
        )
        .route(
            "/api/connections/{name}",
            get(get_connection)
                .put(upsert_connection)
                .delete(delete_connection),
        )
        .route(
            "/api/inventory/groups/{name}",
            get(get_inventory_group)
                .put(upsert_inventory_group)
                .delete(delete_inventory_group),
        )
        .route(
            "/api/inventory/labels/{name}",
            get(get_inventory_label)
                .put(upsert_inventory_label)
                .delete(delete_inventory_label),
        )
        .route(
            "/api/connections/{name}/history",
            get(get_connection_history),
        )
        .route(
            "/api/connections/{name}/history/{id}",
            get(get_connection_history_detail).delete(delete_connection_history),
        )
        .route("/api/connection/test", post(test_connection))
        .route("/api/connection/connect", post(connect_connection))
        .route("/api/connection/disconnect", post(disconnect_connection))
        .route(
            "/api/connection/detect-facts",
            post(detect_connection_facts),
        )
        .route("/api/exec", post(exec_command))
        .route("/api/show/objects", get(list_show_objects))
        .route(
            "/api/show/custom-objects",
            get(list_custom_show_objects)
                .post(upsert_custom_show_object)
                .delete(delete_custom_show_object),
        )
        .route("/api/show/execute", post(execute_show))
        .route("/api/show/batch-execute", post(execute_show_batch))
        .route("/api/exec/batch-execute", post(execute_exec_batch))
        .route(
            "/api/interactive/batch-execute",
            post(execute_interactive_batch),
        )
        .route("/api/config/fetch", post(fetch_config))
        .route("/api/config/batch-fetch", post(fetch_config_batch))
        .route(
            "/api/device-config-history",
            get(list_device_config_history),
        )
        .route(
            "/api/device-config-history/devices",
            get(list_device_config_history_devices),
        )
        .route(
            "/api/device-config-history/{id}",
            get(get_device_config_snapshot).delete(delete_device_config_snapshot),
        )
        .route(
            "/api/config/commands",
            get(list_config_commands)
                .post(upsert_config_command)
                .delete(delete_config_command),
        )
        .route(
            "/api/config/volatile-patterns",
            get(list_config_volatile_patterns)
                .post(add_config_volatile_pattern)
                .delete(remove_config_volatile_pattern),
        )
        .route("/api/template/execute", post(execute_template))
        .route("/api/upload", post(execute_upload))
        .route("/api/tx/workflow", post(execute_tx_workflow))
        .route("/api/orchestrate", post(execute_orchestration))
        .route("/api/replay", post(replay_session))
        .route("/api/templates", get(list_templates).post(create_template))
        .route("/api/templates/inspect", post(inspect_command_template))
        .route(
            "/api/templates/{name}",
            get(get_template)
                .put(update_template)
                .delete(delete_template),
        )
        .route(
            "/api/textfsm/templates",
            get(list_textfsm_templates).post(create_textfsm_template),
        )
        .route(
            "/api/textfsm/templates/{name}",
            get(get_textfsm_template)
                .put(update_textfsm_template)
                .delete(delete_textfsm_template),
        )
        .route(
            "/api/textfsm/mappings",
            get(list_textfsm_mappings)
                .post(upsert_textfsm_mapping)
                .delete(delete_textfsm_mapping),
        )
        .route(
            "/api/interactive-templates",
            get(list_interactive_templates).post(create_interactive_template),
        )
        .route(
            "/api/interactive-templates/inspect",
            post(inspect_interactive_template),
        )
        .route(
            "/api/interactive-templates/builtins",
            get(list_builtin_interactive_templates),
        )
        .route(
            "/api/interactive-templates/builtins/{name}",
            get(get_builtin_interactive_template),
        )
        .route(
            "/api/interactive-templates/{name}",
            get(get_interactive_template)
                .put(update_interactive_template)
                .delete(delete_interactive_template),
        )
        .route(
            "/api/tx-block-templates",
            get(list_tx_block_templates).post(create_tx_block_template),
        )
        .route(
            "/api/tx-block-templates/{name}",
            get(get_tx_block_template)
                .put(update_tx_block_template)
                .delete(delete_tx_block_template),
        )
        .route(
            "/api/tx-workflow-templates",
            get(list_tx_workflow_templates).post(create_tx_workflow_template),
        )
        .route(
            "/api/tx-workflow-templates/{name}",
            get(get_tx_workflow_template)
                .put(update_tx_workflow_template)
                .delete(delete_tx_workflow_template),
        )
        .route(
            "/api/tx-workflow-templates/{name}/preview",
            post(preview_tx_workflow_template),
        )
        .route(
            "/api/orchestration-templates",
            get(list_orchestration_templates).post(create_orchestration_template),
        )
        .route(
            "/api/orchestration-templates/{name}",
            get(get_orchestration_template)
                .put(update_orchestration_template)
                .delete(delete_orchestration_template),
        )
}

#[cfg(any(feature = "agent", test))]
fn bind_is_loopback_only(bind: &str) -> bool {
    let normalized = bind.trim();
    if normalized.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match normalized.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(any(test, feature = "agent"))]
async fn bind_listener(bind: &str, port: u16) -> Result<(SocketAddr, TcpListener)> {
    let listener = TcpListener::bind((bind, port)).await?;
    let addr = listener.local_addr()?;
    Ok((addr, listener))
}

async fn serve_app(
    listener: TcpListener,
    addr: SocketAddr,
    app: Router,
    shutdown_state: Arc<AppState>,
    stop: impl Future + Send + 'static,
) -> Result<()> {
    info!("HTTP service started at http://{}", addr);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let mut shutdown = shutdown_state.subscribe_shutdown();
            if !*shutdown.borrow() {
                tokio::select! { _ = stop => {}, _ = shutdown.changed() => {} }
            }
            shutdown_state.begin_shutdown();
            #[cfg(feature = "agent")]
            if let Some(registrar) = shutdown_state.registrar() {
                registrar.shutdown_notify().await;
            }
        })
        .await?;
    Ok(())
}

#[cfg(feature = "web")]
async fn svelte_index() -> Response {
    svelte_index_response()
}

#[cfg(feature = "web")]
async fn static_file(Path(path): Path<String>) -> Response {
    static_response(&path)
}

#[cfg(feature = "web")]
async fn favicon() -> Response {
    static_response("favicon.svg")
}

async fn not_found(req: Request) -> Response {
    if req.uri().path().starts_with("/api/") {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "API route not found" })),
        )
            .into_response()
    } else {
        (StatusCode::NOT_FOUND, "Not Found").into_response()
    }
}

async fn disable_cache(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, max-age=0, must-revalidate"),
        );
    }
    if !res.headers().contains_key(header::PRAGMA) {
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    if !res.headers().contains_key(header::EXPIRES) {
        res.headers_mut()
            .insert(header::EXPIRES, HeaderValue::from_static("0"));
    }
    res
}

#[cfg(test)]
mod integration_grpc_tests;
#[cfg(test)]
mod inventory_tests;

#[cfg(test)]
mod workflow_plan_tests;

#[cfg(test)]
mod rneter_integration_tests;

#[cfg(test)]
mod tests {
    use super::disable_cache;
    use super::{bind_is_loopback_only, bind_listener, build_local_app};
    use crate::application::options::ConnectionDefaults;
    use crate::web::state::AppState;
    use axum::{
        Router,
        body::Body,
        http::{HeaderValue, Request, StatusCode, header},
        middleware,
        routing::get,
    };
    use tower::util::ServiceExt;

    pub(super) fn web_test_defaults() -> ConnectionDefaults {
        ConnectionDefaults {
            engine: crate::Engine::default(),
            host: None,
            port: None,
            ssh_security: None,
            linux_shell_flavor: None,
            device_profile: None,
            force_autodetect: false,
            session_retries: 0,
            retry_initial_backoff_ms: 200,
            retry_max_backoff_ms: 2000,
            retry_authentication_errors: false,
            connection: None,
            credential: None,
            save_connection: None,
        }
    }

    #[test]
    fn bind_is_loopback_only_accepts_localhost_and_loopback_ips() {
        assert!(bind_is_loopback_only("localhost"));
        assert!(bind_is_loopback_only("127.0.0.1"));
        assert!(bind_is_loopback_only("::1"));
    }

    #[cfg(not(feature = "web"))]
    #[tokio::test]
    async fn headless_service_keeps_health_but_has_no_ui_routes() {
        let app = super::build_web_app(AppState::new(web_test_defaults()), "test-password", None);
        for (path, expected) in [
            ("/health", StatusCode::OK),
            ("/", StatusCode::NOT_FOUND),
            ("/static/index.html", StatusCode::NOT_FOUND),
            ("/api/templates", StatusCode::UNAUTHORIZED),
        ] {
            let request = Request::builder().uri(path).body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }

    #[test]
    fn bind_is_loopback_only_rejects_non_loopback_or_unspecified_hosts() {
        assert!(!bind_is_loopback_only("0.0.0.0"));
        assert!(!bind_is_loopback_only("::"));
        assert!(!bind_is_loopback_only("192.168.1.10"));
        assert!(!bind_is_loopback_only("agent.local"));
    }

    #[tokio::test]
    async fn bind_listener_rejects_an_occupied_port() {
        let occupied = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("reserve test port");
        let port = occupied.local_addr().expect("read test address").port();

        assert!(bind_listener("127.0.0.1", port).await.is_err());
    }

    #[tokio::test]
    async fn netfact_destination_api_rejects_write_methods() {
        let app = build_local_app(AppState::new(web_test_defaults()));
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/api/netfact/sinks")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(r#"{"endpoint":"http://127.0.0.1:50051"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{method}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn normalizer_api_reads_sources_and_registers_versions_without_a_destination() {
        use crate::infrastructure::db;
        use axum::body::to_bytes;
        async fn call(
            app: &Router,
            method: &str,
            path: &str,
            body: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }
        let path = std::env::temp_dir().join(format!(
            "rauto-normalizer-api-{:032x}.db",
            rand::random::<u128>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        let app = build_local_app(AppState::new(web_test_defaults()));
        let (status, catalog) = call(
            &app,
            "GET",
            "/api/netfact/normalizers",
            serde_json::Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            catalog["normalizers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["id"] == "builtin.huawei-vrp")
        );
        let (status, builtin) = call(
            &app,
            "GET",
            "/api/netfact/normalizers/builtin.huawei-vrp/1",
            serde_json::Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            builtin["script"]
                .as_str()
                .unwrap()
                .contains("fn normalize(input)")
        );
        assert!(builtin["textfsm"].is_string());
        assert_eq!(
            call(
                &app,
                "GET",
                "/api/netfact/normalizers/builtin.huawei-vrp/missing",
                serde_json::Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let mut definition = serde_json::json!({"id":"vendor.web", "version":"1", "script":"fn normalize(input) { #{data: input.rows} }", "textfsm":null, "complete":false});
        assert_eq!(
            call(&app, "POST", "/api/netfact/normalizers", definition.clone())
                .await
                .0,
            StatusCode::OK
        );
        let (_, saved) = call(
            &app,
            "GET",
            "/api/netfact/normalizers/vendor.web/1",
            serde_json::Value::Null,
        )
        .await;
        assert_eq!(saved, definition);
        definition["complete"] = serde_json::json!(true);
        assert_eq!(
            call(&app, "POST", "/api/netfact/normalizers", definition.clone())
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        definition["id"] = serde_json::json!("builtin.custom");
        assert_eq!(
            call(&app, "POST", "/api/netfact/normalizers", definition.clone())
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        definition["id"] = serde_json::json!("vendor.invalid");
        definition["script"] = serde_json::json!("fn normalize(input) {");
        assert_eq!(
            call(&app, "POST", "/api/netfact/normalizers", definition)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        let binding = serde_json::json!({"profile":"huawei", "format":"custom-json", "normalizer_id":"vendor.web", "version":"1"});
        assert_eq!(
            call(&app, "PUT", "/api/netfact/normalizers/bindings", binding)
                .await
                .0,
            StatusCode::OK
        );
        db::close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[cfg(feature = "cli")]
    #[tokio::test(flavor = "multi_thread")]
    async fn netfact_binding_api_preserves_profiles_and_reports_disable_and_reenable() {
        use crate::cli::{Cli, Commands};
        use crate::infrastructure::db::{self, netfact_store};
        use axum::body::to_bytes;
        use clap::Parser;

        async fn call(
            app: &Router,
            method: &str,
            body: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/api/netfact/bindings")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        let path = std::env::temp_dir().join(format!(
            "rauto-netfact-bindings-{:032x}.db",
            rand::random::<u128>()
        ));
        let _guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        let cli = Cli::try_parse_from([
            "rauto",
            "serve",
            "--netfact-endpoint",
            "http://127.0.0.1:1",
            "--netfact-space",
            "east",
        ])
        .unwrap();
        let Commands::Serve(args) = cli.command else {
            unreachable!()
        };
        let sink = args.netfact.build_sink().unwrap().unwrap();
        netfact_store::initialize_sink(&sink).await.unwrap();
        let state = AppState::new(web_test_defaults());
        state.bind_netfact(Some(sink)).unwrap();
        let app = build_local_app(state);
        for name in ["edge", "other"] {
            let connection = serde_json::from_value(serde_json::json!({
                "host": "192.0.2.1", "device_profile": "cisco_ios",
            }))
            .unwrap();
            crate::config::connection_store::save_connection(name, &connection).unwrap();
        }
        let default_input = serde_json::json!({"sink_id":"primary", "connection_name":"edge", "format":"cisco-ios-running-config"});
        for device_id in [
            None,
            Some(serde_json::Value::Null),
            Some(serde_json::json!("")),
            Some(serde_json::json!(" \t")),
        ] {
            let mut input = default_input.clone();
            if let Some(device_id) = device_id {
                input["device_id"] = device_id;
            }
            let (status, saved) = call(&app, "POST", input).await;
            assert_eq!(status, StatusCode::OK, "{saved}");
            assert_eq!(saved["device_id"], "edge");
            let (_, listed) = call(&app, "GET", serde_json::Value::Null).await;
            assert_eq!(listed[0]["device_id"], "edge");
        }
        let mut collision = default_input;
        collision["connection_name"] = serde_json::json!("other");
        collision["device_id"] = serde_json::json!("edge");
        assert_eq!(
            call(&app, "POST", collision).await.0,
            StatusCode::BAD_REQUEST
        );
        let input = serde_json::json!({"sink_id":"primary", "connection_name":"edge", "device_id":"device-001", "format":"cisco-ios-running-config"});
        let (status, saved) = call(&app, "POST", input.clone()).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["command"], "show running-config");
        assert_eq!(saved["profile"], "cisco_ios");
        assert_eq!(saved["connection_id"], "edge");
        assert_eq!(saved["device_id"], "device-001");

        for patch in [
            serde_json::json!({"sink_id":"other"}),
            serde_json::json!({"connection_name":"missing"}),
            serde_json::json!({"connection_name":"other"}),
        ] {
            let mut invalid = input.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert_eq!(call(&app, "POST", invalid).await.0, StatusCode::BAD_REQUEST);
        }
        let mut custom = input.clone();
        custom["format"] = serde_json::json!("vendor-running-config");
        assert_eq!(
            call(&app, "POST", custom.clone()).await.0,
            StatusCode::BAD_REQUEST
        );
        crate::infrastructure::db::netfact_normalizer_store::bind(
            crate::domain::netfact::normalization::NormalizerBinding {
                profile: "cisco_ios".into(),
                format: "vendor-running-config".into(),
                normalizer_id: "builtin.cisco-ios".into(),
                version: "1".into(),
            },
        )
        .await
        .unwrap();
        let (status, saved) = call(&app, "POST", custom).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["format"], "vendor-running-config");
        let unbind = serde_json::json!({"sink_id":"primary", "connection_name":"edge"});
        assert_eq!(call(&app, "DELETE", unbind).await.0, StatusCode::OK);
        let (_, listed) = call(&app, "GET", serde_json::Value::Null).await;
        assert_eq!(listed[0]["enabled"], false);
        assert!(
            netfact_store::prepare_capture("edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(call(&app, "POST", input.clone()).await.0, StatusCode::OK);
        let (_, listed) = call(&app, "GET", serde_json::Value::Null).await;
        assert_eq!(listed[0]["enabled"], true);

        sqlx::query("ALTER TABLE netfact_bindings RENAME TO unavailable_bindings")
            .execute(db::pool())
            .await
            .unwrap();
        for method in ["GET", "POST"] {
            let (status, response) = call(&app, method, input.clone()).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(
                response["error"]["message"],
                "netfact storage operation failed"
            );
        }

        let unconfigured = build_local_app(AppState::new(web_test_defaults()));
        assert_eq!(
            call(&unconfigured, "POST", input).await.0,
            StatusCode::BAD_REQUEST
        );
        db::close_test_db(&path).await;
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn netfact_rule_api_previews_validates_and_manages_inventory_bindings() {
        use crate::infrastructure::db::{self, netfact_store};
        use axum::body::to_bytes;
        use serde_json::{Value, json};
        async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }
        let path = std::env::temp_dir().join(format!(
            "rauto-netfact-rule-api-{:016x}.db",
            rand::random::<u64>()
        ));
        let _guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        let sink = serde_json::from_value(json!({"id":"primary","endpoint":"http://127.0.0.1:1","space_id":"east","auth":{"mode":"none","agent_id":"test"}})).unwrap();
        netfact_store::initialize_sink(&sink).await.unwrap();
        sqlx::query("INSERT INTO connections(name,host,device_profile,device_model,software_version,created_at_ms,updated_at_ms) VALUES('edge','192.0.2.1','cisco_ios','C9300','17.9.5',1,1)").execute(db::pool()).await.unwrap();
        let state = AppState::new(web_test_defaults());
        state.bind_netfact(Some(sink)).unwrap();
        let app = build_local_app(state);
        let input = json!({"id":"cisco","sink_id":"primary","selector":{"vendor_regex":"(?i)^cisco$","model_regex":"^C9300","version_regex":"^17\\.9\\."},"format":"vendor-running-config"});
        let route = "/api/netfact/binding-rules";
        let preview_route = "/api/netfact/binding-rules/preview";
        let (status, preview) = call(&app, "POST", preview_route, input.clone()).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["matched_count"], 1);
        assert_eq!(preview["devices"][0]["connection_name"], "edge");
        assert_eq!(call(&app, "GET", route, Value::Null).await.1, json!([]));
        let (status, saved) = call(&app, "POST", route, input.clone()).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["effective_count"], 1);
        let mut overlap = input.clone();
        overlap["id"] = json!("other");
        assert_eq!(
            call(&app, "POST", preview_route, overlap.clone()).await.1["conflict_count"],
            1
        );
        assert_eq!(
            call(&app, "POST", route, overlap).await.0,
            StatusCode::BAD_REQUEST
        );
        let mut invalid = input.clone();
        invalid["selector"]["model_regex"] = json!("[");
        assert_eq!(
            call(&app, "POST", route, invalid).await.0,
            StatusCode::BAD_REQUEST
        );
        let mut wrong_sink = input.clone();
        wrong_sink["sink_id"] = json!("other");
        assert_eq!(
            call(&app, "POST", preview_route, wrong_sink).await.0,
            StatusCode::BAD_REQUEST
        );
        let binding = json!({"sink_id":"primary","connection_name":"edge","device_id":"custom-id","format":"cisco-ios-running-config"});
        assert_eq!(
            call(&app, "POST", "/api/netfact/bindings", binding).await.0,
            StatusCode::OK
        );
        assert_eq!(
            call(&app, "GET", route, Value::Null).await.1[0]["effective_count"],
            0
        );
        let key = json!({"sink_id":"primary","connection_name":"edge"});
        assert_eq!(
            call(&app, "POST", "/api/netfact/bindings/inherit", key)
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            call(&app, "GET", route, Value::Null).await.1[0]["effective_count"],
            1
        );
        let key = json!({"sink_id":"primary","id":"cisco"});
        assert_eq!(call(&app, "DELETE", route, key).await.0, StatusCode::OK);
        let listed = call(&app, "GET", route, Value::Null).await.1;
        assert_eq!(listed[0]["enabled"], false);
        assert_eq!(listed[0]["effective_count"], 0);
        let unconfigured = build_local_app(AppState::new(web_test_defaults()));
        assert_eq!(
            call(&unconfigured, "POST", route, input).await.0,
            StatusCode::BAD_REQUEST
        );
        db::close_test_db(&path).await;
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[tokio::test]
    async fn local_api_requires_a_valid_web_session() {
        let app = super::build_web_app(AppState::new(web_test_defaults()), "test-password", None);

        let unauthorized_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/backups")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("protected route response");
        assert_eq!(unauthorized_response.status(), StatusCode::UNAUTHORIZED);

        let login_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"test-password"}"#))
                    .unwrap(),
            )
            .await
            .expect("login response");
        assert_eq!(login_response.status(), StatusCode::OK);
        let session_cookie = login_response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .expect("session cookie")
            .to_string();

        let authorized_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/backups")
                    .header(header::COOKIE, &session_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("authorized route response");
        assert_eq!(authorized_response.status(), StatusCode::OK);

        let logout_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header(header::COOKIE, &session_cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .expect("logout response");
        assert_eq!(logout_response.status(), StatusCode::OK);

        let revoked_response = app
            .oneshot(
                Request::builder()
                    .uri("/api/backups")
                    .header(header::COOKIE, session_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("revoked session response");
        assert_eq!(revoked_response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn disable_cache_preserves_existing_cache_control_policy() {
        let app = Router::new()
            .route(
                "/",
                get(|| async {
                    (
                        [(
                            header::CACHE_CONTROL,
                            "no-store, max-age=0, must-revalidate",
                        )],
                        StatusCode::OK,
                    )
                }),
            )
            .layer(middleware::from_fn(disable_cache));

        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .expect("route should respond");

        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&HeaderValue::from_static(
                "no-store, max-age=0, must-revalidate"
            )),
        );
        assert_eq!(
            response.headers().get(header::PRAGMA),
            Some(&HeaderValue::from_static("no-cache")),
        );
        assert_eq!(
            response.headers().get(header::EXPIRES),
            Some(&HeaderValue::from_static("0")),
        );
    }

    #[tokio::test]
    async fn disable_cache_sets_full_cache_control_policy_when_missing() {
        let app = Router::new()
            .route("/", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn(disable_cache));

        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .expect("route should respond");

        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&HeaderValue::from_static(
                "no-store, max-age=0, must-revalidate"
            )),
        );
        assert_eq!(
            response.headers().get(header::PRAGMA),
            Some(&HeaderValue::from_static("no-cache")),
        );
        assert_eq!(
            response.headers().get(header::EXPIRES),
            Some(&HeaderValue::from_static("0")),
        );
    }
}
