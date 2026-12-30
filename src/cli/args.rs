use crate::application::options::ConnectionDefaults;
use crate::config::linux_shell::LinuxShellFlavor;
use crate::config::ssh_security::SshSecurityProfile;
use clap::{Args, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RecordLevelOpt {
    KeyEventsOnly,
    Full,
}

#[derive(Args, Debug)]
pub struct InteractiveArgs {
    /// Saved interactive command template name
    #[arg(long, short = 't')]
    pub template: Option<String>,

    /// Saved device name to execute against. Repeat to target multiple devices.
    #[arg(short = 'T', long = "target", value_name = "DEVICE")]
    pub targets: Vec<String>,

    /// Inventory group name. Repeat to include devices from multiple groups.
    #[arg(short = 'g', long = "group", value_name = "GROUP")]
    pub groups: Vec<String>,

    /// Saved device label/tag. Repeat to include devices matching any label.
    #[arg(
        short = 'L',
        long = "label",
        visible_alias = "tag",
        value_name = "LABEL"
    )]
    pub labels: Vec<String>,

    /// Maximum concurrent device connections for multi-target interactive command execution (default 4)
    #[arg(short = 'N', visible_alias = "parallel", long, value_name = "N")]
    pub max_parallel: Option<usize>,

    /// Path to a TOML file containing an ad-hoc interactive command template
    #[arg(long, short = 'f')]
    pub file: Option<PathBuf>,

    /// Path to a JSON file containing template variables
    #[arg(long, short = 'v')]
    pub vars: Option<PathBuf>,

    /// Inline JSON variables
    #[arg(short = 'J', long)]
    pub vars_json: Option<String>,

    /// TextFSM template file(s) to parse command output.
    /// Repeat this option to match templates by command order; the last template is reused when there are more commands than templates.
    #[arg(short = 'F', visible_alias = "tfsm", long)]
    pub textfsm_template: Vec<PathBuf>,

    /// Parse command output with TextFSM. The platform is inferred from the device profile.
    #[arg(short = 'p', visible_alias = "parse", long)]
    pub parse_textfsm: bool,

    /// Export successful TextFSM parsed output to an Excel .xlsx file
    #[arg(short = 'x', visible_alias = "excel", long)]
    pub textfsm_excel: Option<PathBuf>,

    /// Keep TextFSM Error rules such as `^. -> Error` instead of filtering them
    #[arg(visible_alias = "strict", long)]
    pub textfsm_strict_errors: bool,

    /// Save SSH session recording to this JSONL file
    #[arg(long, short = 'r')]
    pub record_file: Option<PathBuf>,

    /// Session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Args, Debug)]
pub struct UploadArgs {
    /// Local file path on the machine running rauto
    #[arg(short = 'f', visible_alias = "local", long)]
    pub local_path: PathBuf,

    /// Destination file path on the remote host
    #[arg(short = 'o', visible_alias = "remote", long)]
    pub remote_path: String,

    /// Upload timeout in seconds
    #[arg(visible_alias = "timeout", long, default_value_t = 300)]
    pub timeout_secs: u64,

    /// Optional upload buffer size in bytes
    #[arg(visible_alias = "buffer", long)]
    pub buffer_size: Option<usize>,

    /// Emit upload progress logs from the SFTP helper
    #[arg(visible_alias = "progress", long)]
    pub show_progress: bool,

    /// Save SSH session recording to this JSONL file
    #[arg(long, short = 'r')]
    pub record_file: Option<PathBuf>,

    /// Save SSH session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Args, Debug)]
pub struct ExecArgs {
    /// The command string to execute
    #[arg(required_unless_present = "template", conflicts_with = "template")]
    pub command: Option<String>,

