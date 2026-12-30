#[cfg(feature = "server")]
use crate::web;
use crate::{application, cli, config, infrastructure, interfaces};
use anyhow::{Context, Result};
use chrono::Local;
use clap::Parser;
use cli::{
    BackupCommands, Cli, Commands, ExecSubcommand, InteractiveSubcommand, OrchestrateSubcommand,
    ShowSubcommand, TxWorkflowSubcommand,
};
use config::paths::ensure_default_layout;
use std::process;
use tracing::error;
use tracing_subscriber::{EnvFilter, fmt, fmt::format::Writer, fmt::time::FormatTime};

use infrastructure::{backup, db};

/// Run the process CLI with its own runtime and tracing subscriber.
/// From an existing Tokio runtime use [`run_cli_from`] instead.
pub fn run_cli() -> process::ExitCode {
    if tokio::runtime::Handle::try_current().is_ok() {
        eprintln!("Use rauto::run_cli_from inside a Tokio runtime");
        return process::ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Failed to start CLI runtime: {error}");
            return process::ExitCode::FAILURE;
        }
    };
    runtime.block_on(run_args(std::env::args_os(), true))
}

/// Run CLI arguments including the program name on the caller's multi-thread Tokio runtime.
/// Uses the process environment and standard streams, leaving tracing setup to the caller.
/// Dropping a running service command requests shutdown. The service keeps the
/// runtime lock until cleanup finishes on the caller's runtime.
pub async fn run_cli_from(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
) -> process::ExitCode {
    run_args(args, false).await
}

async fn run_args(
    args: impl IntoIterator<Item = impl Into<std::ffi::OsString> + Clone>,
    setup_tracing: bool,
) -> process::ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return process::ExitCode::from(code as u8);
        }
    };
    if let Commands::Completion(args) = &cli.command {
        if let Err(error) = cli::completion::generate(args.shell, &mut std::io::stdout().lock()) {
            eprintln!("Failed to generate completions: {error}");
            return process::ExitCode::FAILURE;
        }
        return process::ExitCode::SUCCESS;
    }
    if !tokio::runtime::Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        eprintln!("rauto CLI requires a multi-thread Tokio runtime");
        return process::ExitCode::FAILURE;
    }
    if setup_tracing {
        init_tracing(&cli);
    }

    if let Err(error) = Box::pin(launch(cli)).await {
        if setup_tracing {
            error!("Error: {error:#}");
        } else {
            eprintln!("Error: {error:#}");
        }
        return process::ExitCode::FAILURE;
    }
    process::ExitCode::SUCCESS
}

#[tokio::test]
async fn existing_runtime_never_starts_a_nested_runtime() {
    assert_eq!(run_cli(), process::ExitCode::FAILURE);
    assert_eq!(
        run_cli_from(["rauto", "device", "list"]).await,
        process::ExitCode::FAILURE
    );
    assert_eq!(
        run_cli_from(["rauto", "--version"]).await,
        process::ExitCode::SUCCESS
    );
}

async fn launch(cli: Cli) -> Result<()> {
    use interfaces::runtime::{ExecutionBackend, discover};
    let home = config::paths::rauto_home_dir();
    if let Some(prepared) = cli::execution::prepare(&cli)? {
        match discover(&home).await? {
            ExecutionBackend::Service(client) => {
                let reply = client.execute(&prepared.request).await?;
                return cli::execution::present(reply, &prepared.presentation).await;
            }
            ExecutionBackend::Local(_lock) => {
                ensure_default_layout()?;
                db::init_sync()?;
                let state = application::state::AppState::new(cli.global_opts.into());
                if let interfaces::api::models::ExecutionAction::NetfactCollect {
                    sink_id, ..
                } = &prepared.request.action
                {
                    let sink = application::netfact::bindings::configured_sink(sink_id).await?;
                    state.bind_netfact(Some(sink))?;
                }
                let reply = application::dispatch::execute(state, prepared.request).await;
                return cli::execution::present(reply, &prepared.presentation).await;
            }
        }
    }
    let runtime_lock = if cli.command.is_service() {
        Some(interfaces::runtime::acquire_service(&home).await?)
    } else if matches!(
        cli.command,
        Commands::Device(cli::DeviceCommands::Test)
            | Commands::Profile(cli::ProfileCommands::Autodetect { .. })
            | Commands::Backup(BackupCommands::Restore { .. })
    ) || matches!(&cli.command, Commands::Device(cli::DeviceCommands::Discover(args)) if args.command.is_none())
    {
        match discover(&home).await? {
            ExecutionBackend::Local(lock) => Some(lock),
            ExecutionBackend::Service(_) if matches!(cli.command, Commands::Backup(_)) => {
                anyhow::bail!("stop the service before restoring a backup")
            }
            ExecutionBackend::Service(_) => anyhow::bail!(
                "this diagnostic command requires exclusive runtime ownership; stop the service first, or use its Web/API diagnostics"
            ),
        }
    } else {
        None
    };

    ensure_default_layout().context("Failed to initialize ~/.rauto layout")?;
    if !matches!(
        cli.command,
        Commands::Backup(BackupCommands::Restore { .. })
    ) {
        db::init_sync().context("Failed to initialize SQLite database")?;
    }
    run(cli, runtime_lock).await
}

