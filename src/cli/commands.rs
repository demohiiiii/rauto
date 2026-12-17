#[cfg(feature = "agent")]
use super::args::AgentArgs;
#[cfg(feature = "server")]
use super::args::WebArgs;
use super::args::{
    ExecArgs, GlobalOpts, InteractiveArgs, OrchestrateArgs, RecordLevelOpt, ShowArgs,
    TxWorkflowArgs, UploadArgs,
};
use crate::config::device_credential_store::DeviceAuthType;
use clap::{
    ArgMatches, Args, Command, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum,
};
use std::path::PathBuf;

#[derive(Debug)]
pub struct Cli {
    pub command: Commands,
    pub global_opts: GlobalOpts,
}

impl Parser for Cli {}

impl CommandFactory for Cli {
    fn command() -> Command {
        super::option_scope::configure(Self::definition(false), true)
    }

    fn command_for_update() -> Command {
        super::option_scope::configure(Self::definition(true), true)
    }
}

impl Cli {
    fn definition(update: bool) -> Command {
        let command = Command::new("rauto")
            .version(env!("CARGO_PKG_VERSION"))
            .about("Network Device Automation CLI");
        if update {
            Commands::augment_subcommands_for_update(GlobalOpts::augment_args_for_update(command))
        } else {
            Commands::augment_subcommands(GlobalOpts::augment_args(command))
                .subcommand_required(true)
                .arg_required_else_help(true)
        }
    }

    pub(super) fn completion_command() -> Command {
        super::option_scope::configure(Self::definition(false), false)
    }
}

impl FromArgMatches for Cli {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        super::option_scope::validate(matches)?;
        Ok(Self {
            command: Commands::from_arg_matches(matches)?,
            global_opts: GlobalOpts::from_arg_matches(matches)?,
        })
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        super::option_scope::validate(matches)?;
        self.command.update_from_arg_matches(matches)?;
        self.global_opts.update_from_arg_matches(matches)
    }
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Commands {
    /// Execute show objects and manage custom objects for device profiles
    Show(ShowCommand),

    /// Execute raw commands or saved templates and manage command templates
    Exec(ExecCommand),

    /// Execute interactive commands and manage their templates
    #[command(name = "interactive")]
    Interactive(InteractiveCommand),

    /// Execute transaction workflows and manage workflow templates
    #[command(name = "tx-workflow")]
    TxWorkflow(TxWorkflowCommand),

    /// Execute orchestration plans and manage orchestration templates
    #[command(name = "orchestrate")]
    Orchestrate(OrchestrateCommand),

    /// Upload a local file to the remote host over SFTP
    Upload(UploadArgs),

    /// Manage saved device connections and connectivity checks
    #[command(visible_alias = "connection")]
    #[command(subcommand)]
    Device(DeviceCommands),

    /// Manage reusable device credentials
    #[command(visible_alias = "credentials")]
    #[command(subcommand)]
    Credential(CredentialCommands),

    /// Manage inventory groups and variable resolution over saved connections
    #[command(subcommand)]
    Inventory(InventoryCommands),

    /// Manage device profiles
    #[command(subcommand)]
    Profile(ProfileCommands),

    /// Fetch device configurations and manage config fetch commands
    Config(ConfigCmd),

    /// Manage device bindings and track delivery of collected data
    #[command(subcommand)]
    Netfact(NetfactCommands),

    /// Manage custom TextFSM templates and profile command mappings
    #[command(subcommand)]
    Textfsm(TextfsmCommands),

    /// Manage blocked command patterns
    #[command(subcommand)]
    Blacklist(BlacklistCommands),

    /// Manage persisted cron schedules
    #[command(subcommand)]
    Schedule(ScheduleCommands),

    /// Manage reusable collection and task timers
    #[command(subcommand)]
    Timer(TimerCommands),

    /// Start web service with visual UI
    #[cfg(feature = "web")]
    Web(WebArgs),

    /// Run the local execution service (use a service manager to keep it in the background)
    #[cfg(feature = "server")]
    Serve(WebArgs),

    /// Start an Agent that receives tasks over an outbound gRPC channel
    #[cfg(feature = "agent")]
    Agent(AgentArgs),

    /// Inspect, manage, and replay session records; defaults to the most recent record
    Session(SessionArgs),

    /// Backup and restore rauto runtime data
    #[command(subcommand)]
    Backup(BackupCommands),

    /// Generate static shell completions for commands and options
    Completion(super::completion::CompletionArgs),
}