    /// Saved command template name
    #[arg(
        long,
        short = 't',
        conflicts_with_all = ["command", "targets", "groups", "labels", "max_parallel", "mode"]
    )]
    pub template: Option<String>,

    /// Path to a JSON file containing variables for --template
    #[arg(long, short = 'v', requires = "template", conflicts_with = "command")]
    pub vars: Option<PathBuf>,

    /// Dry run: render --template without executing on the device
    #[arg(short = 'n', long, requires = "template", conflicts_with = "command")]
    pub dry_run: bool,

    /// Saved device name to execute against. Repeat to target multiple devices.
    #[arg(short = 'T', long = "target", value_name = "DEVICE")]
    pub targets: Vec<String>,

    /// Inventory group name. Repeat to include devices from multiple groups.
    #[arg(short = 'g', long = "group", value_name = "GROUP")]
    pub groups: Vec<String>,

    /// Saved device label/tag. Repeat to include devices matching any label.
    #[arg(
        short = 'L',
        long = "label",
        visible_alias = "tag",
        value_name = "LABEL"
    )]
    pub labels: Vec<String>,

    /// Maximum concurrent device connections for multi-target exec (default 4)
    #[arg(short = 'N', visible_alias = "parallel", long, value_name = "N")]
    pub max_parallel: Option<usize>,

    /// TextFSM template file to parse command output.
    /// With --template, repeat to match rendered commands in order; the last file is reused for remaining commands.
    #[arg(short = 'F', visible_alias = "tfsm", long)]
    pub textfsm_template: Vec<PathBuf>,

    /// Parse command output with TextFSM. The platform is inferred from the device profile.
    #[arg(short = 'p', visible_alias = "parse", long)]
    pub parse_textfsm: bool,

    /// Export successful TextFSM parsed output to an Excel .xlsx file
    #[arg(short = 'x', visible_alias = "excel", long)]
    pub textfsm_excel: Option<PathBuf>,

    /// Keep TextFSM Error rules such as `^. -> Error` instead of filtering them
    #[arg(visible_alias = "strict", long)]
    pub textfsm_strict_errors: bool,

    /// Execution mode or candidate modes separated by comma/pipe (e.g. "Enable", "Root,User")
    #[arg(long, short = 'm')]
    pub mode: Option<String>,

    /// Save SSH session recording to this JSONL file
    #[arg(long, short = 'r')]
    pub record_file: Option<PathBuf>,

    /// Session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Args, Debug)]
pub struct ShowArgs {
    /// NTC-supported show object, for example version, interfaces, route, arp
    pub object: Option<String>,

    /// Saved device name to execute against. Repeat to target multiple devices.
    #[arg(short = 'T', long = "target", value_name = "DEVICE")]
    pub targets: Vec<String>,

    /// Inventory group name. Repeat to include devices from multiple groups.
    #[arg(short = 'g', long = "group", value_name = "GROUP")]
    pub groups: Vec<String>,

    /// Saved device label/tag. Repeat to include devices matching any label.
    #[arg(
        short = 'L',
        long = "label",
        visible_alias = "tag",
        value_name = "LABEL"
    )]
    pub labels: Vec<String>,

    /// Maximum concurrent device connections for multi-target show (default 4)
    #[arg(short = 'N', visible_alias = "parallel", long, value_name = "N")]
    pub max_parallel: Option<usize>,

    /// List available show objects for the resolved or selected platform
    #[arg(long)]
    pub list: bool,

    /// Execution mode or candidate modes separated by comma/pipe (e.g. "Enable", "Root,User")
    #[arg(long, short = 'm')]
    pub mode: Option<String>,

    /// Print the resolved device command before execution
    #[arg(visible_alias = "print-cmd", long)]
    pub print_command: bool,

    /// Disable automatic TextFSM parsing for show output
    #[arg(long)]
    pub no_parse: bool,

    /// Export successful TextFSM parsed output to an Excel .xlsx file
    #[arg(short = 'x', visible_alias = "excel", long)]
    pub textfsm_excel: Option<PathBuf>,

    /// Keep TextFSM Error rules such as `^. -> Error` instead of filtering them
    #[arg(visible_alias = "strict", long)]
    pub textfsm_strict_errors: bool,

    /// Save SSH session recording to this JSONL file
    #[arg(long, short = 'r')]
    pub record_file: Option<PathBuf>,

    /// Session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Args, Debug)]