fn init_tracing(cli: &Cli) {
    let tracer = tracing_log::LogTracer::builder();
    #[cfg(feature = "server")]
    let tracer = match &cli.command {
        Commands::Serve(args) if args.enable_terminal_proxy || args.enable_connection_tunnel => {
            tracer.ignore_all(["tungstenite", "tokio_tungstenite", "russh"])
        }
        #[cfg(feature = "web")]
        Commands::Web(args) if args.enable_terminal_proxy || args.enable_connection_tunnel => {
            tracer.ignore_all(["tungstenite", "tokio_tungstenite", "russh"])
        }
        _ => tracer,
    };
    let _ = tracer.init();
    let default_level = if cli.command.is_service() {
        "info"
    } else {
        "error"
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let _ = fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_timer(LocalTimer)
        .try_init();
}

struct LocalTimer;

impl FormatTime for LocalTimer {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z"))
    }
}

async fn run(cli: Cli, _runtime_lock: Option<infrastructure::runtime::RuntimeLock>) -> Result<()> {
    match cli.command {
        Commands::Completion(_) => unreachable!("completion is handled before initialization"),
        Commands::Exec(cmd) => match cmd.command {
            Some(ExecSubcommand::Template { command }) => {
                cli::exec::run_template_command(command).await?;
            }
            None => {
                unreachable!("exec uses the shared execution service");
            }
        },
        Commands::Show(cmd) => match cmd.command {
            Some(ShowSubcommand::Object { command }) => {
                cli::exec::run_show_object_command(command)?;
            }
            None => {
                cli::exec::run_show(cmd.run, &cli.global_opts).await?;
            }
        },
        Commands::Interactive(cmd) => match cmd.command {
            Some(InteractiveSubcommand::Template { command }) => {
                cli::interactive::run_interactive_template_command(command).await?;
            }
            None => {
                unreachable!("interactive uses the shared execution service");
            }
        },
        Commands::Upload(_) => unreachable!("uploads use the shared execution service"),
        Commands::Config(cmd) => {
            cli::config_fetch::run_config_command(cmd, &cli.global_opts).await?;
        }
        Commands::TxWorkflow(cmd) => match cmd.command {
            Some(TxWorkflowSubcommand::Publish { name, file }) => {
                cli::tx_workflow::set_publication(&name, Some(file)).await?;
            }
            Some(TxWorkflowSubcommand::Unpublish { name }) => {
                cli::tx_workflow::set_publication(&name, None).await?;
            }
            Some(TxWorkflowSubcommand::Template { command }) => {
                cli::tx_workflow::run_tx_workflow_template_command(command).await?;
            }
            None => {
                unreachable!("workflows use the shared execution service");
            }
        },
        Commands::Orchestrate(cmd) => match cmd.command {
            Some(OrchestrateSubcommand::Template { command }) => {
                cli::json_templates::run_orchestration_template_command(command).await?;
            }
            None => {
                unreachable!("orchestration uses the shared execution service");
            }
        },
        Commands::Timer(command) => {
            cli::timer::run(command).await?;
        }
        Commands::Schedule(command) => {
            cli::schedule::run_schedule_command(command).await?;
        }
        Commands::Backup(cmd) => match cmd {
            BackupCommands::Create { output } => {
                let path = backup::create_backup(output).await?;
                println!("Backup created: {}", path.to_string_lossy());
            }
            BackupCommands::Restore { archive, replace } => {
                backup::restore_backup(&archive, replace, _runtime_lock.as_ref())?;
                ensure_default_layout()?;
                println!(
                    "Backup restored from '{}' (replace={})",
                    archive.to_string_lossy(),
                    replace
                );
            }
            BackupCommands::List => {
                let files = backup::list_backups()?;
                if files.is_empty() {
                    println!("-");
                } else {
                    for file in files {
                        println!("- {}", file.to_string_lossy());
                    }
                }
            }
        },
        #[cfg(feature = "web")]
        Commands::Web(args) => {
            start_service(
                args,
                cli.global_opts.into(),
                _runtime_lock.expect("service holds runtime ownership"),
            )
            .await?;
        }
        #[cfg(feature = "server")]
        Commands::Serve(args) => {
            start_service(
                args,
                cli.global_opts.into(),
                _runtime_lock.expect("service holds runtime ownership"),
            )
            .await?;
        }
        #[cfg(feature = "agent")]
        Commands::Agent(args) => {
            let sink = args
                .netfact
                .build_sink()?
                .context("agent mode requires --netfact-endpoint and --netfact-space")?;
            let config = crate::agent::config::AgentConfig::new(
                sink,
                args.heartbeat_interval,
                args.probe_report_interval.unwrap_or(300),
            )?;
            let lock = _runtime_lock.expect("service holds runtime ownership");
            web::supervise(stop_on_interrupt(), |stopped| async move {
                web::run_agent_server(
                    args.bind,
                    args.port,
                    args.agent_token,
                    config,
                    cli.global_opts.into(),
                    &lock,
                    stopped,
                )
                .await
            })
            .await??;
        }
        Commands::Device(cmd) => match cmd {
            cli::DeviceCommands::Discover(args) => match args.command {
                Some(command) => {
                    cli::discovery::run_device_discovery_command(command, &cli.global_opts).await?;
                }
                None => {
                    cli::discovery::run_device_discovery(args.scan, &cli.global_opts).await?;
                }
            },
            command => {
                cli::ops::run_device_command(command, &cli.global_opts).await?;
            }
        },
        Commands::Credential(cmd) => {
            cli::ops::run_credential_command(cmd).await?;
        }
        Commands::Profile(cmd) => {
            cli::ops::run_profile_command(cmd, &cli.global_opts).await?;
        }
        Commands::Inventory(cmd) => {
            cli::ops::run_inventory_command(cmd).await?;
        }
        Commands::Netfact(cmd) => {
            cli::netfact::run(cmd).await?;
        }
        Commands::Session(args) => {
            cli::session::run_session_command(args, &cli.global_opts).await?;
        }
        Commands::Blacklist(cmd) => {
            cli::ops::run_blacklist_command(cmd).await?;
        }
        Commands::Textfsm(cmd) => {
            cli::exec::run_textfsm_command(cmd)?;
        }
    }

    Ok(())
}