impl Commands {
    pub fn is_service(&self) -> bool {
        match self {
            #[cfg(feature = "web")]
            Self::Web(_) => true,
            #[cfg(feature = "server")]
            Self::Serve(_) => true,
            #[cfg(feature = "agent")]
            Self::Agent(_) => true,
            _ => false,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum NetfactCommands {
    /// Collect one bound configuration or operational dataset and durably enqueue it
    Collect {
        connection_name: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
        #[arg(long, default_value = "running")]
        kind: String,
    },
    /// Manage collector-side TextFSM and Rhai normalizers
    #[command(subcommand)]
    Normalizer(NetfactNormalizerCommands),
    /// Manage dynamic bindings by inventory groups, labels and device facts
    #[command(subcommand)]
    Rule(NetfactRuleCommands),
    /// Remove a single-device mapping or opt-out and inherit matching rules
    Inherit {
        connection_name: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
    },
    /// List device bindings, including disabled bindings
    Bindings {
        #[arg(long)]
        sink_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create, update or re-enable a saved connection's running-configuration binding
    Bind {
        /// Existing saved rauto connection name
        connection_name: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
        /// Device ID in the target space (defaults to the saved connection name)
        #[arg(long)]
        device_id: Option<String>,
        /// Source connection identity (defaults to the saved connection name)
        #[arg(long)]
        connection_id: Option<String>,
        /// Show object to collect, or running for the full configuration
        #[arg(long, default_value = "running")]
        kind: String,
        /// Format bound to a collector-side normalizer
        #[arg(long)]
        format: String,
        #[arg(long)]
        json: bool,
        /// Reusable timer ID; omit for manual collection only
        #[arg(long)]
        timer_id: Option<String>,
    },
    /// Disable a binding while retaining queued reports and delivery history
    Unbind {
        connection_name: String,
        #[arg(long, default_value = "running")]
        kind: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
    },
    /// Inspect the local queue, retry reasons, and the last acceptance and publication times
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Inspect and recover durable deliveries that require operator action
    #[command(subcommand)]
    Deliveries(NetfactDeliveryCommands),
}

#[derive(Subcommand, Debug)]
pub enum NetfactDeliveryCommands {
    /// List recent durable deliveries, including blocked and terminal states
    List {
        #[arg(long)]
        sink_id: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        blocked_only: bool,
        #[arg(long)]
        json: bool,
    },
    /// Retry a blocked delivery without changing its immutable report
    Retry {
        id: i64,
        #[arg(long, default_value = "primary")]
        sink_id: String,
    },
    /// Permanently discard a blocked delivery while retaining its audit state
    Discard {
        id: i64,
        #[arg(long, default_value = "primary")]
        sink_id: String,
        #[arg(long)]
        reason: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum NetfactNormalizerCommands {
    /// List immutable definitions and active profile/format bindings
    List,
    /// Show the complete definition, including TextFSM and Rhai source, as JSON
    Show {
        id: String,
        #[arg(long)]
        version: String,
    },
    /// Register a normalizer definition from a JSON package
    Register { file: std::path::PathBuf },
    /// Select an installed normalizer version for a profile and format
    Bind {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        format: String,
        #[arg(long)]
        normalizer_id: String,
        #[arg(long)]
        version: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum NetfactRuleCommands {
    /// List rules and current match, effective and conflict counts
    List {
        #[arg(long)]
        sink_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Save and enable a rule; selectors of different categories are intersected
    Set {
        id: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
        #[arg(long = "group")]
        groups: Vec<String>,
        #[arg(long = "label", alias = "tag")]
        labels: Vec<String>,
        #[arg(long)]
        vendor_regex: Option<String>,
        #[arg(long)]
        model_regex: Option<String>,
        #[arg(long)]
        version_regex: Option<String>,
        #[arg(long)]
        format: String,
        /// Preview matches without saving the rule
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        json: bool,
        /// Reusable timer ID for automatic collection of matching devices
        #[arg(long)]
        timer_id: Option<String>,
    },
    /// Disable future captures from a rule; retain queued reports
    Disable {
        id: String,
        #[arg(long, default_value = "primary")]
        sink_id: String,
    },
}

#[derive(Args, Debug)]
#[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
pub struct ExecCommand {
    #[command(flatten)]
    pub run: ExecArgs,
    #[command(subcommand)]
    pub command: Option<ExecSubcommand>,
}

#[derive(Subcommand, Debug)]
pub enum ExecSubcommand {
    /// Manage saved command templates
    Template {
        #[command(subcommand)]
        command: TemplateCommands,
    },
}

#[derive(Args, Debug)]
#[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
pub struct ShowCommand {
    #[command(flatten)]
    pub run: ShowArgs,
    #[command(subcommand)]
    pub command: Option<ShowSubcommand>,
}

#[derive(Subcommand, Debug)]
pub enum ShowSubcommand {
    /// Manage custom show objects for device profiles
    Object {
        #[command(subcommand)]
        command: ShowObjectCommands,
    },
}

#[derive(Args, Debug)]
#[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
pub struct InteractiveCommand {
    #[command(flatten)]
    pub run: InteractiveArgs,
    #[command(subcommand)]
    pub command: Option<InteractiveSubcommand>,
}

#[derive(Subcommand, Debug)]
pub enum InteractiveSubcommand {
    /// Manage saved interactive command templates
    Template {
        #[command(subcommand)]
        command: InteractiveTemplateCommands,
    },
}

#[derive(Args, Debug)]
pub struct TxWorkflowCommand {
    #[command(flatten)]
    pub run: TxWorkflowArgs,
    #[command(subcommand)]
    pub command: Option<TxWorkflowSubcommand>,
}

#[derive(Subcommand, Debug)]
pub enum TxWorkflowSubcommand {
    #[command(
        about = "Publish a saved workflow for integration previews (allow_submit opts into execution)"
    )]
    Publish {
        name: String,
        #[arg(
            long,
            short = 'f',
            help = "Public description, risk and parameter schema (JSON)"
        )]
        file: PathBuf,
    },
    #[command(about = "Withdraw a workflow from the integration catalog")]
    Unpublish { name: String },
    /// Manage saved transaction workflow JSON templates
    Template {
        #[command(subcommand)]
        command: JsonTemplateCommands,
    },
}

#[derive(Args, Debug)]
pub struct OrchestrateCommand {
    #[command(flatten)]
    pub run: OrchestrateArgs,
    #[command(subcommand)]
    pub command: Option<OrchestrateSubcommand>,
}

#[derive(Subcommand, Debug)]
pub enum OrchestrateSubcommand {
    /// Manage saved orchestration JSON templates
    Template {
        #[command(subcommand)]
        command: JsonTemplateCommands,
    },
}

#[derive(Subcommand, Debug)]
pub enum InteractiveTemplateCommands {
    /// List saved interactive command templates
    List,
    /// Show a saved interactive command template
    Show {
        /// Interactive command template name
        name: String,
    },
    /// Create a new interactive command template
    Create {
        /// Interactive command template name
        name: String,
        /// Path to TOML content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline TOML content
        #[arg(long)]
        content: Option<String>,
    },
    /// Update an existing interactive command template
    Update {
        /// Interactive command template name
        name: String,
        /// Path to TOML content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline TOML content
        #[arg(long)]
        content: Option<String>,
    },
    /// Delete an interactive command template
    Delete {
        /// Interactive command template name
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum TextfsmCommands {
    /// Manage custom TextFSM templates saved in SQLite
    Template {
        #[command(subcommand)]
        command: TextfsmTemplateCommands,
    },
    /// Manage device profile command to TextFSM template mappings
    Mapping {
        #[command(subcommand)]
        command: TextfsmMappingCommands,
    },
}

#[derive(Subcommand, Debug)]
pub enum TextfsmTemplateCommands {
    /// List custom TextFSM templates
    List,
    /// Show a custom TextFSM template
    Show {
        /// TextFSM template name
        name: String,
    },
    /// Create a custom TextFSM template
    Create {
        /// TextFSM template name
        name: String,
        /// Path to TextFSM template content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline TextFSM template content
        #[arg(long)]
        content: Option<String>,
    },
    /// Update a custom TextFSM template
    Update {
        /// TextFSM template name
        name: String,
        /// Path to TextFSM template content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline TextFSM template content
        #[arg(long)]
        content: Option<String>,
    },
    /// Delete a custom TextFSM template and related mappings
    Delete {
        /// TextFSM template name
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum TextfsmMappingCommands {
    /// List custom TextFSM mappings
    List {
        /// Filter by device profile
        #[arg(long)]
        profile: Option<String>,
    },
    /// Bind a device profile command to a custom TextFSM template
    Set {
        /// Device profile name
        #[arg(long)]
        profile: String,
        /// Exact command text after whitespace normalization
        #[arg(long)]
        command: String,
        /// Custom TextFSM template name
        #[arg(long)]
        template: String,
    },
    /// Delete a device profile command mapping
    Delete {
        /// Device profile name
        #[arg(long)]
        profile: String,
        /// Exact command text after whitespace normalization
        #[arg(long)]
        command: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ShowObjectCommands {
    /// List custom show objects
    List {
        /// Filter by device profile
        #[arg(long)]
        profile: Option<String>,
    },
    /// Add or update a custom show object
    Set {
        /// Device profile name
        #[arg(long)]
        profile: String,
        /// Friendly object name, for example route or access-list
        #[arg(long)]
        object: String,
        /// Exact command to execute for this object
        #[arg(long)]
        command: String,
        /// Optional execution mode or candidate modes, for example Enable or Root,User
        #[arg(long, short = 'm')]
        mode: Option<String>,
        /// Optional custom TextFSM template name used to parse this show object
        #[arg(short = 'F', visible_alias = "tfsm", long)]
        textfsm_template: Option<String>,
        /// Optional strong reference to a Profile TextFSM command mapping
        #[arg(long)]
        textfsm_mapping_command: Option<String>,
        /// Disable this custom object without deleting it
        #[arg(long)]
        disabled: bool,
    },
    /// Delete a custom show object
    Delete {
        /// Device profile name
        #[arg(long)]
        profile: String,
        /// Friendly object name
        #[arg(long)]
        object: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum JsonTemplateCommands {
    /// List saved JSON templates
    List,
    /// Show a saved JSON template
    Show {
        /// Template name
        name: String,
    },
    /// Create a new JSON template
    Create {
        /// Template name
        name: String,
        /// Path to JSON content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline JSON content
        #[arg(long)]
        content: Option<String>,
    },
    /// Update an existing JSON template
    Update {
        /// Template name
        name: String,
        /// Path to JSON content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline JSON content
        #[arg(long)]
        content: Option<String>,
    },
    /// Delete a JSON template
    Delete {
        /// Template name
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProfileCommands {
    /// List available device profiles
    List,
    /// Probe a device and show profile autodetect details
    Autodetect {
        #[arg(short, long, action = clap::ArgAction::Count, help = "Increase output detail: -v shows ranked candidates, -vv shows the full debug report")]
        verbose: u8,
    },
    /// Show details of a specific device profile
    Show {
        /// Name of the device profile
        name: String,
    },
    /// Delete a custom profile
    DeleteCustom {
        /// Custom profile name
        name: String,
    },
    /// Copy a built-in profile to a custom profile file
    CopyBuiltin {
        /// Built-in profile name (e.g. cisco, huawei, juniper, linux, fortinet)
        source: String,
        /// Target custom profile name (without .toml)
        name: String,
        /// Overwrite target file if it already exists
        #[arg(long)]
        overwrite: bool,
    },
    /// Diagnose state-machine quality for a device profile
    Diagnose {
        /// Profile name (builtin or custom)
        name: String,
        /// Output diagnostics as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum DeviceCommands {
    /// Test SSH connection without executing commands
    Test,
    /// List saved devices
    List {
        /// Output saved devices as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show a saved device connection
    Show {
        /// Saved device name
        name: String,
        /// Output saved device metadata as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Delete a saved device connection
    Delete {
        /// Saved device name
        name: String,
    },
    /// Add or update a saved device connection directly from CLI options
    Add {
        /// Saved device name
        name: String,
    },
    /// Import saved devices from CSV or Excel
    Import {
        /// Path to .csv, .xlsx, .xls, .xlsm, or .xlsb file
        file: PathBuf,
        /// Output import summary as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Discover SSH devices or inspect the latest discovery run
    Discover(Box<DeviceDiscoverArgs>),
}

#[derive(Args, Debug)]
#[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
pub struct DeviceDiscoverArgs {
    #[command(subcommand)]
    pub command: Option<DeviceDiscoveryCommands>,

    #[command(flatten)]
    pub scan: DeviceDiscoveryArgs,
}

#[derive(Args, Debug)]
pub struct DeviceDiscoveryArgs {
    /// IP, CIDR, or range targets, for example 192.168.1.0/24 or 192.168.2.10-30
    #[arg(required = true)]
    pub targets: Vec<String>,

    /// SSH ports to scan
    #[arg(
        short = 'p',
        long = "port",
        value_delimiter = ',',
        default_value = "22"
    )]
    pub ports: Vec<u16>,

    /// Credential name or id to try; repeat up to three times (overrides --credential)
    #[arg(visible_alias = "probe-cred", long = "probe-credential")]
    pub probe_credentials: Vec<String>,

    /// Maximum concurrent TCP probes
    #[arg(short = 'N', visible_alias = "parallel", long, default_value_t = 32)]
    pub concurrency: usize,

    /// TCP and SSH identification timeout in milliseconds
    #[arg(visible_alias = "tcp-timeout", long, default_value_t = 1_000)]
    pub tcp_timeout_ms: u64,

    /// Per-credential device identification timeout in seconds
    #[arg(visible_alias = "probe-timeout", long, default_value_t = 15)]
    pub probe_timeout_secs: u64,

    /// Results to print
    #[arg(long, value_enum, default_value_t = DiscoveryStatusFilter::Identified)]
    pub status: DiscoveryStatusFilter,

    /// Output the persisted run and filtered results as JSON
    #[arg(short = 'j', long)]
    pub json: bool,

    /// Print results without opening the interactive terminal interface
    #[arg(long)]
    pub no_tui: bool,

    /// Save every newly identified device as a connection after scanning
    #[arg(long)]
    pub auto_save: bool,
}

#[derive(Subcommand, Debug)]
pub enum DeviceDiscoveryCommands {
    /// List devices from the latest discovery run
    List(DeviceDiscoveryListArgs),
    /// Save identified devices from the latest discovery run as connections
    Save(DeviceDiscoverySaveArgs),
}

#[derive(Args, Debug)]
pub struct DeviceDiscoveryListArgs {
    #[command(flatten)]
    pub filters: DeviceDiscoveryFilterArgs,

    /// Output the latest run and filtered results as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DeviceDiscoverySaveArgs {
    /// Endpoint selectors (host or host:port); omit to save every matching device
    pub endpoints: Vec<String>,

    /// Filter detected device profiles; accepts comma-separated values
    #[arg(long = "profile", value_delimiter = ',')]
    pub profiles: Vec<String>,

    /// Filter SSH ports; accepts comma-separated values
    #[arg(short = 'p', long = "port", value_delimiter = ',')]
    pub ports: Vec<u16>,

    /// Search host, port, profile, model, version, device name, or error
    #[arg(long)]
    pub search: Option<String>,

    /// Saved device name override; requires exactly one matched device
    #[arg(long = "device-name", value_name = "NAME")]
    pub connection_name: Option<String>,

    /// Replace an existing saved device with the selected device name
    #[arg(long)]
    pub overwrite: bool,

    /// Output the save report as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DeviceDiscoveryFilterArgs {
    /// Result status to include
    #[arg(long, value_enum, default_value_t = DiscoveryStatusFilter::Identified)]
    pub status: DiscoveryStatusFilter,

    /// Filter detected device profiles; accepts comma-separated values
    #[arg(long = "profile", value_delimiter = ',')]
    pub profiles: Vec<String>,

    /// Filter SSH ports; accepts comma-separated values
    #[arg(short = 'p', long = "port", value_delimiter = ',')]
    pub ports: Vec<u16>,

    /// Search host, port, profile, model, version, device name, or error
    #[arg(long)]
    pub search: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum DiscoveryStatusFilter {
    All,
    #[default]
    Identified,
    Existing,
    Imported,
    Reachable,
    Failed,
    NotSsh,
    ProbeFailed,
    Unreachable,
    Cancelled,
}

#[derive(Subcommand, Debug)]
pub enum CredentialCommands {
    /// List device credentials without exposing secret values
    List {
        /// Output credentials as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show one device credential by name or id
    #[command(visible_alias = "get")]
    Show {
        /// Credential name or stable id
        selector: String,
        /// Output credential metadata as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Add a device credential
    #[command(visible_alias = "create")]
    Add {
        /// Unique credential name
        name: String,
        /// SSH login username; prompted when omitted
        #[arg(long, short = 'u', visible_alias = "user")]
        login_username: Option<String>,
        /// SSH authentication method
        #[arg(long, default_value = "password")]
        auth_type: DeviceAuthType,
        /// SSH login password; securely prompted when password auth is selected and omitted
        #[arg(long)]
        login_secret: Option<String>,
        /// Read an inline private key from this local file and store its contents encrypted
        #[arg(long, value_name = "PATH")]
        private_key: Option<PathBuf>,
        /// Private key path to load at connection time
        #[arg(long, value_name = "PATH")]
        private_key_file: Option<PathBuf>,
        /// Optional private-key passphrase
        #[arg(long)]
        passphrase: Option<String>,
        /// Optional Enable/Secret value
        #[arg(long)]
        enable_secret: Option<String>,
        /// Enable the device Enable stage; a missing secret submits an empty Enter
        #[arg(long)]
        enable: bool,
        /// Output the created credential metadata as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Update a device credential by name or id
    Update {
        /// Credential name or stable id
        selector: String,
        /// New unique credential name
        #[arg(long)]
        name: Option<String>,
        /// New SSH login username
        #[arg(long, short = 'u', visible_alias = "user")]
        login_username: Option<String>,
        /// Change the SSH authentication method
        #[arg(long)]
        auth_type: Option<DeviceAuthType>,
        /// New SSH login secret; omitted values preserve the current secret
        #[arg(long)]
        login_secret: Option<String>,
        /// Replace the stored inline private key with contents read from this local file
        #[arg(long, value_name = "PATH")]
        private_key: Option<PathBuf>,
        /// Set the private key path loaded at connection time
        #[arg(long, value_name = "PATH")]
        private_key_file: Option<PathBuf>,
        /// Set or replace the private-key passphrase
        #[arg(long)]
        passphrase: Option<String>,
        /// Set the optional Enable/Secret value; omitting it clears the current value
        #[arg(long)]
        enable_secret: Option<String>,
        /// Enable the device Enable stage; a missing secret submits an empty Enter
        #[arg(long, conflicts_with = "disable_enable")]
        enable: bool,
        /// Disable the device Enable stage and remove its stored secret
        #[arg(long = "disable-enable", conflicts_with = "enable")]
        disable_enable: bool,
        /// Output the updated credential metadata as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Import device credentials from CSV or Excel using name-based upsert
    Import {
        /// Path to .csv, .xlsx, .xls, .xlsm, or .xlsb file
        file: PathBuf,
        /// Output import summary as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Delete a device credential by name or id
    #[command(visible_alias = "remove")]
    Delete {
        /// Credential name or stable id
        selector: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum InventoryCommands {
    #[command(about = "Assign a new instance ID and epoch to an independent database copy")]
    ResetInstance,
    #[command(about = "Invalidate inventory baselines after restoring a database")]
    RotateEpoch,
    /// Manage inventory groups
    #[command(subcommand)]
    Group(InventoryGroupCommands),
}

#[derive(Subcommand, Debug)]
pub enum InventoryGroupCommands {
    /// List inventory groups
    List {
        /// Output as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show an inventory group
    Show {
        /// Inventory group name
        name: String,
        /// Output as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Create or update an inventory group from JSON
    Upsert {
        /// Inventory group name
        name: String,
        /// Path to JSON content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline JSON content
        #[arg(long)]
        content: Option<String>,
    },
    /// Delete an inventory group
    Delete {
        /// Inventory group name
        name: String,
    },
}

#[derive(Args, Debug)]
pub struct SessionArgs {
    #[command(subcommand)]
    pub command: Option<SessionCommands>,
}

#[derive(Subcommand, Debug)]
pub enum SessionCommands {
    /// List session records, newest first
    List {
        /// Optional saved device name to filter by
        #[arg(value_name = "DEVICE")]
        connection: Option<String>,
        /// Maximum number of records
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Output records as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show a session record; defaults to the most recent record
    Show {
        /// Session record ID
        id: Option<String>,
        /// Output metadata and events as JSON
        #[arg(short = 'j', long)]
        json: bool,
        /// Output the original JSONL recording
        #[arg(long, conflicts_with = "json")]
        raw: bool,
    },
    /// Delete a session record
    Delete {
        /// Session record ID
        id: String,
    },
    /// Replay or inspect a database record or JSONL recording file
    Replay(SessionReplayArgs),
}

#[derive(Args, Debug)]
pub struct SessionReplayArgs {
    /// Optional JSONL recording file; defaults to a database record
    #[arg(
        value_name = "RECORD_FILE",
        conflicts_with_all = ["id", "connection"]
    )]
    pub record_file: Option<PathBuf>,

    /// Database session record ID; defaults to the most recent record
    #[arg(long)]
    pub id: Option<String>,

    /// Command to replay once (matched against recorded command output events)
    #[arg(long)]
    pub command: Option<String>,

    /// Optional mode constraint for replay command (e.g. Enable, Config)
    #[arg(long, requires = "command")]
    pub mode: Option<String>,

    /// List recorded command output entries
    #[arg(long)]
    pub list: bool,
}

#[derive(Subcommand, Debug)]
pub enum BlacklistCommands {
    /// List blocked command patterns
    List,
    /// Add a blocked command pattern
    Add {
        /// Pattern to block. Supports '*' wildcard.
        pattern: String,
    },
    /// Delete a blocked command pattern
    Delete {
        /// Pattern to remove. Supports '*' wildcard.
        pattern: String,
    },
    /// Check whether a command would be blocked
    Check {
        /// Command text to evaluate against the blacklist
        command: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum TemplateCommands {
    /// List templates in storage
    List,
    /// Show template content
    Show {
        /// Template name
        name: String,
    },
    /// Create a new template
    Create {
        /// Template name
        name: String,
        /// Path to template content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline template content
        #[arg(long)]
        content: Option<String>,
    },
    /// Update an existing template
    Update {
        /// Template name
        name: String,
        /// Path to template content file
        #[arg(short = 'f', long)]
        file: Option<PathBuf>,
        /// Inline template content
        #[arg(long)]
        content: Option<String>,
    },
    /// Delete template file
    Delete {
        /// Template name
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum BackupCommands {
    /// Create a full backup archive of ~/.rauto data
    Create {
        /// Output archive path (.tar.gz). Defaults to ~/.rauto/backups/rauto-backup-<ts>.tar.gz
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
    },
    /// Restore data from backup archive (.tar.gz)
    Restore {
        /// Backup archive path
        archive: PathBuf,
        /// Replace existing ~/.rauto data before restore
        #[arg(long)]
        replace: bool,
    },
    /// List existing backup archives
    List,
}

#[derive(Args, Debug)]
pub struct ConfigCmd {
    #[command(subcommand)]
    pub command: ConfigCommands,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
    /// Fetch device configuration text with hashes for drift detection
    Fetch(ConfigFetchArgs),

    /// Manage per-profile config fetch command mappings
    #[command(subcommand)]
    Command(ConfigCommandCommands),

    /// Manage volatile-line patterns used for normalized drift hashing
    #[command(subcommand)]
    Volatile(ConfigVolatileCommands),

    /// Inspect and manage collected device configuration history
    #[command(subcommand)]
    History(ConfigHistoryCommands),
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum ConfigHistorySortOrder {
    Asc,
    #[default]
    Desc,
}

#[derive(Subcommand, Debug)]
pub enum ConfigHistoryCommands {
    /// List devices that have collected configuration history
    Devices {
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// List configuration collection records
    List {
        /// Filter by saved or historical device name
        #[arg(long = "device", short = 'd', value_name = "DEVICE")]
        connection: Option<String>,
        /// Filter by configuration kind
        #[arg(short = 'k', long)]
        kind: Option<String>,
        /// Include records fetched at or after this RFC 3339 timestamp
        #[arg(long)]
        from: Option<String>,
        /// Include records fetched at or before this RFC 3339 timestamp
        #[arg(long)]
        to: Option<String>,
        /// Sort by collection time
        #[arg(long, value_enum, default_value_t)]
        sort: ConfigHistorySortOrder,
        /// Maximum records to return
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show one collected configuration
    Show {
        /// Configuration snapshot ID
        id: String,
        /// Write raw configuration content to a file
        #[arg(short = 'o', long, value_name = "FILE", conflicts_with = "json")]
        output: Option<PathBuf>,
        /// Print machine-readable JSON including raw content
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Delete one configuration collection record
    Delete {
        /// Configuration snapshot ID
        id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ScheduleCommands {
    /// List persisted schedules
    List {
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Show one schedule by ID or exact name
    Show {
        selector: String,
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Create a schedule from a JSON definition
    Create(ScheduleDefinitionArgs),
    /// Replace a schedule definition by ID or exact name
    Update {
        selector: String,
        #[command(flatten)]
        definition: ScheduleDefinitionArgs,
    },
    /// Delete a schedule by ID or exact name
    Delete { selector: String },
    /// Enable a schedule by ID or exact name
    Enable {
        selector: String,
        /// Print the updated schedule as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Disable a schedule by ID or exact name
    Disable {
        selector: String,
        /// Print the updated schedule as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Queue a schedule for immediate execution by a running Web scheduler
    Run {
        selector: String,
        /// Print the queued run as JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// List recent runs for a schedule
    Runs {
        selector: String,
        /// Maximum runs to return
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Preview upcoming cron occurrences
    Preview {
        /// Five-field cron expression
        cron_expression: String,
        /// IANA timezone name
        #[arg(long, default_value = "Asia/Shanghai")]
        timezone: String,
        /// Number of upcoming occurrences
        #[arg(long, default_value_t = 5)]
        count: usize,
        /// Print machine-readable JSON
        #[arg(short = 'j', long)]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct ScheduleDefinitionArgs {
    /// Read the schedule definition from a JSON file
    #[arg(
        short = 'f',
        long,
        value_name = "FILE",
        required_unless_present = "content",
        conflicts_with = "content"
    )]
    pub file: Option<PathBuf>,
    /// Read the schedule definition from inline JSON
    #[arg(
        long,
        value_name = "JSON",
        required_unless_present = "file",
        conflicts_with = "file"
    )]
    pub content: Option<String>,
    /// Print the created or updated schedule as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ConfigFetchArgs {
    /// Config kind to fetch (for example running, startup)
    #[arg(short = 'k', long, default_value = "running")]
    pub kind: String,

    /// Saved device name to fetch from. Repeat to target multiple devices.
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

    /// Maximum concurrent device connections for multi-target fetch (default 4)
    #[arg(short = 'N', visible_alias = "parallel", long, value_name = "N")]
    pub max_parallel: Option<usize>,

    /// Write each fetched config to this directory instead of stdout
    #[arg(short = 'O', visible_alias = "out-dir", long, value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    /// Write a single fetched config to this exact file instead of stdout
    #[arg(
        long,
        short = 'o',
        value_name = "FILE",
        conflicts_with_all = ["output_dir", "targets", "groups", "labels"]
    )]
    pub output: Option<PathBuf>,

    /// Print/store the normalized content (volatile lines removed) instead of the raw text
    #[arg(long)]
    pub normalized: bool,

    /// Session recording level
    #[arg(long, short = 'l', value_enum, default_value_t = RecordLevelOpt::KeyEventsOnly)]
    pub record_level: RecordLevelOpt,
}

#[derive(Subcommand, Debug)]
pub enum ConfigVolatileCommands {
    /// List volatile-line patterns (builtin merged with custom additions)
    List {
        /// Only show patterns for this device profile
        #[arg(long)]
        profile: Option<String>,
    },
    /// Add a custom volatile-line pattern for a profile (validated as regex)
    Add {
        /// Device profile name (for example cisco_ios)
        profile: String,
        /// Line regex, for example '^! Last modified .*'
        pattern: String,
    },
    /// Remove a custom volatile-line pattern
    Remove {
        /// Device profile name
        profile: String,
        /// Exact pattern text previously added
        pattern: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommandCommands {
    /// List config fetch commands (builtin merged with custom overrides)
    List {
        /// Only show commands for this device profile
        #[arg(long)]
        profile: Option<String>,
    },
    /// Create or update a custom config fetch command for a profile
    Set {
        /// Device profile name (for example cisco_ios)
        profile: String,
        /// Config kind (for example running, startup)
        kind: String,
        /// Device command used to fetch this config kind
        command: String,
        /// Execution mode override or candidate modes, for example Enable or Root,User
        #[arg(long)]
        mode: Option<String>,
    },
    /// Remove a custom config fetch command override
    Unset {
        /// Device profile name
        profile: String,
        /// Config kind
        kind: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{
        Cli, Commands, CredentialCommands, DeviceAuthType, DeviceCommands, DiscoveryStatusFilter,
        SessionCommands,
    };
    use clap::Parser;
    use std::path::PathBuf;

    #[test]
    fn enabled_services_match_the_compiled_features() {
        for (name, enabled) in [
            ("serve", cfg!(feature = "server")),
            ("web", cfg!(feature = "web")),
            ("agent", cfg!(feature = "agent")),
        ] {
            let parsed = Cli::try_parse_from(["rauto", name]);
            assert_eq!(parsed.is_ok(), enabled, "{name}");
            if let Ok(cli) = parsed {
                assert!(cli.command.is_service());
            }
        }
    }

    #[test]
    fn show_owns_object_management_and_preserves_query_options() {
        for args in [
            vec!["rauto", "show", "object", "list"],
            vec!["rauto", "show", "object", "list", "--profile", "linux"],
            vec![
                "rauto",
                "show",
                "object",
                "set",
                "--profile",
                "linux",
                "--object",
                "inspect",
                "--command",
                "id",
                "--mode",
                "Root,User",
                "--disabled",
            ],
            vec![
                "rauto",
                "show",
                "object",
                "delete",
                "--profile",
                "linux",
                "--object",
                "inspect",
            ],
        ] {
            let cli = Cli::try_parse_from(&args).expect("show object management should parse");
            let Commands::Show(show) = cli.command else {
                panic!("expected show");
            };
            assert!(
                matches!(show.command, Some(super::ShowSubcommand::Object { .. })),
                "{args:?}"
            );
            assert!(show.run.object.is_none());
        }

        let cli = Cli::try_parse_from([
            "rauto",
            "show",
            "interfaces",
            "--device",
            "edge",
            "--no-parse",
            "--print-command",
        ])
        .expect("show execution should still parse");
        let Commands::Show(show) = cli.command else {
            panic!("expected show");
        };
        assert!(show.command.is_none());
        assert_eq!(show.run.object.as_deref(), Some("interfaces"));
        assert!(show.run.no_parse);
        assert!(show.run.print_command);
        assert_eq!(cli.global_opts.connection.as_deref(), Some("edge"));

        let cli = Cli::try_parse_from(["rauto", "show", "--list", "--device-profile", "linux"])
            .expect("show catalog listing should still parse");
        let Commands::Show(show) = cli.command else {
            panic!("expected show");
        };
        assert!(show.command.is_none());
        assert!(show.run.list);
        assert_eq!(cli.global_opts.device_profile.as_deref(), Some("linux"));

        let cli = Cli::try_parse_from(["rauto", "show", "--", "object"])
            .expect("a show object matching the subcommand name can be escaped");
        let Commands::Show(show) = cli.command else {
            panic!("expected show");
        };
        assert!(show.command.is_none());
        assert_eq!(show.run.object.as_deref(), Some("object"));
    }

    #[test]
    fn interactive_owns_template_management_and_preserves_execution_sources() {
        for args in [
            vec!["rauto", "interactive", "template", "list"],
            vec!["rauto", "interactive", "template", "show", "inspect"],
            vec![
                "rauto",
                "interactive",
                "template",
                "create",
                "inspect",
                "--content",
                "command = \"id\"",
            ],
            vec![
                "rauto",
                "interactive",
                "template",
                "update",
                "inspect",
                "--file",
                "inspect.toml",
            ],
            vec!["rauto", "interactive", "template", "delete", "inspect"],
        ] {
            let cli =
                Cli::try_parse_from(&args).expect("interactive template management should parse");
            let Commands::Interactive(interactive) = cli.command else {
                panic!("expected interactive");
            };
            assert!(
                matches!(
                    interactive.command,
                    Some(super::InteractiveSubcommand::Template { .. })
                ),
                "{args:?}"
            );
            assert!(interactive.run.template.is_none());
            assert!(interactive.run.file.is_none());
        }

        let cli = Cli::try_parse_from([
            "rauto",
            "-d",
            "edge",
            "interactive",
            "--template",
            "builtin:cisco_like_copy",
            "--vars-json",
            "{}",
            "--parse-textfsm",
        ])
        .expect("saved and built-in template execution should parse");
        let Commands::Interactive(interactive) = cli.command else {
            panic!("expected interactive");
        };
        assert!(interactive.command.is_none());
        assert_eq!(
            interactive.run.template.as_deref(),
            Some("builtin:cisco_like_copy")
        );
        assert_eq!(interactive.run.vars_json.as_deref(), Some("{}"));
        assert!(interactive.run.parse_textfsm);
        assert_eq!(cli.global_opts.connection.as_deref(), Some("edge"));

        let cli = Cli::try_parse_from([
            "rauto",
            "interactive",
            "--file",
            "inspect.toml",
            "--vars",
            "vars.json",
            "--target",
            "edge",
            "--record-level",
            "full",
        ])
        .expect("ad-hoc template execution should parse");
        let Commands::Interactive(interactive) = cli.command else {
            panic!("expected interactive");
        };
        assert!(interactive.command.is_none());
        assert_eq!(interactive.run.file, Some(PathBuf::from("inspect.toml")));
        assert_eq!(interactive.run.vars, Some(PathBuf::from("vars.json")));
        assert_eq!(interactive.run.targets, vec!["edge".to_owned()]);
        assert!(matches!(
            interactive.run.record_level,
            super::RecordLevelOpt::Full
        ));
    }

    #[test]
    fn exec_executes_saved_templates_and_owns_template_management() {
        let cli = Cli::try_parse_from([
            "rauto",
            "exec",
            "-t",
            "inspect",
            "--vars",
            "vars.json",
            "--dry-run",
            "--textfsm-template",
            "first.textfsm",
            "--textfsm-template",
            "second.textfsm",
        ])
        .expect("template execution should parse under exec");
        let Commands::Exec(exec) = cli.command else {
            panic!("expected exec");
        };
        assert!(exec.command.is_none());
        assert!(exec.run.command.is_none());
        assert_eq!(exec.run.template.as_deref(), Some("inspect"));
        assert_eq!(exec.run.vars, Some(PathBuf::from("vars.json")));
        assert!(exec.run.dry_run);
        assert_eq!(
            exec.run.textfsm_template,
            vec![
                PathBuf::from("first.textfsm"),
                PathBuf::from("second.textfsm")
            ]
        );

        for args in [
            vec!["rauto", "exec", "template", "list"],
            vec!["rauto", "exec", "template", "show", "inspect"],
            vec![
                "rauto",
                "exec",
                "template",
                "create",
                "inspect",
                "--content",
                "show version",
            ],
            vec![
                "rauto",
                "exec",
                "template",
                "update",
                "inspect",
                "--file",
                "inspect.j2",
            ],
            vec!["rauto", "exec", "template", "delete", "inspect"],
        ] {
            let cli = Cli::try_parse_from(&args)
                .expect("management should not require an execution command");
            let Commands::Exec(exec) = cli.command else {
                panic!("expected exec");
            };
            assert!(
                matches!(exec.command, Some(super::ExecSubcommand::Template { .. })),
                "{args:?}"
            );
        }

        let cli = Cli::try_parse_from(["rauto", "exec", "--", "template"])
            .expect("a raw command matching the subcommand name can be escaped");
        let Commands::Exec(exec) = cli.command else {
            panic!("expected exec");
        };
        assert_eq!(exec.run.command.as_deref(), Some("template"));
        assert!(exec.command.is_none());
    }

    #[test]
    fn exec_rejects_mixed_execution_sources_and_unused_template_options() {
        for args in [
            vec!["rauto", "exec"],
            vec!["rauto", "exec", "id", "--template", "inspect"],
            vec!["rauto", "exec", "id", "--vars", "vars.json"],
            vec!["rauto", "exec", "id", "--dry-run"],
            vec!["rauto", "exec", "--vars", "vars.json"],
            vec!["rauto", "exec", "--dry-run"],
            vec!["rauto", "exec", "--template", "inspect", "--mode", "User"],
            vec!["rauto", "exec", "--template", "inspect", "--target", "edge"],
            vec![
                "rauto",
                "exec",
                "--template",
                "inspect",
                "--group",
                "access",
            ],
            vec![
                "rauto",
                "exec",
                "--template",
                "inspect",
                "--label",
                "access",
            ],
            vec![
                "rauto",
                "exec",
                "--template",
                "inspect",
                "--max-parallel",
                "2",
            ],
            vec![
                "rauto",
                "exec",
                "id",
                "--textfsm-template",
                "one",
                "--textfsm-template",
                "two",
            ],
            vec!["rauto", "exec", "--parse-textfsm", "template", "list"],
            vec!["rauto", "template", "inspect"],
            vec!["rauto", "templates", "list"],
        ] {
            let result = Cli::try_parse_from(&args);
            assert!(
                result.is_err(),
                "invalid invocation must fail: {args:?}: {result:?}"
            );
        }
    }

    #[test]
    fn textfsm_commands_infer_platform_and_reject_removed_override() {
        for mut args in [
            vec!["rauto", "show", "version"],
            vec!["rauto", "exec", "version", "--parse-textfsm"],
            vec!["rauto", "exec", "--template", "version", "--parse-textfsm"],
            vec![
                "rauto",
                "interactive",
                "--template",
                "version",
                "--parse-textfsm",
            ],
        ] {
            Cli::try_parse_from(&args).expect("automatic platform selection should parse");
            args.extend(["--textfsm-platform", "cisco_ios"]);
            let error = Cli::try_parse_from(&args).expect_err("platform override was removed");
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
    }

    #[test]
    fn credential_flag_is_accepted() {
        let cli = Cli::try_parse_from([
            "rauto",
            "exec",
            "show version",
            "--host",
            "192.0.2.10",
            "--credential",
            "network-admin",
        ])
        .expect("--credential should be accepted");

        assert_eq!(cli.global_opts.credential.as_deref(), Some("network-admin"));
    }

    #[test]
    fn device_read_commands_accept_json_output() {
        let list = Cli::try_parse_from(["rauto", "device", "list", "--json"])
            .expect("device list --json should parse");
        assert!(matches!(
            list.command,
            Commands::Device(DeviceCommands::List { json: true })
        ));

        let show = Cli::try_parse_from(["rauto", "device", "show", "edge-01", "--json"])
            .expect("device show --json should parse");
        assert!(matches!(
            show.command,
            Commands::Device(DeviceCommands::Show { name, json: true }) if name == "edge-01"
        ));
    }

    #[test]
    fn device_discovery_defaults_parse() {
        let cli = Cli::try_parse_from([
            "rauto",
            "device",
            "discover",
            "192.168.60.0/24",
            "--credential",
            "network-admin",
        ])
        .expect("device discovery should parse");

        let Commands::Device(DeviceCommands::Discover(args)) = cli.command else {
            panic!("expected device discovery command");
        };
        assert_eq!(cli.global_opts.credential.as_deref(), Some("network-admin"));
        assert!(args.command.is_none());
        assert_eq!(args.scan.targets, vec!["192.168.60.0/24".to_string()]);
        assert_eq!(args.scan.ports, vec![22]);
        assert!(args.scan.probe_credentials.is_empty());
        assert_eq!(args.scan.concurrency, 32);
        assert_eq!(args.scan.tcp_timeout_ms, 1_000);
        assert_eq!(args.scan.probe_timeout_secs, 15);
        assert_eq!(args.scan.status, DiscoveryStatusFilter::Identified);
        assert!(!args.scan.json);
        assert!(!args.scan.no_tui);
        assert!(!args.scan.auto_save);
    }

    #[test]
    fn device_discovery_accepts_multiple_probe_options() {
        let cli = Cli::try_parse_from([
            "rauto",
            "device",
            "discover",
            "192.168.60.10-30",
            "192.168.61.5",
            "--probe-credential",
            "primary",
            "--probe-credential",
            "fallback",
            "--port",
            "22,2222",
            "--status",
            "existing",
            "--json",
            "--no-tui",
            "--auto-save",
        ])
        .expect("device discovery probe options should parse");

        let Commands::Device(DeviceCommands::Discover(args)) = cli.command else {
            panic!("expected device discovery command");
        };
        assert!(args.command.is_none());
        assert_eq!(
            args.scan.targets,
            vec!["192.168.60.10-30".to_string(), "192.168.61.5".to_string()]
        );
        assert_eq!(args.scan.ports, vec![22, 2222]);
        assert_eq!(
            args.scan.probe_credentials,
            vec!["primary".to_string(), "fallback".to_string()]
        );
        assert_eq!(args.scan.status, DiscoveryStatusFilter::Existing);
        assert!(args.scan.json);
        assert!(args.scan.no_tui);
        assert!(args.scan.auto_save);
    }

    #[test]
    fn latest_discovery_list_and_save_options_parse() {
        let default_list = Cli::try_parse_from(["rauto", "device", "discover", "list"])
            .expect("latest discovery list defaults should parse");
        let Commands::Device(DeviceCommands::Discover(args)) = default_list.command else {
            panic!("expected latest discovery list command");
        };
        let Some(super::DeviceDiscoveryCommands::List(args)) = args.command else {
            panic!("expected latest discovery list subcommand");
        };
        assert_eq!(args.filters.status, DiscoveryStatusFilter::Identified);

        let list = Cli::try_parse_from([
            "rauto",
            "device",
            "discover",
            "list",
            "--status",
            "existing",
            "--profile",
            "fortinet,linux",
            "--port",
            "22,2222",
            "--search",
            "branch",
            "--json",
        ])
        .expect("latest discovery list should parse");
        let Commands::Device(DeviceCommands::Discover(args)) = list.command else {
            panic!("expected latest discovery list command");
        };
        let Some(super::DeviceDiscoveryCommands::List(args)) = args.command else {
            panic!("expected latest discovery list subcommand");
        };
        assert_eq!(args.filters.status, DiscoveryStatusFilter::Existing);
        assert_eq!(args.filters.profiles, vec!["fortinet", "linux"]);
        assert_eq!(args.filters.ports, vec![22, 2222]);
        assert_eq!(args.filters.search.as_deref(), Some("branch"));
        assert!(args.json);

        let save = Cli::try_parse_from([
            "rauto",
            "device",
            "discover",
            "save",
            "192.168.60.98:22",
            "--profile",
            "fortinet",
            "--device-name",
            "branch-fw",
            "--overwrite",
            "--json",
        ])
        .expect("latest discovery save should parse");
        let Commands::Device(DeviceCommands::Discover(args)) = save.command else {
            panic!("expected latest discovery save command");
        };
        let Some(super::DeviceDiscoveryCommands::Save(args)) = args.command else {
            panic!("expected latest discovery save subcommand");
        };
        assert_eq!(args.endpoints, vec!["192.168.60.98:22"]);
        assert_eq!(args.profiles, vec!["fortinet"]);
        assert_eq!(args.connection_name.as_deref(), Some("branch-fw"));
        assert!(args.overwrite);
        assert!(args.json);
    }

    #[test]
    fn legacy_connection_authentication_flags_are_rejected() {
        for flag in [
            "--username",
            "--password",
            "--enable-password",
            "--save-password",
        ] {
            let mut args = vec!["rauto", "exec", "show version", flag];
            if flag != "--save-password" {
                args.push("legacy-value");
            }
            let error = Cli::try_parse_from(args)
                .expect_err("legacy authentication flags must not be accepted");
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
    }

    #[test]
    fn credential_crud_commands_are_accepted() {
        let add = Cli::try_parse_from([
            "rauto",
            "credential",
            "add",
            "network-admin",
            "--login-username",
            "admin",
            "--login-secret",
            "login-secret",
            "--enable-secret",
            "enable-secret",
            "--json",
        ])
        .expect("credential add should parse");
        let Commands::Credential(CredentialCommands::Add {
            name,
            login_username,
            login_secret,
            enable_secret,
            json,
            ..
        }) = add.command
        else {
            panic!("expected credential add command");
        };
        assert_eq!(name, "network-admin");
        assert_eq!(login_username.as_deref(), Some("admin"));
        assert_eq!(login_secret.as_deref(), Some("login-secret"));
        assert_eq!(enable_secret.as_deref(), Some("enable-secret"));
        assert!(json);

        let private_key = Cli::try_parse_from([
            "rauto",
            "credential",
            "add",
            "linux-key",
            "--login-username",
            "root",
            "--auth-type",
            "private-key",
            "--private-key",
            "/run/secrets/id_ed25519",
            "--passphrase",
            "key-passphrase",
        ])
        .expect("private-key credential add should parse");
        assert!(matches!(
            private_key.command,
            Commands::Credential(CredentialCommands::Add {
                auth_type: DeviceAuthType::PrivateKey,
                private_key: Some(_),
                passphrase: Some(_),
                ..
            })
        ));

        let update = Cli::try_parse_from([
            "rauto",
            "credential",
            "update",
            "network-admin",
            "--name",
            "network-ops",
            "--enable",
        ])
        .expect("credential update should parse");
        assert!(matches!(
            update.command,
            Commands::Credential(CredentialCommands::Update {
                selector,
                name,
                enable: true,
                ..
            }) if selector == "network-admin" && name.as_deref() == Some("network-ops")
        ));

        let removed_flag = Cli::try_parse_from([
            "rauto",
            "credential",
            "update",
            "network-ops",
            "--enable-empty-enter",
        ])
        .expect_err("the old empty-Enter flag must be rejected");
        assert_eq!(removed_flag.kind(), clap::error::ErrorKind::UnknownArgument);

        for args in [
            vec!["rauto", "credential", "list", "--json"],
            vec!["rauto", "credential", "show", "network-ops", "--json"],
            vec!["rauto", "credential", "import", "credentials.csv", "--json"],
            vec!["rauto", "credential", "delete", "network-ops"],
        ] {
            Cli::try_parse_from(args).expect("credential read/delete command should parse");
        }
    }

    #[test]
    fn session_commands_unify_recent_history_and_replay() {
        let recent = Cli::try_parse_from(["rauto", "session"])
            .expect("session should default to the most recent record");
        assert!(matches!(
            recent.command,
            Commands::Session(super::SessionArgs { command: None })
        ));

        let list = Cli::try_parse_from([
            "rauto", "session", "list", "edge92", "--limit", "10", "--json",
        ])
        .expect("session list should parse");
        assert!(matches!(
            list.command,
            Commands::Session(super::SessionArgs {
                command: Some(SessionCommands::List {
                    connection: Some(connection),
                    limit: 10,
                    json: true,
                }),
            }) if connection == "edge92"
        ));

        for args in [
            vec!["rauto", "session", "show"],
            vec!["rauto", "session", "show", "record-id", "--raw"],
            vec!["rauto", "session", "delete", "record-id"],
            vec!["rauto", "session", "replay", "record.jsonl", "--list"],
            vec!["rauto", "session", "replay", "--id", "record-id", "--list"],
            vec!["rauto", "session", "replay", "--device", "edge92"],
        ] {
            Cli::try_parse_from(args).expect("unified session command should parse");
        }

        for args in [
            vec![
                "rauto",
                "session",
                "replay",
                "record.jsonl",
                "--device",
                "edge92",
            ],
            vec!["rauto", "session", "replay", "--mode", "Enable"],
        ] {
            Cli::try_parse_from(args).expect_err("ambiguous replay source must be rejected");
        }
    }

    #[test]
    fn removed_history_and_replay_commands_are_rejected() {
        for args in [
            vec!["rauto", "history", "list", "edge92"],
            vec!["rauto", "replay", "record.jsonl", "--list"],
        ] {
            let error =
                Cli::try_parse_from(args).expect_err("old session commands must be removed");
            assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        }
    }

    #[test]
    fn config_fetch_and_command_mapping_parse() {
        let cli = Cli::try_parse_from([
            "rauto",
            "config",
            "fetch",
            "--kind",
            "startup",
            "--target",
            "edge-1",
            "--group",
            "access",
            "--output-dir",
            "./backups",
            "--normalized",
            "--max-parallel",
            "6",
        ])
        .expect("config fetch with selectors should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        let super::ConfigCommands::Fetch(args) = cmd.command else {
            panic!("expected config fetch");
        };
        assert_eq!(args.kind, "startup");
        assert_eq!(args.targets, vec!["edge-1".to_string()]);
        assert_eq!(args.groups, vec!["access".to_string()]);
        assert!(args.normalized);
        assert_eq!(args.max_parallel, Some(6));
        assert!(args.output_dir.is_some());
        assert!(args.output.is_none());

        let cli = Cli::try_parse_from(["rauto", "config", "fetch", "--output", "./running.cfg"])
            .expect("single-target config fetch output file should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        let super::ConfigCommands::Fetch(args) = cmd.command else {
            panic!("expected config fetch");
        };
        assert_eq!(args.output, Some(PathBuf::from("./running.cfg")));

        let error = Cli::try_parse_from([
            "rauto",
            "config",
            "fetch",
            "--output",
            "./running.cfg",
            "--output-dir",
            "./configs",
        ])
        .expect_err("exact output file and output directory must conflict");
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);

        let cli = Cli::try_parse_from([
            "rauto",
            "config",
            "command",
            "set",
            "cisco_ios",
            "running",
            "show running-config full",
            "--mode",
            "Enable",
        ])
        .expect("config command set should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        assert!(matches!(
            cmd.command,
            super::ConfigCommands::Command(super::ConfigCommandCommands::Set { .. })
        ));
    }

    #[test]
    fn global_session_retry_options_parse() {
        let cli = Cli::try_parse_from([
            "rauto",
            "exec",
            "show version",
            "--session-retries",
            "2",
            "--retry-initial-backoff-ms",
            "50",
            "--retry-max-backoff-ms",
            "500",
            "--retry-authentication-errors",
        ])
        .expect("session retry options should parse globally");

        assert_eq!(cli.global_opts.session_retries, 2);
        assert_eq!(cli.global_opts.retry_initial_backoff_ms, 50);
        assert_eq!(cli.global_opts.retry_max_backoff_ms, 500);
        assert!(cli.global_opts.retry_authentication_errors);
    }

    #[test]
    fn config_volatile_commands_parse() {
        let cli = Cli::try_parse_from([
            "rauto",
            "config",
            "volatile",
            "add",
            "cisco_ios",
            "^! Last modified .*",
        ])
        .expect("config volatile add should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        assert!(matches!(
            cmd.command,
            super::ConfigCommands::Volatile(super::ConfigVolatileCommands::Add { .. })
        ));

        let cli = Cli::try_parse_from(["rauto", "config", "volatile", "list"])
            .expect("config volatile list should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        assert!(matches!(
            cmd.command,
            super::ConfigCommands::Volatile(super::ConfigVolatileCommands::List { profile: None })
        ));
    }

    #[test]
    fn config_history_commands_parse() {
        let cli = Cli::try_parse_from([
            "rauto",
            "config",
            "history",
            "list",
            "--device",
            "edge-1",
            "--kind",
            "running",
            "--from",
            "2026-08-01T00:00:00Z",
            "--sort",
            "asc",
            "--limit",
            "20",
            "--json",
        ])
        .expect("configuration history list should parse");
        let Commands::Config(cmd) = cli.command else {
            panic!("expected config command");
        };
        let super::ConfigCommands::History(super::ConfigHistoryCommands::List {
            connection,
            kind,
            limit,
            json,
            ..
        }) = cmd.command
        else {
            panic!("expected config history list");
        };
        assert_eq!(connection.as_deref(), Some("edge-1"));
        assert_eq!(kind.as_deref(), Some("running"));
        assert_eq!(limit, 20);
        assert!(json);

        let cli = Cli::try_parse_from([
            "rauto",
            "config",
            "history",
            "show",
            "config-1",
            "--output",
            "running.cfg",
        ])
        .expect("configuration history show should parse");
        assert!(matches!(
            cli.command,
            Commands::Config(super::ConfigCmd {
                command: super::ConfigCommands::History(super::ConfigHistoryCommands::Show { .. })
            })
        ));
    }

    #[test]
    fn schedule_management_commands_parse() {
        let definition = r#"{"name":"nightly","cron_expression":"0 2 * * *","action":{"type":"orchestrate","template_name":"backup"}}"#;
        let cli = Cli::try_parse_from([
            "rauto",
            "schedule",
            "create",
            "--content",
            definition,
            "--json",
        ])
        .expect("schedule create should parse");
        let Commands::Schedule(super::ScheduleCommands::Create(args)) = cli.command else {
            panic!("expected schedule create");
        };
        assert_eq!(args.content.as_deref(), Some(definition));
        assert!(args.json);

        let cli = Cli::try_parse_from([
            "rauto",
            "schedule",
            "preview",
            "0 2 * * *",
            "--timezone",
            "Asia/Shanghai",
            "--count",
            "8",
        ])
        .expect("schedule preview should parse");
        assert!(matches!(
            cli.command,
            Commands::Schedule(super::ScheduleCommands::Preview { count: 8, .. })
        ));

        let error = Cli::try_parse_from([
            "rauto",
            "schedule",
            "create",
            "--file",
            "schedule.json",
            "--content",
            definition,
        ])
        .expect_err("schedule definition sources must conflict");
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn multi_target_exec_and_interactive_accept_selectors() {
        let cli = Cli::try_parse_from([
            "rauto",
            "exec",
            "show clock",
            "--target",
            "edge-1",
            "--group",
            "access",
            "--max-parallel",
            "6",
        ])
        .expect("exec with multi-target selectors should parse");
        let Commands::Exec(args) = cli.command else {
            panic!("expected exec command");
        };
        assert_eq!(args.run.targets, vec!["edge-1".to_string()]);
        assert_eq!(args.run.groups, vec!["access".to_string()]);
        assert_eq!(args.run.max_parallel, Some(6));

        let cli = Cli::try_parse_from([
            "rauto",
            "interactive",
            "-t",
            "push-snmp",
            "--label",
            "campus",
            "--max-parallel",
            "2",
        ])
        .expect("interactive with multi-target selectors should parse");
        let Commands::Interactive(args) = cli.command else {
            panic!("expected interactive command");
        };
        assert_eq!(args.run.labels, vec!["campus".to_string()]);
        assert_eq!(args.run.max_parallel, Some(2));
    }

    #[test]
    fn multi_target_show_accepts_and_defaults_max_parallel() {
        let cli = Cli::try_parse_from([
            "rauto",
            "show",
            "version",
            "--target",
            "edge-1",
            "--target",
            "edge-2",
            "--max-parallel",
            "8",
        ])
        .expect("show with --max-parallel should parse");
        let Commands::Show(args) = cli.command else {
            panic!("expected show command");
        };
        assert_eq!(args.run.max_parallel, Some(8));

        let cli = Cli::try_parse_from(["rauto", "show", "version", "--target", "edge-1"])
            .expect("show without --max-parallel should parse");
        let Commands::Show(args) = cli.command else {
            panic!("expected show command");
        };
        assert_eq!(args.run.max_parallel, None);
    }

    #[test]
    fn netfact_delivery_commands_require_a_reason_for_discard() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["rauto", "netfact", "deliveries"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&["list", "--blocked-only", "--json"]).is_ok());
        assert!(parse(&["retry", "42"]).is_ok());
        assert!(parse(&["discard", "42"]).is_err());
        assert!(parse(&["discard", "42", "--reason", "replaced"]).is_ok());
    }

    #[test]
    #[cfg(all(feature = "web", feature = "agent"))]
    fn service_netfact_destination_is_parsed_as_startup_configuration() {
        for service in ["web", "serve", "agent"] {
            for password_mode in [false, true] {
                let mut options = vec![
                    "rauto",
                    service,
                    "--netfact-endpoint",
                    "https://netfact.example:50051",
                    "--netfact-space",
                    "east",
                ];
                if password_mode {
                    options.extend([
                        "--netfact-username",
                        "rauto-east",
                        "--netfact-password-env",
                        "NETFACT_PASSWORD",
                    ]);
                } else {
                    options.extend(["--netfact-agent-id", "rauto-east"]);
                }
                let cli = Cli::try_parse_from(options).unwrap();
                let netfact = match cli.command {
                    Commands::Web(args) | Commands::Serve(args) => args.netfact,
                    Commands::Agent(args) => args.netfact,
                    _ => panic!("service command expected"),
                };
                let sink = netfact.build_sink().unwrap().unwrap();
                assert_eq!(sink.id, "primary");
                assert_eq!(sink.space_id, "east");
                assert!(!sink.create_space);
                assert!(!sink.allow_insecure);
                if !password_mode {
                    assert_eq!(
                        sink.auth,
                        Some(crate::domain::netfact::Authentication::None {
                            agent_id: "rauto-east".into(),
                        })
                    );
                }
                assert_eq!(
                    matches!(
                        sink.auth,
                        Some(crate::domain::netfact::Authentication::Password { .. })
                    ),
                    password_mode
                );
            }
        }

        let cli = Cli::try_parse_from([
            "rauto",
            "web",
            "--netfact-endpoint",
            "https://netfact.example:50051",
            "--netfact-space",
            "east",
        ])
        .expect("argument parsing does not require auth values");
        let Commands::Web(args) = cli.command else {
            panic!("expected web command");
        };
        let sink = args.netfact.build_sink().unwrap().unwrap();
        let hostname = hostname::get().unwrap();
        assert_eq!(
            sink.auth,
            Some(crate::domain::netfact::Authentication::None {
                agent_id: crate::domain::netfact::agent_id_from_hostname(
                    &hostname.to_string_lossy()
                )
                .unwrap(),
            })
        );

        let cli = Cli::try_parse_from(["rauto", "web"]).unwrap();
        let Commands::Web(args) = cli.command else {
            panic!("expected web command");
        };
        assert!(args.netfact.build_sink().unwrap().is_none());
    }

    #[test]
    #[cfg(feature = "server")]
    fn netfact_startup_rejects_partial_and_conflicting_authentication() {
        for credentials in [
            vec!["--netfact-username", "agent"],
            vec!["--netfact-password-env", "NETFACT_PASSWORD"],
            vec![
                "--netfact-agent-id",
                "agent",
                "--netfact-username",
                "agent",
                "--netfact-password-env",
                "NETFACT_PASSWORD",
            ],
        ] {
            let mut options = vec![
                "rauto",
                "serve",
                "--netfact-endpoint",
                "https://netfact.example:50051",
                "--netfact-space",
                "east",
            ];
            options.extend(credentials);
            assert!(Cli::try_parse_from(options).is_err());
        }
        for options in [
            vec![
                "rauto",
                "serve",
                "--netfact-space",
                "east",
                "--netfact-agent-id",
                "agent",
            ],
            vec![
                "rauto",
                "serve",
                "--netfact-endpoint",
                "https://netfact.example:50051",
                "--netfact-agent-id",
                "agent",
            ],
        ] {
            let cli = Cli::try_parse_from(options).unwrap();
            let Commands::Serve(args) = cli.command else {
                panic!("serve expected")
            };
            assert!(args.netfact.build_sink().is_err());
        }
    }

    #[test]
    #[cfg(feature = "server")]
    fn netfact_startup_allows_plaintext_for_a_remote_endpoint_without_extra_options() {
        let cli = Cli::try_parse_from([
            "rauto",
            "serve",
            "--netfact-endpoint",
            "http://192.0.2.10:50051",
            "--netfact-space",
            "east",
            "--netfact-agent-id",
            "rauto-east",
        ])
        .unwrap();
        let Commands::Serve(args) = cli.command else {
            panic!("serve expected");
        };
        let sink = args.netfact.build_sink().unwrap().unwrap();
        assert_eq!(sink.endpoint, "http://192.0.2.10:50051");
        assert!(sink.allow_insecure);
    }

    #[test]
    #[cfg(all(feature = "web", feature = "agent"))]
    fn netfact_space_creation_requires_explicit_startup_opt_in() {
        for service in ["web", "serve", "agent"] {
            let cli = Cli::try_parse_from([
                "rauto",
                service,
                "--netfact-endpoint",
                "http://127.0.0.1:50051",
                "--netfact-space",
                "east",
                "--netfact-create-space",
            ])
            .unwrap();
            let netfact = match cli.command {
                Commands::Web(args) | Commands::Serve(args) => args.netfact,
                Commands::Agent(args) => args.netfact,
                _ => panic!("service command expected"),
            };
            assert!(netfact.build_sink().unwrap().unwrap().create_space);
        }
        let cli = Cli::try_parse_from(["rauto", "web", "--netfact-create-space"]).unwrap();
        let Commands::Web(args) = cli.command else {
            panic!("expected web command");
        };
        assert!(args.netfact.build_sink().is_err());
    }
}

#[derive(Subcommand, Debug)]
pub enum TimerCommands {
    /// List reusable timers as JSON
    List,
    /// Show a timer by ID or exact name
    Show { selector: String },
    /// Create a timer from JSON
    Create(ScheduleDefinitionArgs),
    /// Replace a timer definition
    Update {
        selector: String,
        #[command(flatten)]
        definition: ScheduleDefinitionArgs,
    },
    /// Delete an unreferenced timer
    Delete { selector: String },
    /// Resume future triggers
    Enable { selector: String },
    /// Pause automatic triggers without changing references
    Disable { selector: String },
}