pub struct TxWorkflowArgs {
    /// Path to TxWorkflow JSON file
    pub workflow_file: Option<PathBuf>,

    /// Saved TxWorkflow JSON template name
    #[arg(long, short = 't')]
    pub template: Option<String>,

    /// Path to a JSON file containing variables for templates or workflow controls
    #[arg(long, short = 'v')]
    pub vars: Option<PathBuf>,

    /// Optional TextFSM template file to parse each command output
    #[arg(short = 'F', visible_alias = "tfsm", long)]
    pub textfsm_template: Option<PathBuf>,

    /// Inline JSON variables for templates or workflow controls
    #[arg(short = 'J', long)]
    pub vars_json: Option<String>,

    /// Dry run: print workflow plan and exit (use --json for raw JSON)
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Visualize workflow structure and rollback plan in terminal, then exit
    #[arg(long)]
    pub view: bool,

    /// Print workflow result as JSON
    #[arg(short = 'j', long)]
    pub json: bool,

    /// Save SSH session recording to this JSONL file
    #[arg(long, short = 'r')]
    pub record_file: Option<PathBuf>,

    /// Session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Args, Debug)]
pub struct OrchestrateArgs {
    /// Path to orchestration plan JSON file
    pub plan_file: Option<PathBuf>,

    /// Saved orchestration JSON template name
    #[arg(long, short = 't')]
    pub template: Option<String>,

    /// Path to a JSON file containing variables for --template
    #[arg(long, short = 'v')]
    pub vars: Option<PathBuf>,

    /// Optional TextFSM template file to parse each command output
    #[arg(short = 'F', visible_alias = "tfsm", long)]
    pub textfsm_template: Option<PathBuf>,

    /// Inline JSON variables for --template
    #[arg(short = 'J', long)]
    pub vars_json: Option<String>,

    /// Dry run: print orchestration plan and exit (use --json for raw JSON)
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Visualize orchestration structure in terminal, then exit
    #[arg(long)]
    pub view: bool,

    /// Print orchestration result as JSON
    #[arg(short = 'j', long)]
    pub json: bool,

    /// Session recording level for each target execution
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[cfg(feature = "server")]
#[derive(Args, Debug)]
pub struct WebArgs {
    /// Bind address for web server
    #[arg(short = 'b', long, default_value = "127.0.0.1")]
    pub bind: String,

    /// Listen port for web server
    #[arg(short = 'p', long, default_value = "3000")]
    pub port: u16,

    #[arg(
        long,
        env = "RAUTO_INTEGRATION_GRPC_CONFIG",
        hide_env_values = true,
        value_name = "FILE",
        help = "Enable read-only integration gRPC using a JSON client configuration"
    )]
    pub integration_grpc_config: Option<PathBuf>,