#[cfg(feature = "server")]
async fn stop_on_interrupt() {
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(feature = "server")]
async fn start_service(
    args: cli::WebArgs,
    defaults: application::options::ConnectionDefaults,
    lock: infrastructure::runtime::RuntimeLock,
) -> Result<()> {
    let integration_grpc = args
        .integration_grpc_config
        .as_deref()
        .map(crate::IntegrationGrpcConfig::from_file)
        .transpose()?;
    let sink = args.netfact.build_sink()?;
    let options = crate::ServeOptions {
        integration_grpc,
        allow_credential_secret_export: args.allow_credential_secret_export,
        bastion: crate::BastionOptions {
            enable_terminal_proxy: args.enable_terminal_proxy,
            enable_shared_terminal_session: args.enable_shared_terminal_session,
            shared_session_detach_grace_secs: args.shared_session_detach_grace_secs,
            enable_connection_tunnel: args.enable_connection_tunnel,
            max_proxy_sessions: args.max_proxy_sessions,
            proxy_idle_timeout_secs: args.proxy_idle_timeout_secs,
            proxy_max_lifetime_secs: args.proxy_max_lifetime_secs,
        },
    };
    let password = config::app_config::load_or_create_web_password()?;
    if password.generated {
        println!("Generated Web login password: {}", password.password);
        println!("Saved Web configuration to: {}", password.path.display());
    }
    let listener = tokio::net::TcpListener::bind((args.bind.as_str(), args.port)).await?;
    web::supervise(stop_on_interrupt(), |stopped| async move {
        web::run_web_server(
            listener,
            password.password,
            defaults,
            sink,
            options,
            &lock,
            stopped,
        )
        .await
    })
    .await?
}
