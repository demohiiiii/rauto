<div align="center">

<img src="frontend/public/favicon.svg" alt="rauto icon" width="112" />

# rauto

[English](README.md) | [简体中文](README_zh.md)

**The hands for controlling network devices in the AI era.**

[![Crates.io](https://img.shields.io/crates/v/rauto.svg)](https://crates.io/crates/rauto)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://www.apache.org/licenses/LICENSE-2.0)
[![Website](https://img.shields.io/badge/Website-rauto.top-0ea5e9?style=for-the-badge&logo=googlechrome&logoColor=white)](https://rauto.top)

[Website](https://rauto.top) · [中文文档](README_zh.md)

</div>

`rauto` is an out-of-the-box Rust-based network automation toolkit for operating network devices through CLI, Web, and agent APIs. It builds on [rneter](https://github.com/demohiiiii/rneter) for SSH session handling and [minijinja](https://github.com/mitsuhiko/minijinja) for command templating, providing a simple, high-performance interface for network engineers, automation developers, and AI-driven workflows that need reliable device access, transaction execution, and multi-device orchestration.

## Quick Start

Install with the recommended script. Linux / macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/demohiiiii/rauto/main/install.sh | sh
```

Windows PowerShell:

```powershell
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/demohiiiii/rauto/main/install.ps1')))
```


```bash
# Create a reusable credential; securely prompts for login and optional Enable values
rauto credential add network-admin

# Query a common object on Linux; show maps the command and mode, then parses the output
rauto show version --host 192.168.1.10 --credential network-admin

# Query the same object on a network device with an explicit profile
rauto show version --host 192.168.1.1 --credential network-admin --device-profile cisco_ios

# With autodetect, this uses the Linux profile's default User mode
rauto exec "uname -a" --host 192.168.1.10 --credential network-admin

# If SSH logs directly into a root shell, specify Root explicitly
# Otherwise, switching to the default User mode may send "exit" and disconnect
rauto exec "uname -a" --host 192.168.1.10 --credential network-admin --mode Root

# Network devices use modes such as Login and Enable; exec does not infer one from the command
# Use Enable for privileged commands, and configure the credential's Enable secret when required
rauto exec "show version" --host 192.168.1.1 --credential network-admin --device-profile cisco_ios --mode Enable

# Start the Web UI when you want the browser workbench.
rauto web --bind 127.0.0.1 --port 3000
```

## Table of Contents

- [Features](#features)
- [Installation](#installation)
- [Rust library and build features](#rust-library-and-build-features)
  - [Install Script (Recommended)](#install-script-recommended)
  - [From Binary](#from-binary)
  - [Homebrew (macOS)](#homebrew-macos)
  - [From Crates.io](#from-cratesio)
  - [Shell Completions](#shell-completions)
- [Skill](#skill)
- [Usage](#usage)
  - [Command Selection Guide](#command-selection-guide)
  - [Automatic Service Routing](#automatic-service-routing)
  - [Template Mode](#template-mode)
  - [Direct Execution](#direct-execution)
  - [Interactive Templates](#interactive-templates)
  - [SFTP Upload](#sftp-upload)
  - [Configuration Fetch](#configuration-fetch)
  - [Scheduled Jobs](#scheduled-jobs)
  - [Device Profiles](#device-profiles)
  - [Web Console](#web-console)
    - [Agent Mode](#agent-mode)
  - [Template Storage Commands](#template-storage-commands)
  - [Device Credentials](#device-credentials)
  - [Saved Connection Profiles](#saved-connection-profiles)
  - [Device Discovery](#device-discovery)
  - [Backup & Restore](#backup--restore)
  - [Command Blacklist](#command-blacklist)
  - [Transaction Block](#transaction-block)
  - [Transaction Workflow](#transaction-workflow)
  - [Multi-device Orchestration](#multi-device-orchestration)
  - [Reusable Execution Templates](#reusable-execution-templates)
  - [Inventory CLI](#inventory-cli)
- [Directory Structure](#directory-structure)
- [Configuration](#configuration)
- [Template Syntax](#template-syntax)
- [Contributing](#contributing)
- [License](#license)

## Features

- **Out-of-the-box Show Queries**: Built-in show objects, TextFSM parsing, and Excel export for single-device and multi-device queries across saved connections, inventory groups, and labels.
- **Double Template System**: Command Templates (Jinja2) & Device Profiles (TOML).
- **Intelligent Connection Handling**: Uses `rneter` for SSH state management.
- **Dry Run Support**: Preview commands before execution.
- **Variable Injection**: Load variables from JSON.
- **Extensible**: Custom TOML device profiles.
- **Built-in Web Console**: Start browser UI with `rauto web`.
- **Embedded Web Assets**: Frontend files are embedded into the binary for release usage.
- **Reusable Device Credentials**: Create, list, update, and delete shared authentication records, then reference them from saved or temporary connections without duplicating secrets.
- **Saved Connection Profiles**: Reuse named connection settings across commands.
- **SSH Device Discovery**: Scan IPs, CIDRs, or address ranges, verify SSH services, identify device profiles with reusable credentials, and distinguish new devices from existing connections.
- **Bulk Connection Import**: Import saved connections from CSV / Excel with upsert behavior.
- **SSH Security Profiles**: Choose `secure`, `balanced`, or `legacy-compatible` per target; the default is `legacy-compatible`.
- **Device Management Groups & Labels**: Organize saved connections with reusable grouping metadata.
- **Session Recording & Replay**: Record SSH sessions to JSONL and replay offline.
- **Reusable Interactive Templates**: Execute wizard-style interactive CLI workflows from saved TOML templates, including device-side file transfer, guided installers, or confirmation-heavy operational sequences.
- **Reusable Execution Templates**: Save tx block / workflow / orchestration JSON as reusable templates with variable rendering.
- **SFTP Upload**: Upload local files directly to SSH hosts that expose an `sftp` subsystem.
- **Data Backup & Restore**: Backup full `~/.rauto` runtime data and restore when needed.
- **Async Task Tracking**: Inspect queued/running/completed async jobs, events, artifacts, and recordings in Web UI.
- **[Reusable timers](docs/en/timers.md)** let scheduled tasks share a cron expression and time zone.
- **[Inventory and credential sync](docs/en/inventory-sync.md)** lets native clients such as Netterm track connections by stable ID. Sync is metadata-only by default, with opt-in [one-click credential sync](docs/en/inventory-sync.md#one-click-credential-sync).
- **[Bastion access](docs/en/bastion.md)** offers opt-in managed SSH terminals and TCP tunnels. Managed terminals pin SSH host keys on first use by default; use `--bastion-strict-host-key` to require preconfigured keys. Shared terminals can also run commands, interactive templates, workflows and orchestration on the same PTY with live device output.
- **[Read-only gRPC preview](docs/en/integration-grpc.md)** optionally exposes three inventory RPCs on the same port as `serve` or `web`, using independent expiring tokens.
- **Agent Mode** lets `rauto agent` report device inventory, receive tasks and return results.
- **Multi-device Orchestration (Web + CLI)**: Run staged serial/parallel plans across multiple devices, reusing saved connections and current `tx` / `tx-workflow` capabilities.
- **Command Blacklist**: Block dangerous commands globally before they are sent, with `*` wildcard support.
- **Parallel Multi-target Execution**: Fan out `show`, `exec`, and `interactive` across saved connections, inventory groups, and labels with bounded concurrency (`--max-parallel`, default 4) and precheck-before-execute safety.
- **Configuration Fetch** supports per-profile commands, raw and normalized SHA-256 hashes for drift detection, timestamped file archiving and batch APIs for `running` and `startup` configurations.

## Installation

### Install Script (Recommended)

Linux / macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/demohiiiii/rauto/main/install.sh | sh
```

Windows PowerShell:

```powershell
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/demohiiiii/rauto/main/install.ps1')))
```

### From Binary

Download the package for your platform from [GitHub Releases](https://github.com/demohiiiii/rauto/releases).

### Homebrew (macOS)

```bash
brew tap demohiiiii/rauto https://github.com/demohiiiii/rauto.git
brew install demohiiiii/rauto/rauto
```

### From Crates.io

```bash
cargo install rauto
```

### Shell Completions

The install scripts enable completions for your current shell; restart your terminal to load them. Use `--no-completions` (Linux/macOS) or `-NoCompletions` (Windows) to opt out. Homebrew installs Bash, Zsh, and Fish completions when the packaged version supports them.

For manual setup, add the corresponding command to your shell profile:

```bash
# Bash (~/.bashrc; ~/.bash_profile for macOS login shells)
source <(rauto completion bash)

# Zsh (~/.zshrc, after compinit)
source <(rauto completion zsh)
```

```fish
# Fish (~/.config/fish/completions/rauto.fish)
rauto completion fish | source
```

```powershell
# PowerShell ($PROFILE)
rauto completion powershell | Out-String | Invoke-Expression
```

Completions are generated from the CLI definition and run locally in your shell. They cover subcommands, option names, and fixed enum values. Saved connection, credential, group, profile, and template names are not queried. Regenerate manual completions after upgrading. This is CLI-only shell integration; no Web or API endpoint is needed.

## Rust library and build features

The `rauto 0.5.3` package on crates.io contains only the CLI, so this example pins a Git revision with the same version number that includes the SDK.

```toml
[dependencies]
rauto = { version = "0.5.3", default-features = false, git = "https://github.com/demohiiiii/rauto.git", rev = "c52b71777ea51e78b690f371f238fdd22ea3d0aa" }
serde_json = "1"
```

```rust
use rauto::{Engine, Renderer, session::{ConnectionRequest, ExecutionContext}, tx_operation::command};
use serde_json::json;

async fn inspect(engine: &Engine, request: ConnectionRequest, context: ExecutionContext)
    -> Result<String, Box<dyn std::error::Error>>
{
    let text = Renderer::new().render_string("show {{ item }}", json!({"item": "version"}))?;
    let output = engine.execute(request, context, command("Enable", text, Some(30))).await?;
    if !output.success {
        return Err("device rejected the command".into());
    }
    Ok(output.content)
}
```

Use `Engine::builder().max_concurrency(8).build()?` once and share clones across Tokio tasks. Separate engines have independent pools and limits. `connect` holds the host/port lock and a slot until the returned session is dropped. Use `Renderer::render_flow` and `Session::execute_flow` for multiline commands, or `Engine::execute_workflow` for transactions. Check `committed` and rollback results. After work stops, `close_all().await` closes pooled connections.

Use `rauto::prelude::*` for common SDK imports. Match `RenderError` to handle rendering failures. `Session::execute_flow_detailed` keeps completed steps in `error.partial_output()` on failure. A transcript belongs to one logical session across reconnects. Drop the session to release its recording and lease.

`Engine` uses the connection, host-key policy and variables supplied by the caller. It does not initialize `RAUTO_HOME`, read saved devices or blacklist patterns, persist history, or start services. Apply your application's command policy before execution. See [the integration tests](tests/engine.rs) for examples using simulated devices.

| Feature selected with `--no-default-features` | Provides |
| --- | --- |
| None | Core SDK with `Renderer`, `Engine`, device profiles, command policies, flows, recordings and transactions |
| `cli` | `rauto` executable, local storage and runtime client |
| `server` | Embeddable `rauto::serve` with the HTTP API, storage and scheduler, independent of CLI and UI |
| `cli,server` | Headless `rauto serve` with authenticated HTTP API, scheduler and delivery worker |
| `web` | Enables `cli,server` and adds `rauto web` with the embedded Svelte UI |
| `agent` | Enables `cli,server` and adds `rauto agent` with its gRPC control channel, without requiring frontend assets |

The core SDK depends on rneter and Tokio. Enabling either `cli` or `server` also exposes domain types in `rauto::domain` and API contracts in `rauto::interfaces::api::models`.

`cargo build --no-default-features --features cli,server` builds the headless service without a frontend build. The default build enables `cli`, `web` and `agent`. Run `npm run frontend:build` before building with `web` or the default features.

### Embed the service in Rust

Set `default-features = false, features = ["server"]` on the `rauto` dependency and add Tokio 1 with `net` and `rt-multi-thread`. Set `RAUTO_HOME` to a dedicated directory before starting the process and keep it fixed for the process lifetime. The service initializes SQLite, runs saved schedules and holds the runtime lock for that directory. If the directory already has an enabled delivery destination, the embedded service preserves that configuration and rejects startup.

```rust
async fn start(password: String, stop: impl std::future::Future<Output = ()> + Send)
    -> anyhow::Result<()>
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    rauto::serve(listener, password, stop).await?;
    Ok(())
}
```

This example uses `anyhow` 1. The host supplies a nonempty login password and a shutdown signal. The password stays in memory. Await `serve` to finish cleanup before restarting. Dropping its future requests shutdown with cleanup continuing in the background. See the [service lifecycle test](tests/embedded.rs).

The service closes its own pool on shutdown. Host connections remain open. Match `ServeError` for startup failures. With `cli` enabled, call `rauto::run_cli_from(["rauto", "device", "list"]).await` inside a multi-thread Tokio runtime. `run_cli()` owns a runtime and returns failure inside Tokio.

## Skill

This repo includes a Codex skill under `skills/rauto-usage/` for agent-driven workflows.

Install it with the Skills CLI, which detects supported agents and manages the target skills directory:

```bash
npx skills add demohiiiii/rauto --skill rauto-usage
```

Add `--global` for a user-level installation or `--agent <agent>` to select a specific supported agent.

## Usage

### Command Selection Guide

Top-level commands are ordered by task, with common execution commands first:

| Category | Commands in order |
| --- | --- |
| Query, execution, and transfer | `show`, `exec`, `interactive`, `tx-workflow`, `orchestrate`, `upload` |
| Devices and resources | `device`, `credential`, `inventory`, `profile` |
| Configuration and rules | `config`, `textfsm`, `blacklist` |
| Automation and services | `schedule`, `web`, `serve`, `agent` |
| Records and maintenance | `session`, `backup`, `completion` |

Choose an entry point for common tasks:

| If you need to...                            | Use                     | Notes                                                                                |
| -------------------------------------------- | ----------------------- | ------------------------------------------------------------------------------------ |
| Run a configured show object by profile      | `rauto show`            | Maps objects like `interfaces` or `route` to the right device command.               |
| Run one command immediately                  | `rauto exec`            | Best for direct ad-hoc commands; optional `--mode` narrows the target prompt/mode.   |
| Render a reusable command template with vars | `rauto exec --template` | Best when command text should come from stored Jinja templates.                      |
| Drive interactive prompt/response flows      | `rauto interactive`     | Best for wizard-like CLI exchanges, copy dialogs, and confirmation-heavy steps.      |
| Execute a multi-step workflow from JSON      | `rauto tx-workflow`     | Best when a transaction is modeled as named blocks/stages in a workflow file.        |
| Execute a multi-device staged plan           | `rauto orchestrate`     | Best for serial/parallel rollout plans across many saved connections.                |
| Upload a local file over remote SFTP         | `rauto upload`          | Requires the SSH server to expose an `sftp` subsystem.                               |
| Discover SSH devices on a network            | `rauto device discover` | Verifies SSH identification, probes device profiles, and persists the latest result. |

Common options also have shortcuts; their full names remain supported:

| Full option | Shortcut |
| --- | --- |
| `--credential` | `-C`, `--cred` |
| `--target`, `--group`, `--label` | `-T`, `-g`, `-L`, respectively |
| `--max-parallel` (`--concurrency` for discovery) | `-N`, `--parallel` |
| `--parse-textfsm` | `-p`, `--parse` |
| `--textfsm-template` | `-F`, `--tfsm` |
| `--textfsm-excel` | `-x`, `--excel` |
| `--textfsm-strict-errors` | `--strict` |
| `--vars-json` | `-J` |
| `--dry-run`, `--json` | `-n`, `-j`, respectively |
| `--file`, `--output`, `--output-dir` | `-f`, `-o`, `-O` (`--out-dir`), respectively |
| `--linux-shell-flavor`, `--ssh-security` | `--shell`, `--security`, respectively |
| `--session-retries` | `--retries` |
| `--bind`, `--port` for Web/agent services | `-b`, `-p`, respectively |

Shortcuts apply only to the commands that support the original option. `-p`
enables TextFSM parsing for `exec`/`interactive`, and selects a port for
`web`/`agent`/`device discover`; `-P` always selects the SSH connection port.
Use the relevant command's `--help` for the full list, including upload and agent shortcuts.

```bash
rauto show route -g core -L prod -N 8 -x ./routes.xlsx
rauto exec 'uname -a' -H 192.0.2.10 -C linux-admin --shell fish
rauto tx-workflow ./workflow.json -J '{"site":"core"}' -n -j
rauto upload -d core-01 -f ./pkg.tar -o /tmp/pkg.tar --progress
```

### Automatic Service Routing

Execution commands automatically choose direct execution or a running service:

```bash
rauto exec -d core-01 'show version'     # Execute locally when no service is running
rauto serve --bind 127.0.0.1 --port 3000 # Keep running; also serves the Web workbench
rauto exec -d core-01 'show version'     # Call the running service and wait for the result
```

Run `serve` under a service manager, or use your shell's background-process support.
`web` and `agent` also accept local CLI execution. The CLI discovers the service
through an authenticated loopback endpoint recorded under `RAUTO_HOME` (default
`~/.rauto`). An OS file lock prevents a second service or direct execution process
from owning the same runtime. A service waits for an existing direct execution to
finish. Separate direct CLI invocations are serialized; batch requests retain
parallel device execution. CLI ownership waits time out after 15 seconds.

`show`, `exec`, `interactive`, `tx-workflow`, `orchestrate`, `config fetch`, and
`upload` share the same execution core and typed request/result contracts.
Across CLI, Web, cron, and orchestration, active device execution has a shared
limit of four and operations for the same host/port execute exclusively,
including workflow rollback. Waiting for capacity happens only in memory as
part of the current call. CLI execution requests are not persisted or replayed
when the service restarts; there is no detached CLI task submission.

The service resolves saved device, credential, and template references. Input
files are sent as content; recording, Excel, and configuration exports are
written by the waiting CLI. CLI uploads are limited to 32 MiB. The CLI waits for
the execution result without a fixed HTTP response timeout. Ctrl+C stops waiting
and closes the request. Already-sent device commands may have taken effect;
verify device state before rerunning after an interruption. Service errors never
trigger an automatic local fallback or resubmission.

Resource management commands continue to use SQLite directly. Live diagnostics
(`device test`, new discovery scans, and `profile autodetect`) and backup restore
require exclusive runtime ownership; while a service is running, use its Web/API
diagnostics or stop it first. Only `web`/`serve` starts the existing local cron
scheduler; one-shot CLI commands do not start recurring jobs.

### Template Mode

Render commands from a template and execute them on a device.
Templates are stored in SQLite and managed with `rauto exec template` or the Web UI.

**Basic Usage:**

```bash
rauto exec --template show_version.j2 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

**With Variables:**
Given a stored template `configure_vlan.j2` and variables file `templates/example_vars.json`:

```bash
rauto exec --template configure_vlan.j2 \
    --vars templates/example_vars.json \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

**Dry Run (Preview):**

```bash
rauto exec --template configure_vlan.j2 \
    --vars templates/example_vars.json \
    --dry-run
```

### Direct Execution

Execute raw commands directly without templates.

```bash
rauto exec "show ip int br" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

If you do not pass `--device-profile`, `rauto exec` uses the default `autodetect` profile resolution and tries to detect the real built-in profile before execution.
This autodetect step selects the device profile only. It does not inspect the command text to decide whether a command is a `show` command, a `config` command, or any other mode-specific command.

Mode selection for `exec` works like this:

- If you pass `--mode`, that mode is used after validation against the selected profile.
- `--mode` can name one mode or a comma/pipe-separated candidate list such as `Enable,Config` or `Root|User`. rauto validates every candidate, then rneter executes in the current candidate mode when possible or transitions to a reachable candidate.
- If you omit `--mode`, `rauto` uses the selected profile's `default_mode`.

Run the same command across multiple saved connections by naming targets, inventory groups, or labels. Every target is prechecked first (connection resolution, per-profile mode validation, command blacklist); execution starts only when all targets pass, then runs concurrently with one atomic output block per device:

```bash
rauto exec "show clock" \
    --target core-sw1 \
    --target core-sw2 \
    --group access \
    --max-parallel 8
```

TextFSM options work in multi-target mode too; `--textfsm-excel` merges parsed rows from all targets and adds `device` / `profile` / `command` metadata columns. The web UI exposes the same capability on the dedicated **Batch Delivery** page.

### Show Mode

Run configured operational show objects without writing the device-specific command.
`rauto show` resolves the target profile, maps the object to the matching platform command, executes it, and parses the output with TextFSM by default.
The web UI exposes the same capability under **Standard Delivery -> Show**.

```bash
rauto show interfaces \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

Useful objects include `version`, `interfaces`, `interface-brief`, `route`, `arp`, `lldp`, `mac`, `vlan`, `access-list`, `object-group`, `policy`, and `nat-policy`; use `--list` to view every object available for the selected platform.
`security-policy` is an alias for `policy`, while `nat` is an alias for `nat-policy`. On Cisco ASA, `policy` uses the same `show access-list` command as `access-list`.
FortiGate also provides `nat-vip` for DNAT/VIP objects, `nat-ippool` for SNAT address pools, and `nat-central-snat` for Central SNAT rules.
Objects are defined in the bundled `assets/show_catalog/commands-mapping.toml` command table. The table can bind platform- or profile-level commands and execution modes, with optional per-object mode overrides; explicit `--mode` still takes precedence, then the mapping mode, then the profile default mode.
The show feature is mainly powered by command indexes and TextFSM parsers from [ntc-templates](https://github.com/networktocode/ntc-templates): `rauto` consolidates semantically equivalent queries across platforms into stable objects such as `interfaces`, `route`, `arp`, and `vlan`. TextFSM parsing uses the bundled [ntc-templates](https://github.com/networktocode/ntc-templates) templates after execution unless a custom show object binds a custom TextFSM template.

```bash
rauto show --list --device-profile cisco_ios
rauto show route --print-command
rauto show interfaces --no-parse
```

Linux profiles also provide common inspection objects in both CLI and Web:

| Inspection             | Show objects                                                                                                            |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| System and load        | `hostname`, `kernel`, `uptime`, `clock`, `cpu`                                                                          |
| Memory                 | `memory`, `memory-info`, `vm-statistics`                                                                                |
| Storage                | `disk`, `disk-inodes`, `block-devices`, `mounts`                                                                        |
| Processes and sessions | `top`, `processes`, `processes-cpu`, `processes-memory`, `users`                                                        |
| Network                | `interfaces`, `interface-brief`, `interface-statistics`, `route`, `route-ipv6`, `arp`, `ports`, `socket-summary`, `dns` |
| Services and logs      | `services`, `services-failed`, `timers`, `time-sync`, `kernel-log`, `logs`                                              |

`top` captures one batch snapshot; `vm-statistics` takes two samples one second apart (the first reports averages since boot). Process queries show executable names without command-line arguments. Service, timer, time-sync, and log queries require systemd. Log queries require the `Root` mode and return at most 100 entries; `logs` selects warning and more severe messages. Other new objects use the existing `Root|User` modes and require the corresponding utilities on the target. Objects without a bundled TextFSM template still return raw output with a parse diagnostic; use `--no-parse` (or disable parsing in Web) for these queries, or bind a custom template for structured output.

```bash
rauto show --list --device-profile linux
rauto show memory --device linux-server --no-parse
rauto show disk --device linux-server --no-parse
rauto show services-failed --device linux-server --no-parse
```

Run the same show object across multiple saved connections by naming targets directly, selecting inventory groups, or selecting labels/tags. Before connecting for command execution, `rauto` resolves every target profile and verifies that the requested object has a matching show command for every device; if any target is missing the mapping, the whole run fails before executing commands.

```bash
rauto show interfaces \
    --target core-sw1 \
    --target core-sw2 \
    --group access \
    --label campus \
    --print-command

rauto show route --group core --tag prod --textfsm-excel ./routes.xlsx
```

Multi-target runs execute concurrently (4 devices at a time by default); tune with `--max-parallel`. Per-device output is buffered and printed as one atomic block when each target completes.

You can save profile-specific custom show objects in SQLite. A custom show object overrides the bundled command table for the same `(device_profile, object)`, can bind an execution mode, and can optionally bind a custom TextFSM template that is used before command mappings and bundled NTC templates.

```bash
rauto show object set \
    --profile my_custom_profile \
    --object access-list \
    --command "show access-lists" \
    --mode enable \
    --textfsm-template my_access_list

rauto show object list --profile my_custom_profile
rauto show object delete --profile my_custom_profile --object access-list
```

### TextFSM Parse

`show`, `exec`, and `interactive` can parse command output with TextFSM after execution.

- `show` enables TextFSM parsing by default. Pass `--no-parse` to print raw output only.
- Parsing is off by default. Pass `--parse-textfsm` to enable TextFSM parsing.
- Manual parsing: pass `--textfsm-template <path>` to use a specific TextFSM template file. This has the highest priority.
- Multi-command parsing: `exec --template` and `interactive` can repeat `--textfsm-template <path>` to match template files by command order. If fewer template files are provided than commands, the last template file is reused for the remaining commands.
- Platform selection: when parsing is enabled, `rauto` infers the [ntc-templates](https://github.com/networktocode/ntc-templates) platform from the resolved device profile, for example `cisco_ios`, `huawei -> huawei_vrp`, or `cisco_xe -> cisco_ios`.
- Lenient NTC parsing: by default, `rauto` filters TextFSM fallback rules such as `^. -> Error` before parsing, which avoids failing the whole parse when a template does not match a non-essential line. Pass `--textfsm-strict-errors` to keep those Error rules.
- Excel export: pass `--textfsm-excel <file.xlsx>` to export successful parsed rows to an Excel workbook. This also enables TextFSM parsing for `exec` and `interactive`.
- If parsing is disabled and no manual template is provided, only raw output is shown.
- Parsing never blocks execution. If parsing fails, raw output is still returned and the parse error is reported separately.

Custom TextFSM templates and mappings can be saved in SQLite. When parsing is enabled and no explicit `--textfsm-template` is provided, rauto first checks the custom mapping `(device_profile, command) -> template`; if no custom mapping matches, it falls back to the bundled [ntc-templates](https://github.com/networktocode/ntc-templates) templates.

In the web UI, open **Template Manager -> TextFSM Templates** to manage the same custom TextFSM templates, profile command mappings, and custom show objects.

**Specifying Execution Mode:**
Execute a command in a specific mode (e.g., `Enable`, `Config`) or a candidate list (e.g., `Root,User`).

```bash
rauto exec "show bgp neighbor" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --mode Enable
```

**Enable TextFSM parsing:**

```bash
rauto exec "show version" \
    --device core-01 \
    --parse-textfsm
```

**Export parsed rows to Excel:**

```bash
rauto exec "show version" \
    --device core-01 \
    --parse-textfsm \
    --textfsm-excel ./show-version.xlsx
```

**Parse output with a specific TextFSM template file:**

```bash
rauto exec --template show_version.j2 \
    --device core-01 \
    --textfsm-template ./templates/cisco_ios_show_version.textfsm
```

**Parse multi-command template output with templates by command order:**

```bash
rauto exec --template check_basic.j2 \
    --device core-01 \
    --textfsm-template ./templates/cisco_ios_show_version.textfsm \
    --textfsm-template ./templates/cisco_ios_show_interfaces.textfsm
```

**Save a custom TextFSM template and bind it to a profile command:**

```bash
rauto textfsm template create my_show_version \
    --file ./templates/my_show_version.textfsm

rauto textfsm mapping set \
    --profile my_custom_profile \
    --command "show version" \
    --template my_show_version
```

### Interactive Templates

`rauto interactive` executes one command definition with multiple prompt/response rules, for file transfers, installers, and confirmation prompts. Compose multiple operations in transaction workflows.

Manage saved templates:

```bash
rauto interactive template list
rauto interactive template show cisco_like_copy
rauto interactive template create cisco_like_copy --file ./templates/examples/cisco-like-interactive.toml
rauto interactive template create linux_scp_with_current_and_peer --file ./templates/examples/linux-scp-with-current-and-peer-interactive.toml
rauto interactive template update cisco_like_copy --file ./my-interactive-template.toml
rauto interactive template delete cisco_like_copy
```

Execute a saved template with runtime variables:

```bash
rauto interactive \
    --template cisco_like_copy \
    --vars-json '{"command":"copy scp: flash:/new.bin","server_addr":"192.168.1.50","remote_path":"/images/new.bin","transfer_username":"backup","transfer_password":"secret","overwrite_answer":"y"}' \
    --device core-01
```

Interactive commands support the same multi-target fan-out as `show` and `exec`. The interactive template is rendered per target with that device's own connection context (so `{{host}}` and cross-connection references resolve per device), prechecked against the command blacklist per rendered step, then executed concurrently:

```bash
rauto interactive \
    --template push-snmp \
    --vars-json '{"community":"ro"}' \
    --label campus \
    --max-parallel 4
```

The web UI runs batches under **Interactive → Batch**, and integrations can call `POST /api/interactive/batch-execute` (or the agent gRPC `ExecuteInteractiveBatch` method) with the same per-target rendering and precheck semantics.

Notes:

- `rauto interactive` is the preferred way to run interactive commands from the CLI.
- Saved interactive command templates live in SQLite and are reused by both CLI and Web.
- Built-in interactive command templates are exposed via `/api/interactive-templates/builtins`; execution accepts `--template builtin:<name>` (CLI) or `builtin:<name>` values in Web selectors.
- Templates use a top-level `command` and `[[prompts]]`, with `{{var}}` references. Legacy `steps`, `default_mode`, and `stop_on_error` fields are rejected; old templates are not converted.
- Runtime variables are merged into the template render context under both their top-level names and a nested `vars` object.
- Runtime var references support both `connection_name.param_name` (cross-connection lookup) and plain `param_name` (request vars first, then current target connection fallback).
- Interactive command template inputs are inferred from `{{var}}` references and must be supplied at runtime. Dotted references such as `{{peer.host}}` produce one root input named `peer`.
- The selected execution target is available through flat fields such as `{{host}}`, `{{username}}`, and `{{password}}`; no current-connection alias declaration is required.
- For alias-to-connection usage, set one runtime var to a saved connection name (for example `peer=edge94`) and reference `{{peer.host}}`/`{{peer.username}}`/`{{peer.password}}` directly in the template.
- If `mode` is omitted, the selected device profile supplies its default mode.
- Every execution records a session by default.
- `--record-level key-events-only` keeps the audit-friendly minimum: input commands and device output.
- `--record-level full` also captures richer prompt and state-transition details.
- `--record-file` still exports the same JSONL recording to a file when you want a copy.

#### Multiline command submission

Structured commands always serialize `multiline_mode` explicitly. Use `split_lines` to execute each non-empty trimmed line as an independent command, or `whole` to preserve the original text and submit it once. The default is `split_lines`.

`split_lines` is fail-fast: after the first failed concrete command, later lines are not executed.

Interactive command TOML:

```toml
name = "copy-image"
command = "copy {{source}} flash:"
mode = "Enable"
timeout_secs = 300
multiline_mode = "split_lines"

[[prompts]]
patterns = ['(?i)continue\?']
response = "yes"
append_newline = true
record_input = false
```

Transaction JSON commands, including rollback commands, use the same field:

```json
{
  "kind": "command",
  "mode": "Config",
  "command": "interface Gi0/1\nno shutdown",
  "multiline_mode": "split_lines"
}
```

`POST /api/exec` accepts the same `multiline_mode`. Its existing top-level `output` and `exit_code` remain available, while `outputs` contains one result per concrete command produced by multiline expansion.

Ready-to-edit sample interactive template:

- [templates/examples/cisco-like-interactive.toml](templates/examples/cisco-like-interactive.toml)
- [templates/examples/linux-scp-with-current-and-peer-interactive.toml](templates/examples/linux-scp-with-current-and-peer-interactive.toml)

Example: run an interactive Linux SCP command with only one peer var

```bash
rauto interactive \
    --template linux_scp_with_current_and_peer \
    --device edge92 \
    --vars-json '{"peer":"edge94","local_path":"/tmp/app.tar","remote_path":"/tmp/app.tar"}'
```

### SFTP Upload

`rauto upload` is different from `rauto interactive` with a built-in file transfer template:

- `rauto interactive` can drive interactive device-side `copy scp:` / `copy tftp:` flows through a saved or built-in interactive command template.
- `rauto upload` uploads a local file directly over the remote SSH server's `sftp` subsystem.

Use `rauto upload` when the target host exposes SFTP, which is common on Linux hosts and uncommon on many network devices.

```bash
rauto upload \
    --local-path ./configs/daemon.conf \
    --remote-path /tmp/daemon.conf \
    --host 192.168.1.20 \
    --credential linux-admin
```

Optional flags:

- `--buffer-size <bytes>`
- `--timeout-secs <seconds>`
- `--show-progress`
- `--record-level <key-events-only|full>`
- `--record-file <path>`

### Configuration Fetch

`rauto config fetch` pulls device configuration text using per-profile commands from the bundled `assets/config_catalog/config-commands.toml` catalog (for example `show running-config` on `cisco_ios`, `display current-configuration` on `huawei_vrp`). Supported kinds per platform typically include `running` and, where meaningful, `startup`.

Every successful CLI fetch also records the raw configuration in SQLite and prints its `snapshot_id`. Repeated collections with identical content create separate collection records but share one stored content body, so history remains complete without duplicating unchanged configuration text.

Every fetch returns two SHA-256 hashes:

- `sha256`: hash of the raw configuration text.
- `normalized_sha256`: hash computed after removing volatile lines (change timestamps, `ntp clock-period`, and similar per-profile noise). Comparing this hash across fetches detects real configuration drift without false positives from cosmetic changes.

```bash
# Print one device's running config with hashes
rauto config fetch -d core-01

# Save one device's running config to an exact file path
rauto config fetch -d core-01 --output ./core-01-running.cfg

# Archive startup configs for a whole group into timestamped files
rauto config fetch --kind startup --group core --output-dir ./backups --max-parallel 8

# Print the normalized text used for drift comparison
rauto config fetch -d core-01 --normalized
```

`--output <FILE>` writes a single fetch to an exact path and creates missing parent directories. `--output-dir <DIR>` writes each device to `<name>_<kind>_<timestamp>.cfg`, which pairs naturally with cron + git for lightweight configuration archiving. The two options are mutually exclusive, and `--output` cannot be combined with multi-target selectors. Multi-target selectors (`--target`, `--group`, `--label`) and `--max-parallel` behave the same as in `show` and `exec`.

Inspect and manage collected configuration history without starting the Web service:

```bash
rauto config history devices
rauto config history list --device core-01 --kind running --limit 20
rauto config history list --from 2026-08-01T00:00:00Z --sort asc --json

rauto config history show config-0123456789abcdef
rauto config history show config-0123456789abcdef --output ./core-01.cfg
rauto config history delete config-0123456789abcdef
```

Manage per-profile fetch commands. Custom overrides are stored in SQLite, win over the builtin catalog, and are validated against the command blacklist:

```bash
rauto config command list --profile cisco_ios
rauto config command set my_profile running "show configuration all" --mode Enable
rauto config command unset my_profile running
```

The volatile-line rules used for normalized hashing are also customizable. User-defined patterns are validated as regexes on insert and merge additively with the builtin rules, so you can silence device-specific noise (a firmware-specific timestamp comment, for example) without waiting for a release:

```bash
rauto config volatile list --profile cisco_ios
rauto config volatile add cisco_ios '^! Last modified by .*'
rauto config volatile remove cisco_ios '^! Last modified by .*'
```

Manage fetch commands and volatile rules in the web console under **Templates -> Config Fetch Commands**, through `/api/config/commands` and `/api/config/volatile-patterns`, or with the corresponding agent gRPC methods.

The same capability is exposed to integrations as `POST /api/config/batch-fetch` (and the agent gRPC `FetchConfigBatch` method), returning per-target content, both hashes, and a `fetched_at` timestamp; pass `include_normalized: true` to also receive the normalized text.

### Scheduled Jobs

The `schedule` CLI manages the same persisted cron jobs as the Web console. Create and update commands accept the JSON `ScheduleDefinition` used by the Web API, including `orchestrate`, `config_fetch`, and `tx_workflow` actions.

```json
{
  "name": "nightly core configs",
  "cron_expression": "0 2 * * *",
  "timezone": "Asia/Shanghai",
  "enabled": true,
  "overlap_policy": "skip",
  "misfire_policy": "fire_once",
  "max_runtime_seconds": 3600,
  "action": {
    "type": "config_fetch",
    "targets": ["core-01"],
    "groups": ["core"],
    "labels": [],
    "kind": "running"
  }
}
```

Save that definition as `nightly-configs.json`, then manage it by stable ID or exact name:

```bash
rauto schedule preview "0 2 * * *" --timezone Asia/Shanghai
rauto schedule create --file nightly-configs.json
rauto schedule list
rauto schedule show "nightly core configs" --json
rauto schedule update "nightly core configs" --file nightly-configs.json
rauto schedule disable "nightly core configs"
rauto schedule enable "nightly core configs"
rauto schedule runs "nightly core configs" --limit 20
rauto schedule run "nightly core configs"
rauto schedule delete "nightly core configs"
```

For an orchestration action, use `{"type":"orchestrate","template_name":"...","vars":{}}`; for a single-device transaction workflow, use `{"type":"tx_workflow","connection_name":"...","template_name":"...","vars":{}}`. Referenced saved connections and templates are validated before create or update.

`rauto schedule run` queues an immediate run in the local SQLite database. Actual cron and queued-run execution is owned by the scheduler inside a running `rauto web` or `rauto serve` process; CLI management alone does not start a background daemon.

After an interruption, the scheduler does not replay a previously claimed ordinary run when its lease expires. It preserves the completed task result or marks the run failed if the outcome is unknown. Verify device state before retrying. This does not disable future triggers or change deduplicated collection recovery.

### Device Profiles

`rauto` supports built-in device profiles (inherited from `rneter`) and custom TOML profiles.

- Current built-in profiles from `rneter` include:

- Network vendors: `cisco_ios`, `cisco_xe`, `huawei`, `h3c_comware`, `hp_comware`, `hillstone_stoneos`, `juniper_junos`, `array`, `arista_eos`, `aruba_aoscx`, `cisco_asa`, `cisco_nxos`, `dell_os10`, `fortinet`, `paloalto_panos`, `topsec`, `venustech`, `dptech`, `chaitin`, `qianxin`, `maipu`, `ruijie_os`, `zte_zxros`, `checkpoint_gaia`
- Servers: `linux`

**Mode Naming Recommendation:**
When you create or customize a device profile, prefer reusing established mode names such as `Login`, `Enable`, and `Config` whenever the device semantics match those states.

Benefits of following these names:

- Keeps `exec --mode`, workflow step `run.mode`, and interactive command `mode` values consistent across vendors.
- Makes examples, templates, and operator habits easier to reuse without remembering profile-specific naming differences.
- Makes default-mode fallback and mode validation behavior easier to understand when switching between built-in and custom profiles.
- Reduces surprise when reading recordings, tx results, orchestration plans, or troubleshooting mode-related failures.

**List Available Profiles:**

```bash
rauto profile list
```

**Autodetect a Profile:**
The default profile is `autodetect`, so normal execution resolves the actual built-in profile before running commands. You can also probe a device explicitly:

```bash
rauto profile autodetect \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

Use `-v` to print ranked candidate summaries, or `-vv` to include the full debug report:

```bash
rauto profile autodetect -v --host 192.168.1.1 --credential network-admin
rauto profile autodetect -vv --host 192.168.1.1 --credential network-admin
```

When normal execution uses autodetect, the detected profile controls mode validation and default-mode fallback. Autodetect does not infer command mode from the command text; use `exec --mode <mode>` when a command must run in a specific state such as `Enable`, `Config`, or `Shell`. You can also pass comma- or pipe-separated candidates, for example `--mode Root,User`, when a command is valid in more than one state.
Successful autodetect results are cached locally by `host:port` in the runtime database, so later connections to the same target can reuse the detected profile instead of probing again unless you explicitly override the profile.
For Linux targets without an explicit `--linux-shell-flavor`, autodetect probes the shell's exit-status syntax and selects fish-compatible handling when needed. Cached Linux profiles are reprobed when their shell flavor is not known.
For TextFSM parsing, `rauto` will infer a matching NTC platform from the resolved device profile when `--parse-textfsm` is enabled.

**Using a Specific Profile:**
Use `--device-profile` when you want to bypass autodetect. For example, to select the Huawei profile:

```bash
rauto exec --template show_ver.j2 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --device-profile huawei
```

**Using the Linux profile:**

```bash
rauto exec "systemctl status sshd" \
    --host 192.168.1.10 \
    --credential linux-admin \
    --ssh-port 22 \
    --device-profile linux
```

**Custom Device Profile:**
Custom device profiles are stored in SQLite and managed through `rauto device` or the Web UI.

Use it after creating or copying a custom profile:

```bash
rauto exec "show ver" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --device-profile custom_cisco
```

**Useful profile management commands:**

```bash
rauto profile list
rauto profile autodetect --host 192.168.1.1 --credential network-admin
rauto profile autodetect -v --host 192.168.1.1 --credential network-admin
rauto profile show cisco_ios
rauto profile show linux
rauto profile copy-builtin cisco_ios my_cisco
rauto profile delete-custom my_cisco
rauto device test \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

Notes:

- `rauto profile list` includes the `autodetect` pseudo-profile, current built-in profiles exposed by `rneter`, and custom profiles stored in SQLite.
- `rauto profile show <builtin>` and `rauto profile copy-builtin <builtin> <custom>` both use the current built-in handler configs exported by `rneter`.

### Web Console

Start the built-in web service and open the visual console in your browser:

```bash
rauto web \
    --bind 127.0.0.1 \
    --port 3000
```

Then visit `http://127.0.0.1:3000` and enter the Web password. On the first
`rauto web` startup, rauto generates a random password, prints it once in the
terminal, and stores it in `~/.rauto/config.toml`:

```toml
[web]
password = "generated-password"
```

The config file is created with owner-only permissions on Unix. Keep the
password private; edit `web.password` while the service is stopped to replace
it. Existing browser sessions are in memory and are cleared when rauto restarts.

Web assets are embedded into the binary at build time.  
For released binaries, users only need to run the executable (no extra `static/` files required at runtime).

The web frontend is built with Svelte 5.

When building from source, run `npm run web:build` before compiling the Rust binary. It validates frontend structure, i18n keys, Svelte diagnostics, and then builds the embedded assets.

```bash
npm run frontend:build  # build only the Svelte dashboard entry
npm run web:build       # validate and build embedded web dashboard assets
```

Web console key capabilities:

- Manage reusable device credentials in the standalone `Credential Management` page. Password values are never returned to the browser after saving.
- Manage saved connections in UI: add, load, update, delete, and inspect details.
- Run one command or one interactive command across many saved connections, groups, or labels under the `Batch` tab of `Command Delivery` or `Interactive`, with per-device result cards and a concurrency control.
- Select a credential for saved and temporary connections instead of entering authentication fields on each connection.
- Download a CSV import template and import saved connections from CSV / Excel in UI.
- Choose SSH security profile in UI connection defaults and saved connections: `secure`, `balanced`, or `legacy-compatible`.
- Run commands, interactive commands, tx blocks, tx workflows, and orchestration from `Operations`.
- The command workbench accepts manual content or displays a read-only rendered preview of a saved command template, with its variable inputs above the commands. Variable inspection uses Jinja syntax and scopes, including filters, conditions, loops, macros, and indexing; object and array inputs can use the JSON field type. It inspects the selected template's source, without expanding referenced templates or computed field names.
- Manual and imported commands share `{{var}}` inputs, rendered preview, TextFSM parsing, and multiline submission controls; the execution page never overwrites the saved template.
- Manage profiles, command templates, and interactive command templates in `Template Manager`.
- Organize saved connections in `Device Management` with groups and labels (web-only management UI).
- Track and inspect async task runs in `Task Center` (status, events, artifacts, recordings).
- Use `SFTP Upload` as a dedicated page for direct file uploads to SSH hosts with an `sftp` subsystem. The Web API only reads upload sources from `RAUTO_HOME/uploads` (default `~/.rauto/uploads`).
- Manage command blacklist patterns in UI: add/delete/check `*` wildcard rules before execution.
- Manage data backups in UI under `RAUTO_HOME/backups`; the Web API does not accept arbitrary host output or restore paths.
- Diagnose a profile state machine from the **Diagnose** button in the profile detail view; results open in a dialog with visualized fields.
- Switch Chinese/English in UI.
- Record execution sessions and replay recorded outputs in browser (list events or replay by command/mode).

#### Agent Mode

Use `rauto web` for a standalone local workbench. For remote task execution,
`rauto agent` opens an outbound gRPC channel, sends heartbeats and reports device
inventory. The local API listens on `127.0.0.1:8123` by default. Binding outside
loopback requires `--agent-token`. See [Agent control](docs/en/agent-control.md)
for startup options and task limits.

### Template Storage Commands

```bash
rauto exec template list
rauto exec template show show_version.j2
rauto exec template delete show_version.j2
```

### Device Credentials

Device credentials are reusable authentication records shared by saved and temporary connections. Manage them from the standalone **Credential Management** page in the Web UI or through `GET/POST /api/credentials`, `POST /api/credentials/import`, and `GET/PUT/DELETE /api/credentials/{id}`.

The examples below assume that credentials named `network-admin` and `linux-admin` have already been created.

Each credential contains:

- A unique name using only letters, numbers, `_`, `.`, and `-`.
- A required SSH username and one authentication method: password, encrypted inline private key, private-key file path, or SSH agent.
- An optional Enable stage with a password; when enabled without a password, rauto submits Enter at the prompt.

Passwords, inline private keys, and private-key passphrases are encrypted before being stored in `~/.rauto/rauto.db`. The master key normally resides in the OS keyring. On the first encrypted write, a new deployment without a Linux session bus or a macOS default user keychain (`-25307`) can initialize a private `keys/master.key` under `RAUTO_HOME` (default `~/.rauto`). Existing file deployments keep using their verified key. A locked or inaccessible keyring never triggers a replacement key. The database retains an encrypted verification record, so keep the matching key when rotating credentials. `RAUTO_HOME` isolates files and SQLite, not the OS user's keyring.

Private-key file credentials store the path and load the key when connecting, while SSH-agent credentials use the agent available to the rauto process. Ordinary Web, Agent, and CLI queries return only metadata and secret-presence flags. Only `--allow-credential-secret-export` lets Web managers retrieve plaintext authentication material through a dedicated sync endpoint. Full session recordings redact configured authentication and Enable secrets before storing or broadcasting events. A credential referenced by one or more connections cannot be deleted until those references are removed.

Manage credentials from the CLI:

```bash
# Add: prompts for the login username and password
rauto credential add network-admin

# Other rneter authentication methods
rauto credential add linux-key --login-username root --auth-type private-key --private-key ~/.ssh/id_ed25519
rauto credential add linux-key-file --login-username root --auth-type private-key-file --private-key-file /run/secrets/id_ed25519
rauto credential add automation-agent --login-username automation --auth-type agent

# Query
rauto credential list
rauto credential show network-admin

# Update metadata or Enable handling
rauto credential update network-admin --name network-ops
rauto credential update network-ops --enable
# Interactive update: an enabled stage with a blank password submits Enter
rauto credential update network-ops

# Bulk import from CSV or Excel; add --json for a machine-readable report
rauto credential import ./credentials.csv

# Delete (referenced credentials are rejected)
rauto credential delete network-ops
```

`credential add` and `credential update` accept `--auth-type password|private-key|private-key-file|agent`, along with `--login-secret`, `--private-key`, `--private-key-file`, `--passphrase`, `--enable-secret`, and `--json`. `--private-key` reads and encrypts the file contents during the save; `--private-key-file` stores a path that rneter reads at connection time. Omit a password login secret to enter it through the secure prompt. Interactive `credential add` also asks whether to configure Enable mode and securely prompts for its optional password. Use `rauto credential --help` for the complete option list.

Credential import accepts `.csv`, `.xlsx`, `.xls`, `.xlsm`, and `.xlsb` files. It uses name-based upsert: blank authentication fields preserve existing values when the authentication type is unchanged, while a blank `enable_secret` clears the saved Enable secret. Columns include `auth_type`, `login_secret`, `private_key`, `private_key_path`, and `passphrase`. New credentials require `name`, `login_username`, and the fields required by their authentication type. When `enable_enabled` is true, rauto enters the Enable stage and submits the secret, or presses Enter when the secret is blank. Boolean columns accept `true/false`, `1/0`, `yes/no`, or `是/否`.

```csv
name,login_username,auth_type,login_secret,private_key,private_key_path,passphrase,enable_secret,enable_enabled
network-admin,admin,password,replace-with-login-secret,,,,replace-with-enable-secret,true
linux-key-file,root,private_key_file,,,/run/secrets/id_ed25519,,,false
```

Download the starter file from the Web UI import dialog, or use [templates/examples/credential-import-template-en.csv](templates/examples/credential-import-template-en.csv) and [templates/examples/credential-import-template-zh.csv](templates/examples/credential-import-template-zh.csv). The source file contains plaintext secrets; protect or remove it after import. Import reports contain only row numbers, names, counts, and validation errors, never secret values.

For direct CLI targets, pass the credential name or stable ID:

```bash
rauto device test \
    --host 192.168.1.1 \
    --credential network-admin

rauto exec "show version" \
    --host 192.168.1.1 \
    --credential network-admin
```

### Saved Connection Profiles

You can save and reuse connection settings by name:

```bash
# Add/update a profile directly from CLI args
rauto device add lab1 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --ssh-security balanced \
    --device-profile cisco_ios

# Reuse the saved profile
rauto exec "show version" --device lab1

# Save current effective connection after a successful run
rauto device test \
    --device lab1 \
    --save-device lab1_backup

# Manage saved profiles
rauto device list
rauto device list --json
rauto device show lab1
rauto device show lab1 --json
rauto device delete lab1
rauto session list lab1 --limit 20
```

Credential behavior:

- Saved connections store only a `credential_id` reference; they do not duplicate usernames, login passwords, or Enable passwords.
- `--save-device` (used in `exec` and `device test`) saves the effective credential reference together with the connection settings.
- Passing `--credential <name-or-id>` on a direct target selects that reusable credential. A saved connection automatically resolves its stored credential.
- A connection must reference a valid credential before test, autodetect, or execution.
- `device test` and the Web/gRPC connection test check SSH login and the device prompt in an independent session. They skip Enable and session hooks, even when an Enable password is configured. Autodetection can still send profile probes. A successful test does not verify privileged commands.
- `--ssh-security <secure|balanced|legacy-compatible>` controls SSH algorithm compatibility and is also stored in saved connections. When omitted, rauto uses `legacy-compatible` for the broadest device compatibility.
- `--linux-shell-flavor <posix|fish>` controls Linux shell exit-code parsing strategy (`posix` also accepts `bash` alias).

Bulk import:

```bash
# Import saved connections from CSV
rauto device import ./devices.csv

# Import saved connections from Excel
rauto device import ./devices.xlsx
```

Supported file types:

- `.csv`
- `.xlsx`
- `.xls`
- `.xlsm`
- `.xlsb`

Recommended headers:

```csv
name,host,credential,port,connect_timeout_secs,device_model,serial_number,software_version,ssh_security,linux_shell_flavor,device_profile
core-sw-01,192.168.1.1,network-admin,22,30,C9300,FOC00123456,17.9.4,balanced,,cisco_ios
linux-jump-01,192.168.1.10,linux-admin,22,30,,,,secure,posix,linux
```

Notes:

- If `name` is omitted, `rauto` derives a saved-connection name from `host`.
- Import uses upsert semantics by connection name.
- `serial_number` is optional. Leaving it blank or omitting the column preserves an existing serial number. Use text cells in spreadsheets to keep leading zeros.
- The `credential` column contains an existing unique credential name. Import does not create credentials, and an unknown name produces a row-level error.
- If an existing connection row omits `credential`, its current credential reference is preserved. A new connection must provide a credential.
- In the Web UI, use `Device Management -> Download Template` to get a starter CSV file.
- Sample files are also included in the repository:
- [templates/examples/connection-import-template-en.csv](templates/examples/connection-import-template-en.csv)
- [templates/examples/connection-import-template-zh.csv](templates/examples/connection-import-template-zh.csv)

### Device Discovery

Discover SSH devices without starting the Web service. The CLI uses the same scanner and latest persisted result as the Web console:

```bash
# Use the global credential as the default probe credential
rauto device discover 192.168.60.0/24 --credential network-admin

# Try multiple credentials and SSH ports, and display every result
rauto device discover 192.168.60.0/24 \
    --probe-credential network-admin \
    --probe-credential fallback-admin \
    --port 22,2222 \
    --status all

# Emit only devices that already have a saved connection as JSON
rauto device discover 192.168.60.0/24 \
    --credential network-admin \
    --status existing \
    --json

# Save every newly identified device immediately after the scan
rauto device discover 192.168.60.0/24 \
    --credential network-admin \
    --auto-save

# Query the latest discovery snapshot without starting another scan
rauto device discover list \
    --status identified \
    --profile fortinet,linux \
    --port 22,2222 \
    --search branch

# Save all matching identified devices, or select explicit endpoints
rauto device discover save --profile fortinet
rauto device discover save 192.168.60.98:22 \
    --device-name branch-fw
```

Targets may be individual IP addresses, CIDRs, or last-octet ranges such as `192.168.2.10-30`. Multiple target arguments can be supplied in one run. A run accepts at most 4,096 unique addresses, 16 ports, and 3 probe credentials. Use `--concurrency`, `--tcp-timeout-ms`, and `--probe-timeout-secs` to tune larger or slower networks.

Use `--credential` for one probe credential. Supplying one or more `--probe-credential` values overrides `--credential`; repeated probe credentials are tried in the order provided.

The default `--status identified` output contains only newly identified devices and excludes endpoints already represented by saved connections. Other filters are `all`, `existing`, `imported`, `reachable`, `failed`, `not-ssh`, `probe-failed`, `unreachable`, and `cancelled`. A successful TCP connection alone is not classified as SSH reachable: rauto must receive a valid SSH identification line before trying credentials and device-profile detection.

On an interactive terminal, the CLI displays a live progress bar and opens a TUI after scanning. Newly identified devices are selected by default; existing connections, imported devices, and failed results cannot be selected. Use the following keys to review and save results:

| Key                                 | Action                                                       |
| ----------------------------------- | ------------------------------------------------------------ |
| `Up` / `Down` or `j` / `k`          | Move through results                                         |
| `Space`                             | Select or clear the current device                           |
| `a`                                 | Select or clear all importable devices in the current filter |
| `f` / `Shift+f` or `Right` / `Left` | Cycle status filters                                         |
| `/`                                 | Search hosts, ports, profiles, models, versions, and errors  |
| `e`                                 | Edit the selected device's connection name                   |
| `s`                                 | Save selected devices as connections                         |
| `q` or `Ctrl+C`                     | Exit the TUI                                                 |

Use `--no-tui` to keep the progress bar but print the filtered tabular result instead. `--json` disables both the progress bar and TUI so stdout remains machine-readable; it can be redirected or piped safely. JSON result `status` values use the same derived states as filtering and the TUI, so imported and existing connections are reported as `imported` and `existing`. A non-interactive stdin/stdout also falls back to plain output automatically.

Use `rauto device discover list` to read the latest persisted snapshot without scanning again. It supports `--status`, repeatable or comma-separated `--profile` and `--port` filters, `--search`, and `--json`. Use `rauto device discover save` to save every matching newly identified device; optional host or `host:port` arguments restrict the operation to explicit endpoints. Default connection names combine the detected platform and IP address, for example `cisco_ios-192_168_60_98`; nonstandard SSH ports are appended to avoid endpoint collisions. `--device-name` is available when exactly one device matches, while `--overwrite` allows replacing an existing connection with that name.

The latest run and its results are stored in SQLite and appear in the Web console. Starting another scan replaces the previous discovery run, its results, and its Task Center entry; saved device connections are not removed. A second scan cannot start while the current one is active. Saving from the TUI, `device discover save`, and `device discover --auto-save` all use the same duplicate-endpoint, credential, and connection-name validation as the Web console. Press `Ctrl+C` during scanning to request cancellation of the active run.

### Backup & Restore

Stop the service and other rauto processes before restoring a database or replacing the data directory. Run `rauto backup restore` with the same `RAUTO_HOME`. Online restore only supports merging archives without SQLite files or a master key. Other restores return HTTP 409 before changing live data.

Backup creation takes a consistent SQLite snapshot, including committed WAL changes. Stop writers first if other files must match the exact same instant. Archives are published after compression finishes. Generated names never overwrite an earlier backup; an explicit archive path replaces that archive on success. Inside `RAUTO_HOME`, use a `.gz` filename.

Creation and restore both check the staged file key, if present, against the database's verification record or encrypted history without accessing the OS keyring. A mismatch prevents publication or installation. Restore also verifies the gzip checksum and checks and upgrades the staged database. `--replace` requires a valid rauto database and refuses to remove an existing file key when the archive has none. Keep a separate backup before restoring; rollback on file errors cannot protect against a power loss during installation.

Backups include `rauto.db`, credential ciphertext, templates and runtime files, including `keys/master.key` when present. Protect the archive accordingly. Backups do not export the OS keyring key. After a restore, recover access to the original key before using encrypted credentials or workflow snapshots. Do not generate a replacement or overwrite existing data.

```bash
# Create backup to default path: ~/.rauto/backups/rauto-backup-<timestamp>.tar.gz
rauto backup create

# Create backup to custom output path
rauto backup create --output ./rauto-backup.tar.gz

# List default backup archives
rauto backup list

# Restore archive (merge into current ~/.rauto)
rauto backup restore ./rauto-backup.tar.gz

# Restore archive and replace current ~/.rauto data first
rauto backup restore ./rauto-backup.tar.gz --replace
```

### Command Blacklist

Use a global blacklist to reject commands before they are sent from CLI or Web execution paths (`exec`, template execute, `interactive`, `tx`, `tx-workflow`, `orchestrate`).

```bash
# List current patterns
rauto blacklist list

# Add blocked patterns
rauto blacklist add "write erase"
rauto blacklist add "reload*"
rauto blacklist add "format *"

# Check one command against the blacklist
rauto blacklist check "reload in 5"

# Remove a pattern
rauto blacklist delete "reload*"
```

Notes:

- `*` matches any character sequence, including spaces.
- Matching is case-insensitive and applies to the full command text.
- Blacklist data is stored in `~/.rauto/rauto.db`.

### Transaction Block

A transaction block defines ordered steps and their rollback policy inside a
transaction workflow. Execute a single block by placing it in the workflow's
`blocks` array and running `rauto tx-workflow`. The Web block editor uses the same
workflow execution path. Saved block templates remain reusable within workflows.

### Transaction Workflow

```bash
# Visualize workflow structure in terminal (ANSI colors enabled by default)
# Disable colors with: NO_COLOR=1
rauto tx-workflow ./workflow.json --view

# Execute a workflow from JSON
rauto tx-workflow ./workflow.json \
    --host 192.168.1.1 \
    --credential network-admin

# Dry-run: print workflow plan and exit
rauto tx-workflow ./workflow.json --dry-run

# Dry-run raw JSON
rauto tx-workflow ./workflow.json --dry-run --json
```

**Transaction workflow JSON example**

```json
{
  "name": "fw-policy-publish",
  "fail_fast": true,
  "blocks": [
    {
      "name": "addr-objects",
      "fail_fast": true,
      "rollback_policy": "per_step",
      "steps": [
        {
          "run": {
            "kind": "command",
            "mode": "Config",
            "command": "address-book global address WEB01 10.0.10.1/32",
            "timeout": 10
          },
          "rollback": {
            "kind": "command",
            "mode": "Config",
            "command": "delete address-book global address WEB01",
            "timeout": 10
          }
        }
      ]
    },
    {
      "name": "policy",
      "fail_fast": true,
      "rollback_policy": {
        "whole_resource": {
          "rollback": {
            "kind": "command",
            "mode": "Config",
            "command": "delete security policies from-zone trust to-zone untrust policy allow-web",
            "timeout": 10
          }
        }
      },
      "steps": [
        {
          "run": {
            "kind": "command",
            "mode": "Config",
            "command": "set security policies from-zone trust to-zone untrust policy allow-web match source-address WEB01",
            "timeout": 10
          },
          "rollback": null
        }
      ]
    }
  ]
}
```

Ready-to-edit sample files:

- [templates/examples/core-vlan-workflow.json](templates/examples/core-vlan-workflow.json)

Advanced sample files:

- [templates/examples/fabric-change-workflow.json](templates/examples/fabric-change-workflow.json)

#### Loops and conditional branches

Use `loop` and `choice` in a workflow's `blocks` or inside a block's `steps`.
Use the same key for the loop body and each branch. Controls in `steps` keep
the commands and their rollbacks in one transaction block.

Save this workflow as `inspect.json`. It generates one command for each port
marked for inspection.

```json
{
  "name": "inspect-ports",
  "fail_fast": true,
  "blocks": [{
    "name": "inspect",
    "fail_fast": true,
    "rollback_policy": "none",
    "steps": [{
      "kind": "loop",
      "iterations": "vars.ports",
      "item_variable": "port",
      "steps": [{
        "kind": "choice",
        "branches": [{
          "condition": "port.inspect",
          "steps": [{
            "run": { "kind": "command", "mode": "Enable", "command": "show interfaces {{ port.name }}" }
          }]
        }]
      }]
    }]
  }]
}
```

```sh
rauto tx-workflow inspect.json --vars-json '{"ports":[{"name":"Gi0/1","inspect":true},{"name":"Gi0/2","inspect":false}]}' --dry-run --json
```

The preview contains only `show interfaces Gi0/1`. rauto evaluates `iterations`
and `condition` as MiniJinja expressions without `{{ }}` before device execution.
Expressions can use variables and connection context, but cannot read command output.

- `iterations` accepts a list or a nonnegative integer. A count of `"3"` yields 0, 1, 2. `item_variable` defaults to `item`. In this example, `port` and `vars.port` refer to the same item. `loop.index` starts at 1 and `loop.index0` at 0. Nested loops restore the outer scope on exit.
- `choice` evaluates boolean conditions in order and renders only the first matching branch. If none match, it renders the optional `else` array.
- Both levels share a nesting limit of 16 and a budget of 1,000 visited nodes, iterations and condition checks combined. Expansion must leave at least one block and at least one command in each block.
- For `whole_resource` rollback, `trigger_step_index` is a zero-based index into the original `steps` array. A control triggers rollback eligibility when its last expanded command succeeds. A trigger that expands to no commands is invalid.

### Multi-device Orchestration

```bash
# Preview orchestration structure in terminal
rauto orchestrate ./orchestration.json --view

# Dry-run: print normalized plan and exit
rauto orchestrate ./orchestration.json --dry-run

# Execute a multi-device plan
rauto orchestrate ./orchestration.json --record-level full

# Print execution result as JSON
rauto orchestrate ./orchestration.json --json
```

**Orchestration plan JSON example**

```json
{
  "name": "campus-vlan-rollout",
  "fail_fast": true,
  "rollback_on_stage_failure": true,
  "rollback_completed_stages_on_failure": false,
  "stages": [
    {
      "name": "core",
      "strategy": "serial",
      "jobs": [
        {
          "name": "core-workflow",
          "strategy": "serial",
          "targets": ["core-01", "core-02"],
          "action": {
            "kind": "tx_workflow",
            "workflow_template_name": "core-vlan"
          }
        }
      ]
    },
    {
      "name": "access",
      "strategy": "parallel",
      "max_parallel": 2,
      "jobs": [
        {
          "name": "access-rollout",
          "strategy": "parallel",
          "max_parallel": 10,
          "targets": ["sw-01", "sw-02"],
          "action": {
            "kind": "tx_workflow",
            "workflow_template_name": "access-vlan"
          }
        }
      ]
    }
  ]
}
```

Every `targets` entry must be the name of a saved connection. Inline target
objects and per-job connection overrides are rejected; use saved connection
properties and vars instead.

Set `rollback_on_stage_failure=true` when a failed target in one stage should trigger
compensation rollback for other successful targets in that same stage. Set
`rollback_completed_stages_on_failure=true` when a later-stage failure should also
compensate successful targets from earlier completed stages in reverse stage order.

**Saved device group example**

```json
{
  "name": "campus-vlan-rollout",
  "stages": [
    {
      "name": "core",
      "strategy": "serial",
      "jobs": [
        {
          "name": "core-workflow",
          "strategy": "serial",
          "target_groups": ["core"],
          "action": {
            "kind": "tx_workflow",
            "workflow_template_name": "core-vlan"
          }
        }
      ]
    },
    {
      "name": "access",
      "strategy": "serial",
      "jobs": [
        {
          "name": "access-rollout",
          "strategy": "parallel",
          "max_parallel": 20,
          "target_groups": ["access"],
          "action": {
            "kind": "tx_workflow",
            "workflow_template_name": "access-vlan"
          }
        }
      ]
    }
  ]
}
```

The `core` and `access` groups must already exist in rauto. Manage their saved
connection membership in the Web workbench or with `rauto inventory group`.

Ready-to-edit sample files:

- [templates/examples/campus-vlan-orchestration.json](templates/examples/campus-vlan-orchestration.json)

Advanced sample files:

- [templates/examples/fabric-advanced-orchestration.json](templates/examples/fabric-advanced-orchestration.json)
- [templates/examples/linux-image-rollout-orchestration.json](templates/examples/linux-image-rollout-orchestration.json)
- [templates/examples/linux-image-export-and-transfer-workflow.json](templates/examples/linux-image-export-and-transfer-workflow.json)
- [templates/examples/linux-image-export-and-transfer-with-password-scp-workflow.json](templates/examples/linux-image-export-and-transfer-with-password-scp-workflow.json)
- [templates/examples/linux-image-load-and-restart-workflow.json](templates/examples/linux-image-load-and-restart-workflow.json)

Notes:

- `stage.jobs` defines executable units in a stage; each job has its own `targets`/`target_groups` and `action`.
- `stage.strategy` / `stage.max_parallel` controls job-level concurrency; `job.strategy` / `job.max_parallel` controls target-level concurrency.
- `targets` must reference saved connections by name.
- `target_groups` selects persisted rauto device groups; `target_tags` selects saved connection labels. Multiple groups and labels use union semantics.
- Group and label matches are deduplicated by saved connection name.
- `tx_workflow` jobs support exactly one source:
  - inline `workflow`
  - saved `workflow_template_name` with optional `workflow_vars`
- Multi-device orchestration is available in both Web UI and CLI.

### Reusable Execution Templates

`rauto` now supports saving execution JSON as reusable SQLite-backed templates,
and rendering template variables before execution:

- `tx block templates`: `/api/tx-block-templates`
- `tx workflow templates`: `/api/tx-workflow-templates`
- `orchestration templates`: `/api/orchestration-templates`

For each of these paths, `GET {path}/{name}` returns `name`, `content` and
`vars_schema`. To inspect an unsaved draft, send `POST {path}/inspect` with
`{"content":"{\"fail_fast\":\"{{ vars.stop }}\"}"}`. The response contains
`vars_schema` only, with `stop` inferred as a required `boolean`. Inspection
uses the same Web permissions as template access and never saves or executes the draft.

Fields follow first use in the JSON source. The scanner includes bare loop and
choice expressions, but excludes local bindings, implicit connection fields and
the contents of referenced templates. Use `vars.host` to request explicit input.
`vars['site.name']` requests one literal key, while `vars.site.name` requests a
JSON object named `site`. A `default` on a nested field does not make the parent
optional. Only inputs protected by `default` at every use are optional. Types are hints:
send actual JSON values (for example, an array or integer for loop iterations).
No inputs yields `[]`. Saved templates with invalid syntax remain readable with
`vars_schema: []`; use `/inspect` for an HTTP 400 diagnostic.

Execution APIs support template-based inputs (inline JSON / saved template name / template content):

- `POST /api/tx/workflow`:
  - `workflow_template_name`
  - `workflow_template_content`
  - `workflow_vars`

`workflow_template_name` or `workflow_template_content` can be used without an inline `workflow` body. The template is loaded and rendered by rauto before execution.
- `POST /api/orchestrate`:
  - `plan_template_name`
  - `plan_template_content`
  - `plan_vars`

Within `workflow.blocks`, use `tx_block_template_name` or `tx_block_template_content`
with `tx_block_template_vars` to reference a reusable block template.

CLI template management lives under the execution command:

```bash
rauto tx-workflow template list
rauto tx-workflow template show workflow-rollout
rauto tx-workflow template create workflow-rollout --file ./workflow-template.json
rauto tx-workflow template update workflow-rollout --file ./workflow-template.json
rauto tx-workflow template delete workflow-rollout

rauto orchestrate template list
rauto orchestrate template show campus-rollout
rauto orchestrate template create campus-rollout --file ./orchestration-template.json
rauto orchestrate template update campus-rollout --file ./orchestration-template.json
rauto orchestrate template delete campus-rollout
```

Template execution:

```bash
rauto tx-workflow --template workflow-rollout --vars ./workflow-vars.json --dry-run
rauto orchestrate --template campus-rollout --vars-json '{"site":"dc-a"}' --view
```

Template rendering context:

- `vars`: request-level `*_vars`
- `connection`: resolved single-target runtime connection data (host/username/password/port/device_profile, etc.); credentials are resolved only in memory, and for saved connections `connection.saved` contains metadata
- `defaults`: global default connection settings (for orchestration rendering)
- `now`: current time (`rfc3339` / `timestamp_ms`)
- Top-level shorthand is available: `{{ peer_host }}` resolves from request vars first, then falls back to current target connection params.
- Direct connection object refs are supported in template strings: `{{ edge94.host }}`, `{{ edge94.password }}`, `{{ edge94.vars.site }}`.

The runtime template context can still expose `username`, `password`, and `enable_password` when an interactive or execution template explicitly needs them, but those values are resolved from the selected device credential and are never persisted in the connection record.

Any string field can use minijinja syntax, for example:

```json
{
  "command": "scp /tmp/{{ image_file }} {{ edge94.username }}@{{ edge94.host }}:/tmp/{{ image_file }}"
}
```

Web UI (`Operations -> Orchestrated Delivery`) now includes dedicated runtime vars inputs for:

- `Tx Workflow`: `workflow_vars`
- `Orchestration`: `plan_vars`

### Inventory CLI

There is no separate inventory target-record layer anymore.

Saved connections are the inventory target source of truth (including `enabled`, `labels`,
and connection `vars`). Inventory CLI focuses on membership-only device-group management.

Manage groups:

```bash
rauto inventory group list
rauto inventory group show access --json
rauto inventory group upsert access --file ./group-access.json
rauto inventory group delete access
```

Group JSON shape:

```json
{
  "description": "Campus access switches",
  "hosts": ["edge-sw-01", "edge-sw-02"]
}
```

The positional group name is authoritative; `upsert` does not require a duplicate `name` field in the JSON body.

## Directory Structure

The Rust backend is a single Cargo package. Code under `src/domain/` owns domain
models and rules, while `src/infrastructure/` and `src/interfaces/` contain
persistence and transport adapters.

By default, `rauto` stores runtime data under `~/.rauto/`.

Default runtime data:

- `~/.rauto/rauto.db` (saved connections, device credential metadata/ciphertext, history recordings, blacklist patterns, custom device profiles, managed command templates)
- `~/.rauto/backups` (backup archives)
- `~/.rauto/uploads` (files staged for Web/API SFTP upload)
- `~/.rauto/keys` (private key files explicitly allowed for Web/API credentials)

These runtime directories are auto-created on startup.

```
~/.rauto
├── rauto.db                # SQLite runtime store
├── backups/                # Backup archives (*.tar.gz)
├── uploads/                # Web/API upload staging
└── keys/                   # Web/API private key files
```

## Configuration

Top-level help lists commands and the help/version options. Connection and execution options appear in the applicable command's `--help` and shell completions; explicitly supplied options outside that command's scope are rejected. Options are grouped and ordered by function: device, targets, input/execution, parsing/output, recording, retries, then help. Service, discovery, and management commands prioritize their own settings. Shared device options can be passed before or after subcommands. Templates and profiles are loaded from SQLite.

| Argument                        | Env Var                             | Description                                                                                       |
| ------------------------------- | ----------------------------------- | ------------------------------------------------------------------------------------------------- |
| `--device`                     | -                                   | Select a saved device by name (`-d`)                                                              |
| `--host`                        | -                                   | Device hostname or IP (`-H`)                                                                      |
| `--ssh-port`                    | -                                   | SSH port (default: 22)                                                                            |
| `--credential`                  | -                                   | Reusable device credential name or ID                                                             |
| `--device-profile`              | -                                   | Device type/profile (`-D`; default: `autodetect`; examples: `huawei`, `linux`, `fortinet`, `cisco_ios`) |
| `--linux-shell-flavor`          | -                                   | Linux shell flavor for exit-code capture: `posix` (`bash` alias) or `fish`                        |
| `--ssh-security`                | -                                   | SSH security profile (default: `legacy-compatible`): `secure`, `balanced`, `legacy-compatible`    |
| `--force-autodetect`            | -                                   | Ignore cached autodetect result and probe the target again                                        |
| `--save-device`                | -                                   | Save the effective device settings and credential reference under this name (`-S`, `--save`)       |
| `--session-retries`             | `RAUTO_SESSION_RETRIES`             | Retry transient failures for ordinary commands/flows (default: `0`)                               |
| `--retry-initial-backoff-ms`    | `RAUTO_RETRY_INITIAL_BACKOFF_MS`    | Initial retry delay in milliseconds (default: `200`)                                              |
| `--retry-max-backoff-ms`        | `RAUTO_RETRY_MAX_BACKOFF_MS`        | Maximum exponential retry delay in milliseconds (default: `2000`)                                 |
| `--retry-authentication-errors` | `RAUTO_RETRY_AUTHENTICATION_ERRORS` | Also retry authentication rejections (default: off)                                               |

Common shorthand aliases:

- Connection: `-H/--host`, `--credential`, `-P/--ssh-port`, `-D/--device-profile`, `-d/--device`, `-S/--save-device`
- Interactive: `-t/--template`, `-f/--file`, `-v/--vars`, `-r/--record-file`, `-l/--record-level`
- Exec: `-m/--mode`, `-t/--template`, `-v/--vars`, `-r/--record-file`, `-l/--record-level`
- Show: `-m/--mode`, `-r/--record-file`, `-l/--record-level`
- Tx workflow: `-t/--template`, `-v/--vars`, `-r/--record-file`, `-l/--record-level`

Common command-specific options:

- `exec --mode <mode>` / `exec -m <mode>`: Execute a raw command in a specific mode such as `Enable`, `Config`, or `Shell`; comma/pipe-separated candidates such as `Enable,Config` are also accepted.
- `exec` without `--mode`: Use the selected profile's `default_mode`; this is not inferred from command text such as `show ...` or `interface ...`.
- `show <object>`: Execute a built-in show object such as `version`, `interfaces`, `route`, or `arp`.
- `show --list`: List available show objects. Pass `--device-profile` to narrow the list.
- `show --no-parse`: Disable the default TextFSM parsing and print raw output only.
- `show --print-command`: Print the resolved device command before execution.
- `show object set/list/delete`: Manage profile-specific custom show objects saved in SQLite. Custom objects override bundled show mappings for the same profile and object.
- `--force-autodetect`: Bypass the local `host:port` autodetect cache, probe again, and refresh the cached profile. Useful when the device behind an existing IP/port has changed.
- `--session-retries <N>`: Retry transient connection, initialization, transport, and channel-disconnect failures for ordinary commands and interactive commands. Backoff starts at `--retry-initial-backoff-ms` and doubles up to `--retry-max-backoff-ms`.
- Retries are disabled by default and have at-least-once semantics: a device may apply a command before the connection drops. Enable them only for commands that are safe to repeat. Transactions, workflows, and uploads are not automatically retried. Authentication rejections are excluded unless `--retry-authentication-errors` is explicitly set.
- `exec/interactive --parse-textfsm`: Enable TextFSM parsing for the command output. Without it, `rauto` skips TextFSM unless you provide a manual template.
- `exec/interactive --textfsm-template <path>`: Parse command output with a specific TextFSM template file. For `exec --template` and `interactive`, repeat this option to match templates by command order; the last template is reused for remaining commands.
- `show/exec/interactive --textfsm-strict-errors`: Keep TextFSM `-> Error` rules instead of filtering them before parsing.
- `show/exec/interactive --textfsm-excel <file.xlsx>`: Export successful TextFSM parsed rows to Excel.
- `textfsm template ...`: Manage custom TextFSM templates saved in SQLite.
- `textfsm mapping ...`: Manage custom `(device profile, command) -> TextFSM template` mappings. These mappings have higher priority than bundled NTC templates when parsing is enabled and no explicit template file is provided.
- `exec --template <name> --vars <file>`: Load JSON variables for a stored command template.
- `interactive --template <name>` / `interactive -t <name>`: Run a saved interactive command template.
- `interactive --file <path>` / `interactive -f <path>`: Run an ad-hoc interactive command template from a TOML file.
- `interactive --vars <file>` / `interactive -v <file>` / `interactive --vars-json <json>`: Provide file-based or inline JSON vars to an interactive command template.
- `template --dry-run`: Render the command template without executing it on the target.
- Workflow step `run.mode`: Set the execution mode for each operation.
- `tx-workflow --dry-run`: Print the planned workflow without executing it.

Recording-related options (command-specific):

- `exec/interactive/tx-workflow --record-file <path>` / `-r <path>`: Save recording JSONL after execution.
- `exec/interactive/tx-workflow --record-level <key-events-only|full>` / `-l <level>`: Recording granularity.
- `session`: Show the most recent saved session record.
- `session list [device] [--limit N] [--json]`: List saved records, newest first.
- `session show [record_id] [--device <name>] [--json|--raw]`: Show a record; when the ID is omitted, show the most recent matching record.
- `session delete <record_id> [--device <name>]`: Delete a saved record.
- `session replay [record_file] [--id <record_id>] [--device <name>] [--list]`: Inspect a saved database record or JSONL file.
- `session replay [record_file] [--id <record_id>] [--device <name>] --command <cmd> [--mode <mode>]`: Replay one command output.
- Replayed `SessionEvent::CommandOutput` entries may include `exit_code` for Linux shell flows.

## Template Syntax

`rauto` uses Minijinja, which is compatible with Jinja2.

**Example `configure_vlan.j2`:**

```jinja
conf t
{% for vlan in vlans %}
vlan {{ vlan.id }}
 name {{ vlan.name }}
{% endfor %}
end
```

**Example variables:**

```json
{
  "vlans": [
    { "id": 10, "name": "Marketing" },
    { "id": 20, "name": "Engineering" }
  ]
}
```

## Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

1. Fork the repository
2. Create your feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add some amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

## License

Apache License 2.0