    #[arg(
        long,
        env = "RAUTO_ALLOW_CREDENTIAL_SECRET_EXPORT",
        value_parser = clap::builder::BoolishValueParser::new(),
        help = "Allow Web managers to download device secrets for credential sync (requires a trusted transport)"
    )]
    pub allow_credential_secret_export: bool,

    #[arg(long, env = "RAUTO_ENABLE_TERMINAL_PROXY", value_parser = clap::builder::BoolishValueParser::new(), help = "Allow managed SSH terminals (trust and pin host keys on first use by default)")]
    pub enable_terminal_proxy: bool,

    #[arg(
        long,
        env = "RAUTO_BASTION_STRICT_HOST_KEY",
        value_parser = clap::builder::BoolishValueParser::new(),
        help = "Require a preconfigured bastion_known_hosts entry for managed SSH terminals"
    )]
    pub bastion_strict_host_key: bool,

    #[arg(
        long,
        requires = "enable_terminal_proxy",
        env = "RAUTO_ENABLE_SHARED_TERMINAL_SESSION",
        value_parser = clap::builder::BoolishValueParser::new(),
        help = "Allow Web managers to share a pinned PTY with automated execution"
    )]
    pub enable_shared_terminal_session: bool,

    #[arg(
        long,
        env = "RAUTO_SHARED_SESSION_DETACH_GRACE_SECS",
        default_value = "30",
        help = "Retain disconnected shared terminals for this many seconds"
    )]
    pub shared_session_detach_grace_secs: u32,

    #[arg(long, env = "RAUTO_ENABLE_CONNECTION_TUNNEL", value_parser = clap::builder::BoolishValueParser::new(), help = "Allow Web managers to open TCP tunnels to saved SSH endpoints")]
    pub enable_connection_tunnel: bool,

    #[arg(
        long,
        env = "RAUTO_MAX_PROXY_SESSIONS",
        default_value = "32",
        help = "Shared limit for terminals and tunnels"
    )]
    pub max_proxy_sessions: std::num::NonZeroU16,

    #[arg(
        long,
        env = "RAUTO_PROXY_IDLE_TIMEOUT_SECS",
        default_value = "1800",
        help = "Close proxies after this many seconds without data"
    )]
    pub proxy_idle_timeout_secs: std::num::NonZeroU32,

    #[arg(
        long,
        env = "RAUTO_PROXY_MAX_LIFETIME_SECS",
        default_value = "28800",
        help = "Maximum lifetime of each proxy session in seconds"
    )]
    pub proxy_max_lifetime_secs: std::num::NonZeroU32,

    #[command(flatten)]
    pub netfact: NetfactArgs,
}

/// Startup-only configuration for the delivery target.
///
/// A complete set of options enables delivery. Supplying only part of the
/// configuration is rejected before the server binds its listener.
#[cfg(feature = "server")]
#[derive(Args, Debug, Clone, Default)]
pub struct NetfactArgs {
    /// Delivery service gRPC endpoint (for example https://collector.example:50051)
    #[arg(long, env = "RAUTO_NETFACT_ENDPOINT")]
    pub netfact_endpoint: Option<String>,

    /// Target space for this agent's reports
    #[arg(long, env = "RAUTO_NETFACT_SPACE")]
    pub netfact_space: Option<String>,

    /// Stable sink identifier used for local delivery state
    #[arg(long, env = "RAUTO_NETFACT_SINK_ID")]
    pub netfact_sink_id: Option<String>,

    /// Open-mode source ID (defaults to rauto-<hostname>)
    #[arg(long, env = "RAUTO_NETFACT_AGENT_ID", conflicts_with_all = ["netfact_username", "netfact_password_env"])]
    pub netfact_agent_id: Option<String>,

    /// Username for password authentication with the delivery service
    #[arg(
        long,
        env = "RAUTO_NETFACT_USERNAME",
        conflicts_with = "netfact_agent_id",
        requires = "netfact_password_env"
    )]
    pub netfact_username: Option<String>,

    /// Environment variable containing the delivery service password
    #[arg(
        long,
        env = "RAUTO_NETFACT_PASSWORD_ENV",
        conflicts_with = "netfact_agent_id",
        requires = "netfact_username"
    )]
    pub netfact_password_env: Option<String>,

    /// PEM CA bundle used to verify the delivery endpoint
    #[arg(long, env = "RAUTO_NETFACT_CA_FILE")]
    pub netfact_ca_file: Option<PathBuf>,

    /// TLS server name override
    #[arg(long, env = "RAUTO_NETFACT_SERVER_NAME")]
    pub netfact_server_name: Option<String>,

    /// Permit plaintext transport (HTTP endpoints enable this automatically)
    #[arg(long, env = "RAUTO_NETFACT_ALLOW_INSECURE", default_value_t = false)]
    pub netfact_allow_insecure: bool,

    /// Create the target space when it does not exist (requires management permission)
    #[arg(long, env = "RAUTO_NETFACT_CREATE_SPACE", default_value_t = false)]
    pub netfact_create_space: bool,

    /// Maximum number of reports retained in the local delivery outbox
    #[arg(long, env = "RAUTO_NETFACT_MAX_PENDING_REPORTS")]
    pub netfact_max_pending_reports: Option<u32>,

    /// Maximum bytes retained in the local delivery outbox
    #[arg(long, env = "RAUTO_NETFACT_MAX_PENDING_BYTES")]
    pub netfact_max_pending_bytes: Option<u64>,
}

#[cfg(feature = "server")]
impl NetfactArgs {
    pub fn build_sink(&self) -> anyhow::Result<Option<crate::domain::netfact::Sink>> {
        let configured = self.netfact_endpoint.is_some()
            || self.netfact_space.is_some()
            || self.netfact_sink_id.is_some()
            || self.netfact_agent_id.is_some()
            || self.netfact_username.is_some()
            || self.netfact_password_env.is_some()
            || self.netfact_ca_file.is_some()
            || self.netfact_server_name.is_some()
            || self.netfact_allow_insecure
            || self.netfact_create_space
            || self.netfact_max_pending_reports.is_some()
            || self.netfact_max_pending_bytes.is_some();
        if !configured {
            return Ok(None);
        }
        let endpoint = self.netfact_endpoint.clone().ok_or_else(|| {
            anyhow::anyhow!("--netfact-endpoint is required when netfact delivery is configured")
        })?;
        let allow_insecure = endpoint.starts_with("http://") || self.netfact_allow_insecure;
        let space_id = self.netfact_space.clone().ok_or_else(|| {
            anyhow::anyhow!("--netfact-space is required when netfact delivery is configured")
        })?;
        let auth = match (
            &self.netfact_agent_id,
            &self.netfact_username,
            &self.netfact_password_env,
        ) {
            (Some(agent_id), None, None) => crate::domain::netfact::Authentication::None {
                agent_id: agent_id.clone(),
            },
            (None, Some(username), Some(password_env)) => {
                crate::domain::netfact::Authentication::Password {
                    username: username.clone(),
                    password_env: password_env.clone(),
                }
            }
            (None, None, None) => {
                let hostname = hostname::get().map_err(|_| {
                    anyhow::anyhow!("hostname is unavailable; set --netfact-agent-id explicitly")
                })?;
                crate::domain::netfact::Authentication::None {
                    agent_id: crate::domain::netfact::agent_id_from_hostname(
                        &hostname.to_string_lossy(),
                    )?,
                }
            }
            _ => anyhow::bail!(
                "netfact authentication must be either --netfact-agent-id or --netfact-username with --netfact-password-env"
            ),
        };
        let sink = crate::domain::netfact::Sink {
            id: self
                .netfact_sink_id
                .clone()
                .unwrap_or_else(|| "primary".to_string()),
            endpoint,
            space_id,
            auth: Some(auth),
            ca_file: self
                .netfact_ca_file
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            server_name: self.netfact_server_name.clone(),
            allow_insecure,
            create_space: self.netfact_create_space,
            enabled: true,
            max_pending_reports: self.netfact_max_pending_reports.unwrap_or(10_000),
            max_pending_bytes: self.netfact_max_pending_bytes.unwrap_or(64 * 1024 * 1024),
        };
        sink.validate()?;
        Ok(Some(sink))
    }
}

#[cfg(feature = "agent")]
#[derive(Args, Debug)]
pub struct AgentArgs {
    /// Bind address for agent web server
    #[arg(short = 'b', long, default_value = "127.0.0.1")]
    pub bind: String,

    /// Listen port for agent web server
    #[arg(short = 'p', long, default_value = "8123")]
    pub port: u16,

    /// Optional token protecting the Agent's local HTTP and gRPC listener
    #[arg(long, env = "RAUTO_AGENT_TOKEN")]
    pub agent_token: Option<String>,

    /// Heartbeat interval in seconds for reporting agent runtime status
    #[arg(long, env = "RAUTO_AGENT_HEARTBEAT_INTERVAL", default_value_t = 30)]
    pub heartbeat_interval: u64,

    /// Periodic device liveness probe/report interval in seconds (0 disables it)
    #[arg(
        visible_alias = "probe-interval",
        long,
        env = "RAUTO_AGENT_PROBE_REPORT_INTERVAL"
    )]
    pub probe_report_interval: Option<u64>,

    #[command(flatten)]
    pub netfact: NetfactArgs,
}

#[derive(Args, Debug, Clone)]
pub struct GlobalOpts {
    /// Device hostname or IP address
    #[arg(long, short = 'H', global = true)]
    pub host: Option<String>,

    /// SSH port
    #[arg(
        id = "ssh_port",
        long = "ssh-port",
        short = 'P',
        value_name = "PORT",
        global = true
    )]
    pub port: Option<u16>,

    /// SSH security profile for key exchange / cipher compatibility
    #[arg(visible_alias = "security", long, global = true, value_enum)]
    pub ssh_security: Option<SshSecurityProfile>,

    /// Linux shell flavor used by linux profile exit-code capture (posix/bash or fish)
    #[arg(visible_alias = "shell", long, global = true, value_enum)]
    pub linux_shell_flavor: Option<LinuxShellFlavor>,

    /// Device profile name (e.g. cisco, huawei, linux, fortinet, or custom)
    #[arg(long, short = 'D', global = true)]
    pub device_profile: Option<String>,

    /// Ignore autodetect cache and probe the target again, then refresh the cached profile
    #[arg(long, global = true, default_value_t = false)]
    pub force_autodetect: bool,

    /// Retry transient connection failures for ordinary commands and interactive commands.
    /// Retries have at-least-once semantics; keep disabled for commands that are unsafe to repeat.
    #[arg(
        visible_alias = "retries",
        long,
        global = true,
        env = "RAUTO_SESSION_RETRIES",
        default_value_t = ConnectionDefaults::default().session_retries
    )]
    pub session_retries: usize,

    /// Initial delay before retrying a transient session failure
    #[arg(
        visible_alias = "retry-delay-ms",
        long,
        global = true,
        env = "RAUTO_RETRY_INITIAL_BACKOFF_MS",
        default_value_t = ConnectionDefaults::default().retry_initial_backoff_ms
    )]
    pub retry_initial_backoff_ms: u64,

    /// Maximum exponential backoff delay for session retries
    #[arg(
        visible_alias = "retry-max-ms",
        long,
        global = true,
        env = "RAUTO_RETRY_MAX_BACKOFF_MS",
        default_value_t = ConnectionDefaults::default().retry_max_backoff_ms
    )]
    pub retry_max_backoff_ms: u64,

    /// Also retry SSH authentication rejections (disabled by default)
    #[arg(
        visible_alias = "retry-auth",
        long,
        global = true,
        env = "RAUTO_RETRY_AUTHENTICATION_ERRORS",
        default_value_t = ConnectionDefaults::default().retry_authentication_errors
    )]
    pub retry_authentication_errors: bool,

    /// Select a saved device by name
    #[arg(long = "device", short = 'd', value_name = "DEVICE", global = true)]
    pub connection: Option<String>,

    /// Reusable device credential name or id
    #[arg(short = 'C', visible_alias = "cred", long, global = true)]
    pub credential: Option<String>,

    /// Save the effective device settings with this name after a successful connection
    #[arg(
        visible_alias = "save",
        long = "save-device",
        short = 'S',
        value_name = "NAME",
        global = true
    )]
    pub save_connection: Option<String>,
}

impl From<GlobalOpts> for ConnectionDefaults {
    fn from(options: GlobalOpts) -> Self {
        Self {
            engine: crate::Engine::default(),
            host: options.host,
            port: options.port,
            ssh_security: options.ssh_security,
            linux_shell_flavor: options.linux_shell_flavor,
            device_profile: options.device_profile,
            force_autodetect: options.force_autodetect,
            session_retries: options.session_retries,
            retry_initial_backoff_ms: options.retry_initial_backoff_ms,
            retry_max_backoff_ms: options.retry_max_backoff_ms,
            retry_authentication_errors: options.retry_authentication_errors,
            connection: options.connection,
            credential: options.credential,
            save_connection: options.save_connection,
        }
    }
}
