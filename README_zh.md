<div align="center">

<img src="frontend/public/favicon.svg" alt="rauto icon" width="112" />

# rauto

[English](README.md) | [简体中文](README_zh.md)

**AI 时代操控网络设备的双手**

[![Crates.io](https://img.shields.io/crates/v/rauto.svg)](https://crates.io/crates/rauto)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://www.apache.org/licenses/LICENSE-2.0)
[![官网](https://img.shields.io/badge/%E5%AE%98%E7%BD%91-rauto.top-0ea5e9?style=for-the-badge&logo=googlechrome&logoColor=white)](https://rauto.top)

[官网](https://rauto.top) · [English Documentation](README.md)

</div>

`rauto` 是一个用 Rust 编写的开箱即用的网络自动化工具集，提供 CLI、Web 和 agent API 三种操作入口，用于统一操作各类网络设备。它基于 [rneter](https://github.com/demohiiiii/rneter) 处理 SSH 会话连接，基于 [minijinja](https://github.com/mitsuhiko/minijinja) 实现命令模板渲染，为网络工程师、自动化开发者以及 AI 驱动的网络控制场景提供简单、高性能、可扩展的设备访问、事务执行和多设备编排能力。

## 快速开始

推荐使用一键安装脚本。Linux / macOS：

```bash
curl -fsSL https://raw.githubusercontent.com/demohiiiii/rauto/main/install.sh | sh
```

Windows PowerShell：

```powershell
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/demohiiiii/rauto/main/install.ps1')))
```

```bash
# 新增可复用凭证；命令会安全地询问登录信息和可选的 Enable 信息
rauto credential add network-admin

# 在 Linux 上查询通用对象；show 会映射命令和 mode，并解析输出
rauto show version --host 192.168.1.10 --credential network-admin

# 显式指定 profile，在网络设备上查询同一个对象
rauto show version --host 192.168.1.1 --credential network-admin --device-profile cisco_ios

# 使用 autodetect 时，这条命令按 Linux profile 的默认 User mode 执行
rauto exec "uname -a" --host 192.168.1.10 --credential network-admin

# 如果 SSH 登录后直接处于 root shell，需要显式指定 Root
# 否则切换到默认 User mode 时可能发送 exit 并断开连接
rauto exec "uname -a" --host 192.168.1.10 --credential network-admin --mode Root

# 网络设备通常有 Login、Enable 等 mode；exec 不会根据命令内容自动判断 mode
# 特权命令需指定 Enable；设备要求 Enable 密码时，还要在凭证中配置 Enable 密钥
rauto exec "show version" --host 192.168.1.1 --credential network-admin --device-profile cisco_ios --mode Enable

# 需要浏览器工作台时，启动 Web UI
rauto web --bind 127.0.0.1 --port 3000
```

## 目录导航

- [功能特性](#功能特性)
- [安装](#安装)
- [Rust 库与构建特性](#rust-库与构建特性)
  - [一键安装脚本（推荐）](#一键安装脚本推荐)
  - [二进制文件安装](#二进制文件安装)
  - [通过 Homebrew 安装（macOS）](#通过-homebrew-安装macos)
  - [通过-cratesio-安装](#通过-cratesio-安装)
  - [命令自动补全](#命令自动补全)
- [Skill](#skill)
- [使用方法](#使用方法)
  - [命令选型指南](#命令选型指南)
  - [自动选择执行方式](#自动选择执行方式)
  - [模板模式](#模板模式)
  - [直接执行](#直接执行)
  - [交互式命令模板](#交互式命令模板)
  - [SFTP-上传](#sftp-上传)
  - [配置抓取](#配置抓取)
  - [计划任务](#计划任务)
  - [设备配置模板](#设备配置模板)
  - [Web-控制台](#web-控制台)
    - [Agent-模式](#agent-模式)
  - [Template-存储管理命令](#template-存储管理命令)
  - [设备凭证](#设备凭证)
  - [已保存连接配置](#已保存连接配置)
  - [设备自动发现](#设备自动发现)
  - [数据备份与恢复](#数据备份与恢复)
  - [命令黑名单](#命令黑名单)
  - [事务块](#事务块)
  - [事务工作流](#事务工作流)
  - [多设备编排](#多设备编排)
  - [可复用执行模板](#可复用执行模板)
  - [Inventory-CLI](#inventory-cli)
- [目录结构](#目录结构)
- [配置选项](#配置选项)
- [模板语法](#模板语法)
- [贡献代码](#贡献代码)
- [许可证](#许可证)

## 功能特性

- **开箱即用的查询能力**：内置 show 对象、TextFSM 解析和 Excel 导出，Web 端支持单设备/多设备按对象查询，CLI 支持按连接名、分组和标签批量执行。
- **双层模板系统**：命令模板 (Jinja2) 与 设备配置模板 (TOML)。
- **智能连接处理**：使用 `rneter` 管理 SSH 会话状态。
- **Dry Run 支持**：在执行前预览命令。
- **变量注入**：从 JSON 文件加载变量。
- **可扩展性**：支持自定义 TOML 设备配置。
- **内置 Web 控制台**：通过 `rauto web` 启动浏览器页面。
- **内嵌静态资源**：发布二进制时前端资源已打包到可执行文件中。
- **可复用设备凭证**：支持通过 CLI、Web 和 API 增删改查共享认证记录，再由已保存连接或临时连接引用，避免重复保存敏感信息。
- **连接配置档复用**：支持按名称保存/加载连接参数。
- **SSH 设备自动发现**：支持扫描 IP、CIDR 或地址范围，验证 SSH 服务，通过可复用凭证识别设备 profile，并区分新设备和已有连接。
- **批量导入连接**：支持从 CSV / Excel 批量导入并按名称 upsert 已保存连接。
- **SSH 安全档位**：可按目标选择 `secure`、`balanced`、`legacy-compatible`；默认使用 `legacy-compatible`。
- **设备管理分组与标签**：支持用分组和标签组织已保存连接。
- **会话录制与回放**：支持将 SSH 会话录制为 JSONL 并离线回放。
- **可复用交互式命令模板**：支持把向导式 CLI 交互保存为可复用模板，用来执行设备侧文件传输、安装向导、功能确认等多步交互流程。
- **可复用执行模板**：支持把 tx block / workflow / orchestration JSON 保存为可复用模板，并在执行前渲染变量。
- **SFTP 上传**：支持将本地文件直接上传到暴露 `sftp` 子系统的 SSH 主机。
- **数据备份与恢复**：支持对 `~/.rauto` 运行数据做全量备份与恢复。
- **异步任务追踪**：可在 Web UI 中查看排队中、运行中、已完成任务的状态、事件、附件与录制。
- **[可复用定时器](docs/zh-CN/timers.md)** 让多个定时任务共用一套 Cron 表达式和时区设置。
- **[连接与凭证同步](docs/zh-CN/inventory-sync.md)** 让 Netterm 等终端工具按稳定 ID 跟踪连接。默认只同步元数据；可显式启用[完整凭证一键同步](docs/zh-CN/inventory-sync.md#完整凭证一键同步)。
- **[跳板机接入](docs/zh-CN/bastion.md)** 支持托管 SSH 终端和 TCP 隧道，默认关闭。托管终端默认在首次连接时保存主机密钥指纹，可用 `--bastion-strict-host-key` 要求预先配置信任记录。可额外启用共享终端，让命令、交互模板、工作流与编排复用当前 PTY，实时显示设备回显。
- **[只读 gRPC 预览](docs/zh-CN/integration-grpc.md)** 可在 `serve` 或 `web` 的同一端口显式开启三条清单 RPC，使用独立的限时集成令牌。
- **Agent 模式**支持通过 `rauto agent` 上报设备清单、接收任务并返回执行结果。
- **多设备编排执行（Web + CLI）**：支持基于计划文件对多台设备分阶段串行/并发执行，并复用现有 `tx` / `tx-workflow` 能力。
- **命令黑名单**：支持在命令真正下发前做全局拦截，并支持 `*` 通配符。
- **多目标并行执行**：`show`、`exec`、`interactive` 均支持按已保存连接、inventory 分组和标签扇出执行，受控并发（`--max-parallel`，默认 4），并在执行前完成全量预检。
- **配置抓取**支持按设备 profile 单独或批量抓取 `running` 和 `startup` 配置，按时间戳归档，并通过原文与规范化文本的 SHA-256 哈希检测配置漂移。

## 安装

### 一键安装脚本（推荐）

Linux / macOS：

```bash
curl -fsSL https://raw.githubusercontent.com/demohiiiii/rauto/main/install.sh | sh
```

Windows PowerShell：

```powershell
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/demohiiiii/rauto/main/install.ps1')))
```

### 二进制文件安装

从 [GitHub Releases](https://github.com/demohiiiii/rauto/releases) 下载对应平台的文件。

### 通过 Homebrew 安装（macOS）

```bash
brew tap demohiiiii/rauto https://github.com/demohiiiii/rauto.git
brew install demohiiiii/rauto/rauto
```

### 通过 Crates.io 安装

```bash
cargo install rauto
```

### 命令自动补全

一键安装脚本会为当前 Shell 配置补全，重新打开终端后生效。Linux/macOS 可加 `--no-completions`，Windows 可加 `-NoCompletions` 跳过配置。Homebrew 会在安装的版本支持补全时安装 Bash、Zsh 和 Fish 补全文件。

手动配置时，将对应命令加入 Shell 配置文件：

```bash
# Bash（~/.bashrc；macOS 登录 Shell 使用 ~/.bash_profile）
source <(rauto completion bash)

# Zsh（~/.zshrc，放在 compinit 之后）
source <(rauto completion zsh)
```

```fish
# Fish（~/.config/fish/completions/rauto.fish）
rauto completion fish | source
```

```powershell
# PowerShell（$PROFILE）
rauto completion powershell | Out-String | Invoke-Expression
```

补全脚本根据 CLI 定义静态生成，在 Shell 本地运行，支持子命令、参数名和固定枚举值。不会查询已保存的连接、凭证、设备组、profile 或模板名称。手动安装的补全脚本在升级后需要重新生成。此功能仅用于 CLI Shell 集成，无需 Web 或 API 入口。

## Rust 库与构建特性

crates.io 上的 `rauto 0.5.3` 仅包含 CLI，因此示例使用同版本号下已加入 SDK 的 Git 提交。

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

用 `Engine::builder().max_concurrency(8).build()?` 创建引擎，在 Tokio 任务之间共享其克隆。分别创建的引擎拥有独立的连接池和并发上限。`connect` 返回的会话在释放前会一直持有主机和端口对应的锁，并占用一个并发名额。多行命令可用 `Renderer::render_flow` 渲染后交给 `Session::execute_flow`。事务使用 `Engine::execute_workflow`，调用后检查 `committed` 和回滚结果。任务结束后可调用 `close_all().await` 关闭池中连接。

可通过 `rauto::prelude::*` 导入常用 SDK 类型，匹配 `RenderError` 处理渲染失败。使用 `Session::execute_flow_detailed` 时，失败后可通过 `error.partial_output()` 获取已完成步骤。每个逻辑会话独立录制，重连后保留原有记录，释放会话时释放录制内容和执行许可。

`Engine` 使用调用方传入的连接、主机密钥校验策略和变量，不初始化 `RAUTO_HOME`，不读取已保存的设备或命令黑名单，不写执行历史，也不启动后台服务。请在执行前应用调用方的命令策略。[集成测试](tests/engine.rs) 提供了模拟设备示例。

| 配合 `--no-default-features` 选择的特性 | 包含的能力 |
| --- | --- |
| 不启用任何特性 | 核心 SDK，含 `Renderer`、`Engine`、设备配置、命令策略、命令流、录制及事务执行 |
| `cli` | `rauto` 可执行文件、本地存储和运行时客户端 |
| `server` | 可从 Rust 调用的 `rauto::serve`，包含 HTTP API、本地存储和调度器，无需 CLI 和前端 |
| `cli,server` | `rauto serve` 无界面服务，含认证、HTTP API、调度和后台投递 |
| `web` | 自动启用 `cli,server`，增加 `rauto web` 命令及内嵌 Svelte 界面 |
| `agent` | 自动启用 `cli,server`，增加 `rauto agent` 命令及 gRPC 控制通道，无需前端 |

核心 SDK 依赖 rneter 和 Tokio。启用 `cli` 或 `server` 后还可使用 `rauto::domain` 领域模型和 `rauto::interfaces::api::models` 接口类型。

`cargo build --no-default-features --features cli,server` 可直接构建无界面服务。默认构建同时启用 `cli`、`web` 和 `agent`。启用 `web` 或使用默认配置时，先运行 `npm run frontend:build` 生成前端资源。

### 在 Rust 程序中启动服务

依赖 `rauto` 时设置 `default-features = false, features = ["server"]`，并为宿主程序添加启用 `net` 和 `rt-multi-thread` 的 Tokio 1。进程启动前将 `RAUTO_HOME` 指向专用数据目录。同一进程只使用一个固定目录。服务会初始化 SQLite、运行已保存的调度任务，并独占该目录的运行锁。如果目录中已有启用的投递目标，嵌入服务会保留配置并拒绝启动。

```rust
async fn start(password: String, stop: impl std::future::Future<Output = ()> + Send)
    -> anyhow::Result<()>
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    rauto::serve(listener, password, stop).await?;
    Ok(())
}
```

示例使用 `anyhow` 1。宿主负责提供非空登录密码和关闭信号，密码仅保存在内存中。等待 `serve` 返回后即可重新启动。直接丢弃 future 也会请求关闭，清理工作在后台完成。详见[服务生命周期测试](tests/embedded.rs)。

服务退出时只关闭自己的连接池，宿主连接保持可用。启动失败时可匹配 `ServeError`。启用 `cli` 后，在已有的多线程 Tokio 运行时中使用 `rauto::run_cli_from(["rauto", "device", "list"]).await`。同步入口 `run_cli()` 自建运行时，在 Tokio 内调用会返回失败。

## Skill

本仓库包含一个 `skills/rauto-usage/`，适合在 Codex 或 Claude Code 中配合 `rauto` 使用。

使用 Skills CLI 安装，它会检测支持的 agent 并管理对应的 skills 目录：

```bash
npx skills add demohiiiii/rauto --skill rauto-usage
```

需要安装到用户级目录时添加 `--global`；需要指定 agent 时使用 `--agent <agent>`。

## 使用方法

### 命令选型指南

顶层命令按功能类型排列，常用查询与执行命令优先：

| 功能类型 | 命令顺序 |
| --- | --- |
| 查询、执行与传输 | `show`、`exec`、`interactive`、`tx-workflow`、`orchestrate`、`upload` |
| 设备与资源 | `device`、`credential`、`inventory`、`profile` |
| 配置与规则 | `config`、`textfsm`、`blacklist` |
| 自动化与服务 | `schedule`、`web`、`serve`、`agent` |
| 记录与维护 | `session`、`backup`、`completion` |

常见场景可按下表选择：

| 如果你想要...                        | 推荐命令                | 说明                                                            |
| ------------------------------------ | ----------------------- | --------------------------------------------------------------- |
| 按 profile 执行 NTC 支持的 show 对象 | `rauto show`            | 将 `interfaces`、`route` 等对象映射为设备实际命令。             |
| 立即执行一条命令                     | `rauto exec`            | 适合临时直连执行；可配合 `--mode` 限定目标模式。                |
| 用变量渲染一个可复用命令模板         | `rauto exec --template` | 适合命令文本来自已保存 Jinja 模板的场景。                       |
| 驱动交互式问答/确认流程              | `rauto interactive`     | 适合复制向导、安装向导和多轮 prompt/response 场景。             |
| 从 JSON 执行多步骤事务工作流         | `rauto tx-workflow`     | 适合把事务拆成命名 block/stage 并保存在 workflow 文件中。       |
| 执行多设备分阶段计划                 | `rauto orchestrate`     | 适合面向多台已保存连接做串行/并发编排发布。                     |
| 通过远端 SFTP 直接上传本地文件       | `rauto upload`          | 要求目标 SSH 服务暴露 `sftp` 子系统。                           |
| 自动发现网段内的 SSH 设备            | `rauto device discover` | 验证 SSH identification、探测设备 profile，并保存最新扫描结果。 |

常用参数也提供缩写，完整参数名仍然可用：

| 完整参数 | 缩写 |
| --- | --- |
| `--credential` | `-C`、`--cred` |
| `--target`、`--group`、`--label` | 分别为 `-T`、`-g`、`-L` |
| `--max-parallel`（自动发现中为 `--concurrency`） | `-N`、`--parallel` |
| `--parse-textfsm` | `-p`、`--parse` |
| `--textfsm-template` | `-F`、`--tfsm` |
| `--textfsm-excel` | `-x`、`--excel` |
| `--textfsm-strict-errors` | `--strict` |
| `--vars-json` | `-J` |
| `--dry-run`、`--json` | 分别为 `-n`、`-j` |
| `--file`、`--output`、`--output-dir` | 分别为 `-f`、`-o`、`-O`（`--out-dir`） |
| `--linux-shell-flavor`、`--ssh-security` | 分别为 `--shell`、`--security` |
| `--session-retries` | `--retries` |
| Web/agent 服务的 `--bind`、`--port` | 分别为 `-b`、`-p` |

缩写仅在原参数适用的命令中生效。`-p` 在 `exec`、`interactive` 中开启 TextFSM
解析，在 `web`、`agent`、`device discover` 中选择端口；`-P` 始终表示 SSH
连接端口。上传和 agent 等参数的完整缩写列表可通过对应命令的 `--help` 查看。

```bash
rauto show route -g core -L prod -N 8 -x ./routes.xlsx
rauto exec 'uname -a' -H 192.0.2.10 -C linux-admin --shell fish
rauto tx-workflow ./workflow.json -J '{"site":"core"}' -n -j
rauto upload -d core-01 -f ./pkg.tar -o /tmp/pkg.tar --progress
```

### 自动选择执行方式

执行命令自动选择本地或服务执行，并等待本次执行结果：

```bash
rauto exec -d core-01 'show version'     # 没有服务时，本地执行
rauto serve --bind 127.0.0.1 --port 3000 # 持续运行，同时提供 Web 工作台
rauto exec -d core-01 'show version'     # 服务已启动时，调用接口并等待结果
```

通过系统服务管理器或 shell 的后台运行功能保持 `serve` 运行。`web` 和 `agent`
也接受本地 CLI 调用。服务在 `RAUTO_HOME`（默认 `~/.rauto`）保存带身份校验的本机
接口信息，并持有操作系统文件锁，避免同一运行目录被第二个服务或 CLI 执行进程重复
接管。服务启动会等待已有的本地执行结束；多个独立 CLI 本地执行会串行等待，批量
执行内部仍可并发。CLI 等待运行环境所有权超过 15 秒时会报错。

`show`、`exec`、`interactive`、`tx-workflow`、`orchestrate`、`config fetch`
和 `upload` 共用执行核心及标准请求、结果。CLI、Web、定时任务和编排共享最多四台
设备的执行并发，同一主机/端口的操作互斥执行，工作流回滚也在保护范围内。
并发等待只存在于当前调用的内存中。CLI 执行请求不会持久化，服务重启后不会恢复
或补执行之前的请求，也不提供 CLI 异步任务提交功能。

设备、凭证和已保存模板由服务解析；本地输入文件按内容传递，录制、Excel 和配置
导出由等待结果的 CLI 保存。CLI 上传文件上限为 32 MiB。执行接口没有固定的 HTTP
响应超时；Ctrl+C 停止等待并关闭请求。已经发出的设备命令可能已生效，中断后再次
执行前请确认设备状态。服务调用出错时不会自动转为本地执行或重新提交。

资源管理命令仍直接访问 SQLite。`device test`、新建自动发现扫描、
`profile autodetect` 和备份恢复需要独占运行环境；服务运行时请使用 Web/API
诊断功能，或先停止服务。只有 `web`/`serve` 启动已有的本地 cron 调度器，单次
CLI 执行不会启动周期调度。

### 模板模式

从模板渲染命令并在设备上执行。
模板内容保存在 SQLite 中，可通过 `rauto exec template` 或 Web UI 管理。

**基本用法：**

```bash
rauto exec --template show_version.j2 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

**使用变量：**
假设已经保存了一个模板 `configure_vlan.j2`，并有变量文件 `templates/example_vars.json`：

```bash
rauto exec --template configure_vlan.j2 \
    --vars templates/example_vars.json \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

**Dry Run（预览）：**

```bash
rauto exec --template configure_vlan.j2 \
    --vars templates/example_vars.json \
    --dry-run
```

### 直接执行

直接执行原始命令，无需模板。

```bash
rauto exec "show ip int br" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

如果没有传 `--device-profile`，`rauto exec` 会使用默认的 `autodetect` 解析流程，在执行前尝试识别实际应使用的内置 profile。
这个自动探测步骤只负责选择设备 profile，不会分析命令文本来判断它是 `show` 命令、`config` 命令，还是其他依赖模式的命令。

`exec` 的模式选择规则如下：

- 传了 `--mode` 时，会先根据当前选中的 profile 校验该 mode，再按这个 mode 执行。
- `--mode` 可以传单个 mode，也可以传逗号或竖线分隔的候选列表，例如 `Enable,Config` 或 `Root|User`。rauto 会先校验每个候选，随后由 rneter 在当前候选 mode 可用时直接执行，或切换到可达候选 mode。
- 未传 `--mode` 时，会使用当前 profile 的 `default_mode`。

也可以对多个已保存连接批量执行同一条命令，目标支持连接名、inventory 分组和标签。所有目标会先完成预检（连接解析、按 profile 校验 mode、命令黑名单），全部通过后才开始并发执行，每台设备的输出作为完整块原子打印：

```bash
rauto exec "show clock" \
    --target core-sw1 \
    --target core-sw2 \
    --group access \
    --max-parallel 8
```

TextFSM 相关参数在多目标模式下同样可用；`--textfsm-excel` 会合并所有目标的解析行，并附加 `device` / `profile` / `command` 元数据列。Web UI 中对应能力位于独立的 **批量下发** 页面。

### Show 模式

执行内置命令表支持的 show 对象时，不需要手写具体设备命令。
`rauto show` 会解析目标 profile，把对象映射为对应平台的实际命令，执行后默认用 TextFSM 解析输出。
Web UI 中也可以在 **普通下发 -> 查询** 使用同样的能力。

```bash
rauto show interfaces \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

对象包括 `version`、`interfaces`、`interface-brief`、`route`、`arp`、`lldp`、`mac`、`vlan`、`access-list`、`object-group`、`policy`、`nat-policy` 等；可用 `--list` 查看当前平台支持的全部对象。
`security-policy` 是 `policy` 的别名，`nat` 是 `nat-policy` 的别名；在 Cisco ASA 上，`policy` 与 `access-list` 使用同一条 `show access-list` 命令。
FortiGate 还提供 `nat-vip` 查询 DNAT/VIP 对象、`nat-ippool` 查询 SNAT 地址池，以及 `nat-central-snat` 查询 Central SNAT 规则。
这些对象定义在内置的 `assets/show_catalog/commands-mapping.toml` 命令表中；命令表可以绑定平台级或 Profile 级命令和执行 mode，也可以为单个对象覆盖 mode。显式传入的 `--mode` 优先级最高，其次是命令表绑定的 mode，最后才是 Profile 默认 mode。
当前 show 功能主要基于 [ntc-templates](https://github.com/networktocode/ntc-templates) 提供的命令索引和 TextFSM 解析模板：`rauto` 把不同平台中语义相同的查询整合成统一 object，例如 `interfaces`、`route`、`arp`、`vlan`。命令执行后的 TextFSM 解析默认使用内置的 [ntc-templates](https://github.com/networktocode/ntc-templates) 模板；如果自定义 show object 绑定了自定义 TextFSM 模板，则优先使用绑定模板。

```bash
rauto show --list --device-profile cisco_ios
rauto show route --print-command
rauto show interfaces --no-parse
```

Linux profile 还在 CLI 和 Web 中提供以下常用巡检对象：

| 巡检内容   | Show 对象                                                                                                               |
| ---------- | ----------------------------------------------------------------------------------------------------------------------- |
| 系统与负载 | `hostname`、`kernel`、`uptime`、`clock`、`cpu`                                                                          |
| 内存       | `memory`、`memory-info`、`vm-statistics`                                                                                |
| 存储       | `disk`、`disk-inodes`、`block-devices`、`mounts`                                                                        |
| 进程与会话 | `top`、`processes`、`processes-cpu`、`processes-memory`、`users`                                                        |
| 网络       | `interfaces`、`interface-brief`、`interface-statistics`、`route`、`route-ipv6`、`arp`、`ports`、`socket-summary`、`dns` |
| 服务与日志 | `services`、`services-failed`、`timers`、`time-sync`、`kernel-log`、`logs`                                              |

`top` 以批处理模式采集一次后退出；`vm-statistics` 间隔一秒采样两次（首次显示启动以来的平均值）。进程查询显示可执行程序名称，不包含命令行参数。服务、定时器、时间同步和日志查询需要 systemd。日志查询使用 `Root` mode，最多返回 100 条；`logs` 仅查询 warning 及更严重级别的日志。其他新增对象沿用 `Root|User` mode，目标机需安装对应工具。没有内置 TextFSM 模板的对象仍会返回原始输出，并提示解析失败；此类查询可使用 `--no-parse`（Web 中关闭解析），需要结构化结果时可绑定自定义模板。

```bash
rauto show --list --device-profile linux
rauto show memory --device linux-server --no-parse
rauto show disk --device linux-server --no-parse
rauto show services-failed --device linux-server --no-parse
```

也可以对多个已保存连接批量执行同一个 show 对象。目标可以直接通过连接名指定，也可以通过 inventory 分组或标签选择。真正执行命令前，`rauto` 会先解析所有目标的 profile，并检查每个设备是否都有该对象对应的 show 命令；只要有任一目标缺少映射，整次执行会在下发命令前报错退出。

```bash
rauto show interfaces \
    --target core-sw1 \
    --target core-sw2 \
    --group access \
    --label campus \
    --print-command

rauto show route --group core --tag prod --textfsm-excel ./routes.xlsx
```

多目标执行默认按 4 台设备并发，可用 `--max-parallel` 调整；每台设备的输出会先缓冲，目标完成时作为完整块原子打印。

你也可以把某个 profile 的自定义 show object 保存到 SQLite。同一个 `(device_profile, object)` 下，自定义 show object 会覆盖内置命令表，可以绑定执行 mode，也可以绑定自定义 TextFSM 模板；绑定模板的优先级高于命令映射和内置 NTC 模板。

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

### TextFSM 解析

`show`、`exec` 和 `interactive` 可以在命令执行后用 TextFSM 解析输出。

- `show` 默认启用 TextFSM 解析。只想看原始输出时传 `--no-parse`。
- 默认不会解析。需要解析时传 `--parse-textfsm`。
- 手动解析：传 `--textfsm-template <path>`，使用指定 TextFSM 模板文件，优先级最高。
- 多命令解析：`exec --template` 和 `interactive` 可以重复传多个 `--textfsm-template <path>`，按命令顺序匹配模板文件；如果模板文件数量少于命令数量，最后一个模板会用于后续所有命令。
- 平台推断：启用解析时，`rauto` 会从当前连接的 device profile 推断 [ntc-templates](https://github.com/networktocode/ntc-templates) platform，例如 `cisco_ios`、`huawei -> huawei_vrp`、`cisco_xe -> cisco_ios`。
- 宽松解析：默认会在解析前过滤 TextFSM 模板里的 `^. -> Error` 这类兜底 Error 规则，避免某些非关键行未匹配时导致整次解析失败。需要严格保留 Error 规则时，传 `--textfsm-strict-errors`。
- Excel 导出：传 `--textfsm-excel <file.xlsx>` 可以把解析成功的表格行导出为 Excel 工作簿。对 `exec` 和 `interactive` 来说，这个参数也会启用 TextFSM 解析。
- 如果没有启用解析，也没有指定模板，则只展示原始输出。
- 解析失败不会阻断命令执行；原始输出仍会返回，解析错误会单独展示。

自定义 TextFSM 模板和映射可以保存到 SQLite。启用解析且没有显式传 `--textfsm-template` 时，`rauto` 会先查自定义映射 `(device_profile, command) -> template`；没有命中时，才回退到内置 [ntc-templates](https://github.com/networktocode/ntc-templates) 模板。

Web UI 中可以在 **Template Manager -> TextFSM Templates** 管理同一套自定义 TextFSM 模板、profile 命令映射和自定义 show object。

**指定执行模式：**
在特定模式下执行命令（例如 `Enable`, `Config`），或传入候选列表（例如 `Root,User`）。

```bash
rauto exec "show bgp neighbor" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --mode Enable
```

**启用 TextFSM 解析：**

```bash
rauto exec "show version" \
    --device core-01 \
    --parse-textfsm
```

**导出解析结果到 Excel：**

```bash
rauto exec "show version" \
    --device core-01 \
    --parse-textfsm \
    --textfsm-excel ./show-version.xlsx
```

**使用指定 TextFSM 模板文件解析输出：**

```bash
rauto exec --template show_version.j2 \
    --device core-01 \
    --textfsm-template ./templates/cisco_ios_show_version.textfsm
```

**按命令顺序为多命令模板指定多个解析模板：**

```bash
rauto exec --template check_basic.j2 \
    --device core-01 \
    --textfsm-template ./templates/cisco_ios_show_version.textfsm \
    --textfsm-template ./templates/cisco_ios_show_interfaces.textfsm
```

**保存自定义 TextFSM 模板，并绑定到某个 profile 的命令：**

```bash
rauto textfsm template create my_show_version \
    --file ./templates/my_show_version.textfsm

rauto textfsm mapping set \
    --profile my_custom_profile \
    --command "show version" \
    --template my_show_version
```

### 交互式命令模板

`rauto interactive` 执行一条命令及其多条提示应答规则，适用于设备侧文件传输、安装向导、功能确认等。多个操作通过事务工作流编排。

管理已保存模板：

```bash
rauto interactive template list
rauto interactive template show cisco_like_copy
rauto interactive template create cisco_like_copy --file ./templates/examples/cisco-like-interactive.toml
rauto interactive template create linux_scp_with_current_and_peer --file ./templates/examples/linux-scp-with-current-and-peer-interactive.toml
rauto interactive template update cisco_like_copy --file ./my-interactive-template.toml
rauto interactive template delete cisco_like_copy
```

执行已保存模板，并传入运行时变量：

```bash
rauto interactive \
    --template cisco_like_copy \
    --vars-json '{"command":"copy scp: flash:/new.bin","server_addr":"192.168.1.50","remote_path":"/images/new.bin","transfer_username":"backup","transfer_password":"secret","overwrite_answer":"y"}' \
    --device core-01
```

交互式命令同样支持与 `show` / `exec` 一致的多目标扇出。交互式命令模板会按每台设备各自的连接上下文渲染（`{{host}}` 与跨连接引用逐台解析），渲染后的实际命令逐台通过黑名单校验，然后并发执行：

```bash
rauto interactive \
    --template push-snmp \
    --vars-json '{"community":"ro"}' \
    --label campus \
    --max-parallel 4
```

Web UI 可在 **交互式命令 → 批量** 页面执行；集成方可调用 `POST /api/interactive/batch-execute`（或 agent gRPC 的 `ExecuteInteractiveBatch` 方法），预检与按设备渲染语义与 CLI 完全一致。

说明：

- `rauto interactive` 是 CLI 里执行交互式命令的推荐入口。
- 已保存的交互式命令模板存放在 SQLite 中，CLI 和 Web 共用同一套模板。
- 内置交互式命令模板可通过 `/api/interactive-templates/builtins` 获取；执行时支持 `builtin:<name>`（CLI `--template` 与 Web 下拉值都可用）。
- 模板统一使用顶层 `command` 和 `[[prompts]]`，支持 `{{var}}` 引用。不再支持 `steps`、`default_mode` 或 `stop_on_error` 等旧模板字段，也不会自动转换旧模板。
- 交互式命令模板的输入字段会从 `{{var}}` 引用自动推导，并且必须在运行时提供。`{{peer.host}}` 这类点号引用会生成一个名为 `peer` 的根输入。
- 运行时变量会同时注入到模板顶层字段和 `vars` 嵌套对象中。
- 运行时变量支持两种引用：`连接名.参数名`（跨连接取值）与 `参数名`（先查请求变量，再回退当前目标连接参数）。
- 当前执行目标可直接通过 `{{host}}`、`{{username}}`、`{{password}}` 等扁平字段访问，不再需要声明当前连接别名。
- 连接别名变量支持“变量值指向连接名”的模式。例如 `peer=edge94` 后，可直接引用 `{{peer.host}}` / `{{peer.username}}` / `{{peer.password}}`。
- 未指定 `mode` 时，使用设备 profile 的默认模式。
- 现在所有执行都会默认保存会话记录。
- `--record-level key-events-only` 会保存最小审计信息：输入命令和设备回显。
- `--record-level full` 会进一步保存更完整的 prompt 和状态变更信息。
- `--record-file` 仍然可以把同一份 JSONL 录制额外导出到文件。

#### 多行命令提交

结构化命令会始终显式序列化 `multiline_mode`。`split_lines` 会去除空行并把每个非空行作为独立命令执行；`whole` 会保留原始换行并将整段文本提交一次。未指定时默认为 `split_lines`。

`split_lines` 采用失败即停策略：第一条实际命令失败后，后续行不会继续执行。

交互式命令 TOML：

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

事务 JSON 的普通命令和回滚命令使用相同字段：

```json
{
  "kind": "command",
  "mode": "Config",
  "command": "interface Gi0/1\nno shutdown",
  "multiline_mode": "split_lines"
}
```

`POST /api/exec` 同样接受 `multiline_mode`。原有顶层 `output` 和 `exit_code` 保持兼容，新增的 `outputs` 会返回多行展开后每条实际命令的执行结果。

可直接修改的示例模板：

- [templates/examples/cisco-like-interactive.toml](templates/examples/cisco-like-interactive.toml)
- [templates/examples/linux-scp-with-current-and-peer-interactive.toml](templates/examples/linux-scp-with-current-and-peer-interactive.toml)

示例：只传一个 `peer` 变量执行 Linux SCP 流程

```bash
rauto interactive \
    --template linux_scp_with_current_and_peer \
    --device edge92 \
    --vars-json '{"peer":"edge94","local_path":"/tmp/app.tar","remote_path":"/tmp/app.tar"}'
```

### SFTP 上传

`rauto upload` 和使用内置文件传输模板的 `rauto interactive` 定位不同：

- `rauto interactive` 可以通过已保存或内置的交互式命令模板，驱动设备侧 `copy scp:` / `copy tftp:` 交互流程。
- `rauto upload` 用于通过远端 SSH 服务暴露的 `sftp` 子系统，直接上传本地文件。

当目标主机支持 SFTP 时，优先使用 `rauto upload`。这在 Linux 主机上很常见，但很多网络设备并不提供 SFTP 子系统。

```bash
rauto upload \
    --local-path ./configs/daemon.conf \
    --remote-path /tmp/daemon.conf \
    --host 192.168.1.20 \
    --credential linux-admin
```

可选参数：

- `--buffer-size <bytes>`
- `--timeout-secs <seconds>`
- `--show-progress`
- `--record-level <key-events-only|full>`
- `--record-file <path>`

### 配置抓取

`rauto config fetch` 使用内置目录 `assets/config_catalog/config-commands.toml` 中按 profile 定义的命令抓取设备配置文本（例如 `cisco_ios` 用 `show running-config`，`huawei_vrp` 用 `display current-configuration`）。各平台通常支持 `running`，有意义的平台还支持 `startup`。

每次 CLI 抓取成功后，也会把配置原文写入 SQLite，并在输出中显示 `snapshot_id`。内容不变的多次采集会保留独立采集记录，但共用同一份配置正文，因此历史完整且不会重复存储未变化的配置文本。

每次抓取都会返回两个 SHA-256 哈希：

- `sha256`：配置原文的哈希。
- `normalized_sha256`：过滤易变行（变更时间戳、`ntp clock-period` 等按 profile 定义的噪声）后计算的哈希。跨抓取比较该哈希即可检测真实配置漂移，不会被时间戳类改动误报。

```bash
# 打印单台设备的 running 配置与双哈希
rauto config fetch -d core-01

# 把单台设备的 running 配置保存到指定文件
rauto config fetch -d core-01 --output ./core-01-running.cfg

# 把整个分组的 startup 配置归档为带时间戳的文件
rauto config fetch --kind startup --group core --output-dir ./backups --max-parallel 8

# 打印用于漂移比对的规范化文本
rauto config fetch -d core-01 --normalized
```

`--output <文件>` 会把单设备抓取结果写入指定路径，并自动创建缺失的父目录。`--output-dir <目录>` 会把每台设备写入 `<名称>_<kind>_<时间戳>.cfg`，配合 cron + git 即可实现轻量级配置归档。两个参数互斥，且 `--output` 不能与多目标选择器一起使用。多目标选择器（`--target`、`--group`、`--label`）与 `--max-parallel` 的行为与 `show` / `exec` 完全一致。

无需启动 Web 服务即可查询和管理采集历史：

```bash
rauto config history devices
rauto config history list --device core-01 --kind running --limit 20
rauto config history list --from 2026-08-01T00:00:00Z --sort asc --json

rauto config history show config-0123456789abcdef
rauto config history show config-0123456789abcdef --output ./core-01.cfg
rauto config history delete config-0123456789abcdef
```

按 profile 管理抓取命令。自定义覆盖保存在 SQLite 中，优先于内置目录，写入时会经过命令黑名单校验：

```bash
rauto config command list --profile cisco_ios
rauto config command set my_profile running "show configuration all" --mode Enable
rauto config command unset my_profile running
```

用于规范化哈希的易变行规则同样可以自定义。自定义规则在写入时会校验正则合法性，并与内置规则追加式合并——遇到特定固件独有的时间戳注释等噪声时，无需等待版本发布即可自行消除误报：

```bash
rauto config volatile list --profile cisco_ios
rauto config volatile add cisco_ios '^! Last modified by .*'
rauto config volatile remove cisco_ios '^! Last modified by .*'
```

在 Web 控制台的 **模板管理 -> 配置抓取命令** 中可以管理抓取命令与易变行规则，也可以使用 `/api/config/commands`、`/api/config/volatile-patterns` 或对应的 Agent gRPC 方法。

同样的能力也通过 `POST /api/config/batch-fetch` 与 agent gRPC 的 `FetchConfigBatch` 方法暴露给集成方，逐台返回配置内容、双哈希与 `fetched_at` 时间戳；传 `include_normalized: true` 可额外返回规范化全文。

### 计划任务

`schedule` CLI 管理的就是 Web 控制台使用的同一批持久化 cron 计划。创建和更新命令读取 Web API 相同的 `ScheduleDefinition` JSON，支持 `orchestrate`、`config_fetch` 和 `tx_workflow` 三种任务。

```json
{
  "name": "夜间核心配置采集",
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

将定义保存为 `nightly-configs.json` 后，可以使用稳定 ID 或完整名称管理：

```bash
rauto schedule preview "0 2 * * *" --timezone Asia/Shanghai
rauto schedule create --file nightly-configs.json
rauto schedule list
rauto schedule show "夜间核心配置采集" --json
rauto schedule update "夜间核心配置采集" --file nightly-configs.json
rauto schedule disable "夜间核心配置采集"
rauto schedule enable "夜间核心配置采集"
rauto schedule runs "夜间核心配置采集" --limit 20
rauto schedule run "夜间核心配置采集"
rauto schedule delete "夜间核心配置采集"
```

编排任务的 action 可写为 `{"type":"orchestrate","template_name":"...","vars":{}}`；单设备事务工作流可写为 `{"type":"tx_workflow","connection_name":"...","template_name":"...","vars":{}}`。创建或更新前会校验引用的已保存连接与模板。

`rauto schedule run` 只会在本地 SQLite 中排入一次立即执行记录。真正的 cron 触发与排队任务执行由运行中的 `rauto web` / `rauto serve` 内置调度器负责；仅运行 CLI 管理命令不会启动常驻后台进程。

普通定时任务被领取后如遇进程中断，调度器在租约到期时不会重新执行同一次任务。已完成的任务保留原结果；结果未知的任务标记为失败，请先核实设备状态再决定是否重试。后续正常触发和带去重机制的采集任务恢复不受影响。

### 设备配置模板

`rauto` 支持内置的设备配置（继承自 `rneter`）和自定义 TOML 配置。

当前 `rneter` 提供的内置 profile 包括：

- 网络设备厂商：`cisco_ios`、`cisco_xe`、`huawei`、`h3c_comware`、`hp_comware`、`hillstone_stoneos`、`juniper_junos`、`array`、`arista_eos`、`aruba_aoscx`、`cisco_asa`、`cisco_nxos`、`dell_os10`、`fortinet`、`paloalto_panos`、`topsec`、`venustech`、`dptech`、`chaitin`、`qianxin`、`maipu`、`ruijie_os`、`zte_zxros`、`checkpoint_gaia`
- 服务器：`linux`

**Mode 命名建议：**
当你创建或修改自定义设备 profile 时，如果设备语义能够对应，建议尽量复用已有的模式命名，例如 `Login`、`Enable`、`Config`。

这样做的好处：

- 让 `exec --mode`、工作流步骤的 `run.mode` 和交互式命令中的 `mode` 在不同厂商 profile 之间保持一致。
- 便于复用示例、模板和日常操作习惯，不必为不同 profile 反复记忆一套新的模式命名。
- 在内置 profile 和自定义 profile 之间切换时，更容易理解默认 mode 回退和 mode 校验行为。
- 阅读录制结果、tx 输出、编排计划，或排查 mode 相关问题时，整体会更直观、更少歧义。

**列出可用配置：**

```bash
rauto profile list
```

**自动探测 profile：**
默认 profile 是 `autodetect`，普通执行会在运行命令前自动解析出实际内置 profile。也可以显式探测某台设备：

```bash
rauto profile autodetect \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22
```

使用 `-v` 打印按分数排序的候选摘要，使用 `-vv` 追加完整 debug 报告：

```bash
rauto profile autodetect -v --host 192.168.1.1 --credential network-admin
rauto profile autodetect -vv --host 192.168.1.1 --credential network-admin
```

当普通执行路径使用 autodetect 时，探测出的 profile 会决定后续的 mode 校验和默认 mode 回退逻辑。autodetect 不会根据命令文本自动推断执行模式；如果某条命令必须在 `Enable`、`Config`、`Shell` 等特定状态下运行，请显式使用 `exec --mode <mode>`。如果某条命令可在多个状态下运行，也可以传逗号或竖线分隔的候选，例如 `--mode Root,User`。
成功的 autodetect 结果会按 `host:port` 缓存在本地运行数据库里，因此后续连接同一目标时可以直接复用已识别出的 profile，而不必重复探测；如果你显式指定了 profile，则仍然以显式指定为准。
对于没有显式设置 `--linux-shell-flavor` 的 Linux 目标，autodetect 会探测 shell 的退出码语法；识别到 fish 时会自动使用 fish 兼容的退出码处理。缓存中没有 shell 类型的 Linux profile 会重新探测 shell。
当启用 `--parse-textfsm` 时，`rauto` 会根据当前连接的 device profile 自动推断对应的 NTC platform，用于 TextFSM 解析。

**使用特定配置：**
需要绕过自动探测时，可以使用 `--device-profile` 显式指定设备 profile。例如指定 Huawei profile：

```bash
rauto exec --template show_ver.j2 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --device-profile huawei
```

**使用 Linux profile：**

```bash
rauto exec "systemctl status sshd" \
    --host 192.168.1.10 \
    --credential linux-admin \
    --ssh-port 22 \
    --device-profile linux
```

**自定义设备配置：**
自定义设备 profile 现在保存在 SQLite 中，通过 `rauto device` 或 Web UI 管理。

创建或复制后可直接这样使用：

```bash
rauto exec "show ver" \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --device-profile custom_cisco
```

**常用 profile 管理命令：**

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
    --credential network-admin
```

说明：

- `rauto profile list` 会包含 `autodetect` 伪 profile、当前 `rneter` 暴露的内置 profile，以及保存在 SQLite 中的自定义 profile。
- `rauto profile show <builtin>` 和 `rauto profile copy-builtin <builtin> <custom>` 都会基于当前 `rneter` 导出的内置 handler 配置工作。

### Web 控制台

启动内置 Web 服务，并在浏览器中打开可视化页面：

```bash
rauto web \
    --bind 127.0.0.1 \
    --port 3000
```

然后访问 `http://127.0.0.1:3000` 并输入 Web 密码。第一次启动
`rauto web` 时，rauto 会生成随机密码，在终端中显示一次，并保存到
`~/.rauto/config.toml`：

```toml
[web]
password = "生成的密码"
```

在 Unix 系统上，该配置文件只允许当前用户访问。需要修改密码时，请先停止
Web 服务，再修改 `web.password`。浏览器会话只保存在内存中，rauto 重启后需要
重新登录。

Web 静态资源在构建时会嵌入二进制。  
对于发布后的可执行文件，运行时不再依赖本地 `static/` 目录。

Web 前端由 Svelte 5 构建。

从源码构建时，请先执行 `npm run web:build` 再编译 Rust 二进制。该命令会校验前端结构、国际化键、Svelte 诊断结果，然后构建嵌入式静态资源。

```bash
npm run frontend:build  # 仅构建 Svelte 控制台入口
npm run web:build       # 校验并构建嵌入式 Web 控制台资源
```

Web 控制台主要能力：

- 在独立的“凭证管理”页面管理可复用设备凭证；保存后不会把明文密码返回给浏览器。
- 在页面中管理连接配置：新增、加载、更新、删除、查看详情。
- 在 `命令下发` 或 `交互式命令` 页面的 `批量` 标签中，选择多个已保存连接、分组或标签执行，逐台展示结果卡片并支持并发数控制。
- 在已保存连接和临时连接中选择设备凭证，不再在每条连接里重复填写账号和密码。
- 支持在页面中下载连接导入模板，并从 CSV / Excel 批量导入已保存连接。
- 在页面连接参数和已保存连接中选择 SSH 安全档位：`secure`、`balanced`、`legacy-compatible`。
- 在 `Operations` 里统一执行命令、交互式命令、事务块、事务工作流和多设备编排。
- 命令工作台支持手动输入，选择已保存的普通命令模板后展示只读的渲染结果，变量输入位于命令上方。变量扫描按 Jinja 语法和作用域处理过滤器、条件、循环、宏和索引等表达式；对象和数组可选择 JSON 字段类型填写。扫描范围为所选模板源码，不展开引用的其他模板或动态计算的字段名。
- 手动命令和模板快照共用 `{{var}}` 变量、渲染预览、TextFSM 解析和多行提交模式；执行页面不会覆盖已保存模板。
- 在 `Template 管理` 中统一管理 profile、命令模板和交互式命令模板。
- 在 `设备管理` 中通过分组（Groups）与标签（Labels）组织已保存连接（仅 Web 提供完整管理界面）。
- 在 `任务中心` 中查看异步任务运行情况（状态、事件、附件、录制）。
- 使用独立的 `SFTP 上传` 页面执行直接文件上传。Web API 仅从 `RAUTO_HOME/uploads`（默认 `~/.rauto/uploads`）读取待上传文件。
- 在页面中管理命令黑名单：新增、删除、校验带 `*` 通配符的规则。
- 在页面中管理 `RAUTO_HOME/backups` 下的备份归档；Web API 不接受任意主机输出路径或恢复路径。
- 在 profile 详情中的“诊断”按钮打开弹窗，可视化查看状态机诊断结果。
- 支持中英文界面切换。
- 支持执行录制与浏览器内回放（可列出事件，或按命令/模式回放）。

#### Agent 模式

在本地管理设备时，使用 `rauto web` 启动独立工作台。需要接收远程任务时，
`rauto agent` 会主动建立 gRPC 连接，定期发送心跳并上报设备清单。
本地 API 默认监听 `127.0.0.1:8123`，绑定非回环地址时必须提供 `--agent-token`。
启动参数和任务限制详见 [Agent 控制](docs/zh-CN/agent-control.md)。

### Template 存储管理命令

```bash
rauto exec template list
rauto exec template show show_version.j2
rauto exec template delete show_version.j2
```

### 设备凭证

设备凭证是可被多个已保存连接和临时连接复用的认证记录。可以在 Web UI 独立的“凭证管理”页面中维护，也可以通过 `GET/POST /api/credentials`、`POST /api/credentials/import` 和 `GET/PUT/DELETE /api/credentials/{id}` 接口管理。

下面的示例假设已经创建了名为 `network-admin` 和 `linux-admin` 的凭证。

每条凭证包含：

- 唯一名称，只允许字母、数字、`_`、`.` 和 `-`。
- 必填的 SSH 用户名，以及一种认证方式：密码、加密保存的内联私钥、私钥文件路径或 SSH agent。
- 可选的 Enable/Secret 密码，或在 Enable 提示出现时直接提交空 Enter。

密码、内联私钥和私钥口令会加密后保存到 `~/.rauto/rauto.db`。主密钥通常保存在操作系统钥匙串中。全新部署首次写入加密数据时，如果 Linux 缺少会话总线，或 macOS 没有默认用户钥匙串（`-25307`），rauto 可在 `RAUTO_HOME`（默认 `~/.rauto`）下创建仅当前用户可读写的 `keys/master.key`。已有文件密钥的部署会继续使用验证通过的原文件。钥匙串锁定或访问失败不会触发密钥替换。数据库会保留加密校验记录，轮换凭证时请保留匹配的主密钥。`RAUTO_HOME` 只隔离文件和数据库，不隔离系统用户的钥匙串。

私钥文件认证只保存路径并在连接时读取文件，SSH agent 认证使用 rauto 进程可访问的 agent。常规 Web、Agent 和 CLI 查询只返回凭证元数据及密钥是否存在的状态。只有显式启用 `--allow-credential-secret-export` 后，Web 管理会话才可通过专用同步接口下载明文认证材料。完整会话录制会在事件存储和广播前脱敏认证密钥及 Enable 密钥。被一个或多个连接引用的凭证，在解除所有引用前不能删除。

CLI 凭证管理示例：

```bash
# 新增：会交互式询问登录用户名和密码
rauto credential add network-admin

# rneter 支持的其他认证方式
rauto credential add linux-key --login-username root --auth-type private-key --private-key ~/.ssh/id_ed25519
rauto credential add linux-key-file --login-username root --auth-type private-key-file --private-key-file /run/secrets/id_ed25519
rauto credential add automation-agent --login-username automation --auth-type agent

# 查询
rauto credential list
rauto credential show network-admin

# 修改名称或 Enable 行为
rauto credential update network-admin --name network-ops
rauto credential update network-ops --enable
# 交互式更新：启用 Enable 后密码留空会在提示处直接回车
rauto credential update network-ops

# 从 CSV 或 Excel 批量导入；增加 --json 可输出机器可读报告
rauto credential import ./credentials.csv

# 删除（仍被连接引用时会拒绝）
rauto credential delete network-ops
```

`credential add` 和 `credential update` 支持 `--auth-type password|private-key|private-key-file|agent`，并提供 `--login-secret`、`--private-key`、`--private-key-file`、`--passphrase`、`--enable-secret` 和 `--json`。`--private-key` 会在保存时读取并加密文件内容，`--private-key-file` 则保存由 rneter 在连接时读取的路径。密码认证省略登录密钥时会通过安全提示输入；交互式执行 `credential add` 时还会询问是否配置 Enable mode，并安全地读取可选的 Enable 密码。完整参数请执行 `rauto credential --help`。

凭证导入支持 `.csv`、`.xlsx`、`.xls`、`.xlsm` 和 `.xlsb` 文件，并按凭证名称执行 upsert。认证类型不变时，更新已有凭证的认证字段留空会保留原值，`enable_secret` 留空会清除已保存的 Enable 密钥。支持 `auth_type`、`login_secret`、`private_key`、`private_key_path` 和 `passphrase` 列。新增凭证必须提供 `name`、`login_username` 以及所选认证类型要求的字段。`enable_enabled` 为 true 时会进入 Enable 阶段，有密钥就提交密钥，没有密钥就在密码提示处直接回车。布尔列支持 `true/false`、`1/0`、`yes/no` 或 `是/否`。

```csv
凭证名称,登录用户名,认证类型,登录密钥,私钥内容,私钥路径,私钥口令,Enable密钥,启用Enable
network-admin,admin,password,请替换为登录密钥,,,,请替换为Enable密钥,是
linux-key-file,root,private_key_file,,,/run/secrets/id_ed25519,,,否
```

可以从 Web UI 的凭证导入弹窗下载起始模板，也可以直接使用 [templates/examples/credential-import-template-en.csv](templates/examples/credential-import-template-en.csv) 和 [templates/examples/credential-import-template-zh.csv](templates/examples/credential-import-template-zh.csv)。源文件包含明文密钥，导入完成后请妥善保管或删除。导入报告只包含行号、名称、数量和校验错误，不会返回密钥内容。

CLI 直接连接时，通过凭证名称或稳定 ID 引用：

```bash
rauto device test \
    --host 192.168.1.1 \
    --credential network-admin

rauto exec "show version" \
    --host 192.168.1.1 \
    --credential network-admin
```

### 已保存连接配置

你可以按名称保存并复用连接参数：

```bash
# 直接通过命令参数新增/更新连接配置
rauto device add lab1 \
    --host 192.168.1.1 \
    --credential network-admin \
    --ssh-port 22 \
    --ssh-security balanced \
    --device-profile cisco_ios

# 复用已保存配置执行命令
rauto exec "show version" --device lab1

# 在成功连接后保存当前有效配置
rauto device test \
    --device lab1 \
    --save-device lab1_backup

# 管理已保存配置
rauto device list
rauto device list --json
rauto device show lab1
rauto device show lab1 --json
rauto device delete lab1
rauto session list lab1 --limit 20
```

凭证引用规则：

- 已保存连接只保存 `credential_id` 引用，不再复制用户名、登录密码或 Enable 密码。
- 在 `exec` 或 `device test` 中使用 `--save-device` 时，会保存当前生效的凭证引用和连接配置。
- 直接执行目标传入 `--credential <名称或 ID>` 时使用指定凭证；通过 `--device` 加载的连接会自动解析其已保存的凭证。
- 连接必须引用有效凭证后，才能进行测试、自动探测或执行。
- `device test` 和 Web/gRPC 连接测试在独立会话中验证 SSH 登录和设备提示符。即使已配置 Enable 密码，也不提权、不运行会话钩子。自动识别仍可能发送探测命令。测试成功不代表有权执行特权命令。
- `--ssh-security <secure|balanced|legacy-compatible>` 用于控制 SSH 算法兼容档位，并会一起保存到连接配置中。未指定时默认使用兼容性最广的 `legacy-compatible`。
- `--linux-shell-flavor <posix|fish>` 用于控制 Linux shell 的退出码解析策略（`posix` 同时接受 `bash` 别名）。

批量导入：

```bash
# 从 CSV 导入已保存连接
rauto device import ./devices.csv

# 从 Excel 导入已保存连接
rauto device import ./devices.xlsx
```

支持的文件类型：

- `.csv`
- `.xlsx`
- `.xls`
- `.xlsm`
- `.xlsb`

推荐表头：

```csv
name,host,credential,port,connect_timeout_secs,device_model,serial_number,software_version,ssh_security,linux_shell_flavor,device_profile
core-sw-01,192.168.1.1,network-admin,22,30,C9300,FOC00123456,17.9.4,balanced,,cisco_ios
linux-jump-01,192.168.1.10,linux-admin,22,30,,,,secure,posix,linux
```

说明：

- 如果未提供 `name`，`rauto` 会基于 `host` 自动生成连接名。
- 导入按连接名做 upsert。
- `serial_number`（序列号）可选。留空或省略该列时保留已有序列号。使用 Excel 时请将该列设为文本，以保留开头的零。
- `credential` 列填写已经存在的凭证名称。导入不会自动创建凭证，未知名称会产生带行号的错误。
- 已存在的连接如果省略 `credential`，会保留原有凭证引用；新连接必须提供凭证。
- 在 Web UI 中，可通过 `设备管理 -> 下载模板` 下载起始 CSV 模板。
- 仓库里也提供了中英文两份示例文件：
- [templates/examples/connection-import-template-en.csv](templates/examples/connection-import-template-en.csv)
- [templates/examples/connection-import-template-zh.csv](templates/examples/connection-import-template-zh.csv)

### 设备自动发现

无需启动 Web 服务即可从 CLI 发现 SSH 设备。CLI 与 Web 控制台复用同一套扫描逻辑和最新持久化结果：

```bash
# 使用全局凭证作为默认探测凭证
rauto device discover 192.168.60.0/24 --credential network-admin

# 依次尝试多套凭证和多个 SSH 端口，并展示全部结果
rauto device discover 192.168.60.0/24 \
    --probe-credential network-admin \
    --probe-credential fallback-admin \
    --port 22,2222 \
    --status all

# 仅以 JSON 输出已经存在于已保存连接中的设备
rauto device discover 192.168.60.0/24 \
    --credential network-admin \
    --status existing \
    --json

# 扫描完成后自动保存所有新识别到的设备
rauto device discover 192.168.60.0/24 \
    --credential network-admin \
    --auto-save

# 不重新扫描，查询当前最新的发现结果
rauto device discover list \
    --status identified \
    --profile fortinet,linux \
    --port 22,2222 \
    --search branch

# 保存全部匹配的已识别设备，或指定一个或多个端点
rauto device discover save --profile fortinet
rauto device discover save 192.168.60.98:22 \
    --device-name branch-fw
```

目标支持单个 IP、CIDR，以及 `192.168.2.10-30` 形式的末段地址范围；一次运行可以传入多个目标参数。单次运行最多接受 4,096 个去重地址、16 个端口和 3 套探测凭证。可通过 `--concurrency`、`--tcp-timeout-ms` 和 `--probe-timeout-secs` 调整较大或较慢网络的扫描参数。

只使用一套探测凭证时可传 `--credential`。一旦传入一个或多个 `--probe-credential`，它们会覆盖 `--credential`，并按提供顺序依次尝试。

默认的 `--status identified` 只输出新识别到的设备，不包含已经存在于已保存连接中的端点。其他筛选值包括 `all`、`existing`、`imported`、`reachable`、`failed`、`not-ssh`、`probe-failed`、`unreachable` 和 `cancelled`。仅 TCP 连接成功不会被判断为 SSH 可达：rauto 必须先收到有效的 SSH identification，之后才会尝试凭证和设备 profile 探测。

在交互式终端中，CLI 会在扫描期间显示实时进度条，并在完成后进入 TUI。新识别到的设备默认被勾选；已有连接、已导入设备和失败结果不可勾选。可通过以下按键审核和保存结果：

| 按键                                | 操作                                          |
| ----------------------------------- | --------------------------------------------- |
| `Up` / `Down` 或 `j` / `k`          | 在结果间移动                                  |
| `Space`                             | 勾选或取消当前设备                            |
| `a`                                 | 勾选或取消当前筛选结果中的全部可导入设备      |
| `f` / `Shift+f` 或 `Right` / `Left` | 切换状态筛选                                  |
| `/`                                 | 搜索主机、端口、profile、型号、版本和错误信息 |
| `e`                                 | 编辑当前设备的连接名称                        |
| `s`                                 | 将已勾选设备保存为连接                        |
| `q` 或 `Ctrl+C`                     | 退出 TUI                                      |

使用 `--no-tui` 可保留进度条，但在完成后直接打印经过筛选的表格结果。`--json` 会同时关闭进度条和 TUI，确保标准输出保持机器可读，可安全用于重定向或管道。JSON 结果的 `status` 与筛选和 TUI 使用相同的派生状态，因此已导入和已有连接会分别显示为 `imported` 和 `existing`；stdin/stdout 不是交互终端时也会自动回退到普通文本输出。

使用 `rauto device discover list` 可以直接读取最新持久化结果，不会发起新扫描。该命令支持 `--status`、可重复或逗号分隔的 `--profile` 和 `--port`、`--search` 以及 `--json`。使用 `rauto device discover save` 可保存全部匹配的新识别设备，也可传入一个或多个主机或 `host:port` 来限定端点。默认连接名由识别到的平台名和 IP 组成，例如 `cisco_ios-192_168_60_98`；非标准 SSH 端口会追加到名称后避免端点冲突。仅匹配一个设备时可通过 `--device-name` 指定连接名，`--overwrite` 允许替换同名连接。

SQLite 和 Web 控制台只保留最新一次扫描及其结果。开始新扫描时会替换上一次发现 run、发现结果及其任务中心记录，但不会删除已经保存的设备连接；当前扫描仍在运行时不能启动第二次扫描。TUI 保存、`device discover save` 和 `device discover --auto-save` 都使用与 Web 控制台相同的重复端点、凭证和连接名校验。扫描过程中按 `Ctrl+C` 可请求取消当前任务。

### 数据备份与恢复

恢复数据库或替换整个数据目录时，请先停止服务和其他 rauto 进程，再使用相同的 `RAUTO_HOME` 执行 `rauto backup restore`。在线恢复仅支持合并不含 SQLite 文件和主密钥的归档。其余恢复请求会在修改现有数据前返回 HTTP 409。

备份使用 SQLite 一致性快照，包含 WAL 中已提交的数据。如需其他文件也与数据库严格对应同一时刻，请先停止所有写入。压缩完成后才生成最终归档。自动命名不会覆盖已有备份；显式指定已有归档路径时，成功后才替换原归档。在 `RAUTO_HOME` 内指定的备份文件名必须以 `.gz` 结尾。

创建和恢复备份时，都会用数据库中的校验记录或历史密文验证暂存的文件密钥（如有），不访问系统钥匙串。密钥不匹配时不会发布或安装归档。恢复还会校验 gzip 校验和，在临时目录检查数据库并执行所需迁移。`--replace` 要求归档包含有效的 rauto 数据库；归档没有文件密钥时，拒绝删除目标目录已有的文件密钥。文件安装出错时会尝试回滚，但无法保证断电时的多文件原子性，恢复前请另存一份备份。

备份归档包含 `rauto.db`、凭证密文、模板和运行时文件。如果存在 `keys/master.key`，归档也会包含它，请妥善保管。备份不会导出系统钥匙串中的主密钥。恢复后，请先恢复原密钥的访问权限，再使用加密凭证或工作流快照。不要生成替代密钥或覆盖已有数据。

```bash
# 备份到默认路径：~/.rauto/backups/rauto-backup-<timestamp>.tar.gz
rauto backup create

# 备份到自定义路径
rauto backup create --output ./rauto-backup.tar.gz

# 列出默认备份目录
rauto backup list

# 恢复备份（合并到当前 ~/.rauto）
rauto backup restore ./rauto-backup.tar.gz

# 恢复前先替换当前 ~/.rauto
rauto backup restore ./rauto-backup.tar.gz --replace
```

### 命令黑名单

可以使用全局黑名单，在命令真正发送到设备前拒绝执行。CLI 和 Web 的执行链路都会生效，包括 `exec`、模板执行、`interactive`、`tx`、`tx-workflow` 和 `orchestrate`。

```bash
# 查看当前黑名单
rauto blacklist list

# 添加黑名单模式
rauto blacklist add "write erase"
rauto blacklist add "reload*"
rauto blacklist add "format *"

# 检查某条命令是否会命中黑名单
rauto blacklist check "reload in 5"

# 删除模式
rauto blacklist delete "reload*"
```

说明：

- `*` 可以匹配任意长度字符，也包括空格。
- 匹配不区分大小写，并且按整条命令文本匹配。
- 黑名单数据保存在 `~/.rauto/rauto.db` 中。

### 事务块

事务块定义事务工作流中的有序步骤和回滚策略。执行单个事务块时，将它放入工作流的
`blocks` 数组，再使用 `rauto tx-workflow` 执行。Web 事务块编辑器也通过工作流执行，
已保存的事务块模板仍可在工作流中复用。

### 事务工作流

```bash
# 终端可视化查看工作流结构（默认启用 ANSI 颜色）
# 如需关闭颜色：NO_COLOR=1
rauto tx-workflow ./workflow.json --view

# 执行 JSON 工作流
rauto tx-workflow ./workflow.json \
    --host 192.168.1.1 \
    --credential network-admin

# 仅预览：默认打印可视化流程并退出
rauto tx-workflow ./workflow.json --dry-run

# 仅预览原始 JSON
rauto tx-workflow ./workflow.json --dry-run --json
```

**事务工作流 JSON 示例**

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

可直接改的示例文件：

- [templates/examples/core-vlan-workflow.json](templates/examples/core-vlan-workflow.json)

更复杂的示例文件：

- [templates/examples/fabric-change-workflow.json](templates/examples/fabric-change-workflow.json)

#### 循环与条件分支

工作流的 `blocks` 和事务块的 `steps` 都支持 `loop` 和 `choice`。循环体和各条件分支沿用所在层的 `blocks` 或 `steps` 键。在 `steps` 内展开的命令及其回滚操作仍属于同一个事务块。

将下面的工作流保存为 `inspect.json`。它会为每个标记为需要检查的端口生成一条查询命令。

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

预演结果中只有 `show interfaces Gi0/1`。`iterations` 和 `condition` 使用不带 `{{ }}` 的 MiniJinja 表达式。rauto 在设备执行前根据变量和连接上下文求值，表达式无法读取命令输出。

- `iterations` 的求值结果可以是列表或非负整数。`"3"` 会依次产生 0、1、2。`item_variable` 默认为 `item`，示例中的 `port` 和 `vars.port` 指向同一项。`loop.index` 从 1 开始，`loop.index0` 从 0 开始。嵌套循环结束后恢复外层变量。
- `choice` 按顺序检查布尔条件，只渲染第一个命中的分支。全部未命中时，渲染可选的 `else` 数组。
- 两个层级合计最多嵌套 16 层。访问节点、循环迭代和条件判断合计最多 1,000 次。展开后至少保留一个事务块，每个事务块至少包含一条命令。
- 使用 `whole_resource` 回滚时，`trigger_step_index` 从 0 开始，指向原始 `steps` 数组中的一项。如果该项是循环或分支，其展开后的最后一条命令成功后，整组资源才具备回滚条件。触发项展开为空时，校验失败。

### 多设备编排

```bash
# 终端中预览编排结构
rauto orchestrate ./orchestration.json --view

# Dry-run：打印标准化计划后退出
rauto orchestrate ./orchestration.json --dry-run

# 执行多设备计划
rauto orchestrate ./orchestration.json --record-level full

# 以 JSON 输出执行结果
rauto orchestrate ./orchestration.json --json
```

**编排计划 JSON 示例**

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

`targets` 中的每一项都必须是已保存连接的名称。不再支持内联目标对象或在
任务内覆盖连接参数；请改为使用已保存连接本身的属性和变量。

`rollback_on_stage_failure=true` 表示同一 stage 内某个目标失败后，会对该
stage 中其它已经成功的目标执行补偿回滚。`rollback_completed_stages_on_failure=true`
表示后续 stage 失败时，还会按 stage 逆序对之前已完成 stage 的成功目标执行补偿回滚。

**已保存设备组示例**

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

`core` 和 `access` 设备组必须已存在于 rauto 中。可在 Web 工作台或通过
`rauto inventory group` 管理组内的已保存连接。

可直接改的示例文件：

- [templates/examples/campus-vlan-orchestration.json](templates/examples/campus-vlan-orchestration.json)

更复杂的示例文件：

- [templates/examples/fabric-advanced-orchestration.json](templates/examples/fabric-advanced-orchestration.json)
- [templates/examples/linux-image-rollout-orchestration.json](templates/examples/linux-image-rollout-orchestration.json)
- [templates/examples/linux-image-export-and-transfer-workflow.json](templates/examples/linux-image-export-and-transfer-workflow.json)
- [templates/examples/linux-image-export-and-transfer-with-password-scp-workflow.json](templates/examples/linux-image-export-and-transfer-with-password-scp-workflow.json)
- [templates/examples/linux-image-load-and-restart-workflow.json](templates/examples/linux-image-load-and-restart-workflow.json)

说明：

- `stage.jobs` 定义阶段内的执行单元；每个 job 独立定义 `targets` / `target_groups` 与 `action`。
- `stage.strategy` / `stage.max_parallel` 控制 job 级并发；`job.strategy` / `job.max_parallel` 控制目标级并发。
- `targets` 必须引用已保存连接名。
- `target_groups` 选择 rauto 中持久化的设备组，`target_tags` 选择已保存连接的标签；多个组和标签使用并集语义。
- 设备组和标签匹配结果按已保存连接名去重。
- `tx_workflow` job 只能选择一种来源：
  - 内联 `workflow`
  - 已保存的 `workflow_template_name`，可选 `workflow_vars`
- 多设备编排当前已同时支持 Web UI 与 CLI。

### 可复用执行模板

`rauto` 现已支持将执行 JSON 存成可复用模板（SQLite），并在执行时进行变量渲染：

- `tx block templates`：`/api/tx-block-templates`
- `tx workflow templates`：`/api/tx-workflow-templates`
- `orchestration templates`：`/api/orchestration-templates`

以上三个路径都支持 `GET {路径}/{name}`，返回 `name`、`content` 和 `vars_schema`。
检查未保存的草稿时，可向 `POST {路径}/inspect` 发送
`{"content":"{\"fail_fast\":\"{{ vars.stop }}\"}"}`。响应只包含 `vars_schema`，
其中 `stop` 是必填的 `boolean` 字段。检查沿用模板访问权限，不保存草稿，也不连接设备。

字段按 JSON 源码首次引用的顺序排列，包含循环和条件分支中的裸表达式，
不包含局部变量、隐式连接字段或被引用模板内部的变量。显式写成 `vars.host` 则保留为用户输入。
`vars['site.name']` 对应完整键名 `site.name`，`vars.site.name` 则需要传入名为 `site` 的 JSON 对象。
只有每次引用都带 `default` 的变量才标为选填，子字段有默认值并不代表可以省略父对象。
类型是表单提示，提交时请使用真实 JSON 值，
例如循环次数传整数，循环项列表传数组。无需输入时返回 `[]`。
已保存模板即使存在语法错误也可读取，此时 `vars_schema` 为 `[]`，可通过 `/inspect` 获取 HTTP 400 错误详情。

执行接口新增模板输入（三选一模式：内联 JSON / 已保存模板名 / 模板内容）：

- `POST /api/tx/workflow`：
  - `workflow_template_name`
  - `workflow_template_content`
  - `workflow_vars`

使用 `workflow_template_name` 或 `workflow_template_content` 时，可以省略内联 `workflow`。rauto 会在执行前加载并渲染模板。
- `POST /api/orchestrate`：
  - `plan_template_name`
  - `plan_template_content`
  - `plan_vars`

在 `workflow.blocks` 中，通过 `tx_block_template_name` 或 `tx_block_template_content`
配合 `tx_block_template_vars` 引用可复用的事务块模板。

CLI 模板管理入口放在对应执行命令下面：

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

基于已保存模板执行：

```bash
rauto tx-workflow --template workflow-rollout --vars ./workflow-vars.json --dry-run
rauto orchestrate --template campus-rollout --vars-json '{"site":"dc-a"}' --view
```

变量渲染上下文说明：

- `vars`：请求里传入的 `*_vars`
- `connection`：单设备执行时的运行时连接参数（host/username/password/port/device_profile 等）；凭证只在内存中解析，如果是 saved connection，会额外提供 `connection.saved` 元数据
- `defaults`：编排执行时的全局默认连接参数（来自全局配置）
- `now`：当前时间（`rfc3339` / `timestamp_ms`）
- 支持顶层简写：`{{ peer_host }}` 会先查请求 vars，再回退当前目标连接参数。
- 支持直接连接对象引用：`{{ edge94.host }}`、`{{ edge94.password }}`、`{{ edge94.vars.site }}`。

模板运行时仍可按需访问 `username`、`password` 和 `enable_password`，但这些值来自当前选择的设备凭证，只存在于执行内存中，不会写回连接记录。

字符串字段支持模板语法（minijinja），例如：

```json
{
  "command": "scp /tmp/{{ image_file }} {{ edge94.username }}@{{ edge94.host }}:/tmp/{{ image_file }}"
}
```

Web UI（`Operations -> Orchestrated Delivery`）也已同步支持单独填写：

- `Tx Workflow` 的 `workflow_vars`
- `Orchestration` 的 `plan_vars`

### Inventory CLI

当前不再提供独立的 inventory 目标记录层。

saved connection 就是 inventory 目标的来源（包含 `enabled`、`labels` 和连接 `vars` 等元数据），
Inventory CLI 只负责成员关系型设备组的管理。

管理 group：

```bash
rauto inventory group list
rauto inventory group show access --json
rauto inventory group upsert access --file ./group-access.json
rauto inventory group delete access
```

Group JSON 结构：

```json
{
  "description": "Campus access switches",
  "hosts": ["edge-sw-01", "edge-sw-02"]
}
```

位置参数中的 group 名称为准，`upsert` 不再要求 JSON 中重复提供 `name` 字段。

## 目录结构

Rust 后端是单一 Cargo package。`src/domain/` 负责领域模型和规则，
`src/infrastructure/` 与 `src/interfaces/` 分别负责持久化和传输适配。

默认情况下，`rauto` 将运行时数据存储在 `~/.rauto/` 下。

默认运行时数据：

- `~/.rauto/rauto.db`（已保存连接、设备凭证元数据/密文、历史录制、黑名单、自定义设备 profile、托管模板）
- `~/.rauto/backups`（备份归档）
- `~/.rauto/uploads`（供 Web/API SFTP 上传的暂存文件）
- `~/.rauto/keys`（Web/API 凭证允许使用的私钥文件）

启动时会自动创建这些运行时目录。

```
~/.rauto
├── rauto.db                # SQLite 运行时数据存储
├── backups/                # 备份归档 (*.tar.gz)
├── uploads/                # Web/API 上传暂存目录
└── keys/                   # Web/API 私钥文件
```

## 配置选项

顶层帮助只列出命令、帮助和版本选项。连接和执行选项在对应子命令的 `--help` 和静态补全中展示；显式传入不属于该功能的选项会报错。选项按设备、批量目标、输入与执行、解析与输出、录制、重试、帮助分组排序；服务、发现和管理命令优先展示各自的配置。共享设备选项可以放在子命令前后。模板和设备 Profile 统一从 SQLite 加载。

| 参数                            | 环境变量                            | 描述                                                                                     |
| ------------------------------- | ----------------------------------- | ---------------------------------------------------------------------------------------- |
| `--device`                     | -                                   | 按名称选择已保存设备（`-d`）                                                              |
| `--host`                        | -                                   | 设备主机名或 IP（`-H`）                                                                  |
| `--ssh-port`                    | -                                   | SSH 端口 (默认: 22)                                                                      |
| `--credential`                  | -                                   | 可复用设备凭证的名称或 ID                                                                |
| `--device-profile`              | -                                   | 设备类型/profile（`-D`；默认：`autodetect`；例如：`huawei`、`linux`、`fortinet`、`cisco_ios`） |
| `--linux-shell-flavor`          | -                                   | Linux shell 退出码解析档位：`posix`（兼容 `bash`）或 `fish`                              |
| `--ssh-security`                | -                                   | SSH 安全档位（默认：`legacy-compatible`）：`secure`、`balanced`、`legacy-compatible`     |
| `--force-autodetect`            | -                                   | 忽略已缓存的 autodetect 结果并重新探测目标设备                                           |
| `--save-device`                | -                                   | 以指定名称保存当前有效设备配置和凭证引用（`-S`、`--save`）                                  |
| `--session-retries`             | `RAUTO_SESSION_RETRIES`             | 普通命令/交互式命令发生瞬时故障时的重试次数（默认：`0`）                                 |
| `--retry-initial-backoff-ms`    | `RAUTO_RETRY_INITIAL_BACKOFF_MS`    | 首次重试等待毫秒数（默认：`200`）                                                        |
| `--retry-max-backoff-ms`        | `RAUTO_RETRY_MAX_BACKOFF_MS`        | 指数退避最大毫秒数（默认：`2000`）                                                       |
| `--retry-authentication-errors` | `RAUTO_RETRY_AUTHENTICATION_ERRORS` | 同时重试认证拒绝（默认关闭）                                                             |

常用短选项速查：

- 连接：`-H/--host`、`--credential`、`-P/--ssh-port`、`-D/--device-profile`、`-d/--device`、`-S/--save-device`
- 交互式命令：`-t/--template`、`-f/--file`、`-v/--vars`、`-r/--record-file`、`-l/--record-level`
- Exec：`-m/--mode`、`-t/--template`、`-v/--vars`、`-r/--record-file`、`-l/--record-level`
- Show：`-m/--mode`、`-r/--record-file`、`-l/--record-level`
- 事务工作流：`-t/--template`、`-v/--vars`、`-r/--record-file`、`-l/--record-level`

常用命令级参数：

- `exec --mode <mode>` / `exec -m <mode>`：在指定模式下执行原始命令，例如 `Enable`、`Config`、`Shell`；也支持 `Enable,Config` 这类逗号/竖线分隔的候选列表。
- `exec` 不带 `--mode`：使用当前 profile 的 `default_mode`；不会根据 `show ...`、`interface ...` 这类命令文本自动判断模式。
- `show <object>`：执行内置 show 对象，例如 `version`、`interfaces`、`route`、`arp`。
- `show --list`：列出可用 show 对象。可配合 `--device-profile` 缩小范围。
- `show --no-parse`：关闭默认 TextFSM 解析，只展示原始输出。
- `show --print-command`：执行前打印内部解析出的设备命令。
- `show object set/list/delete`：管理保存到 SQLite 的 profile 级自定义 show object。同一 profile 和 object 下，自定义对象会覆盖内置 show 映射。
- `--force-autodetect`：跳过本地 `host:port` autodetect 缓存，重新探测并刷新缓存。适合设备更换、同 IP/端口后的设备类型变化等特殊情况。
- `--session-retries <N>`：普通命令和交互式命令遇到连接、初始化、传输或通道断开等瞬时故障时执行有界重试。退避从 `--retry-initial-backoff-ms` 开始，指数增长到 `--retry-max-backoff-ms`。
- 重试默认关闭，并具有“至少执行一次”语义：设备可能已经应用命令，但连接在返回提示符前断开。只应为可安全重复的命令开启。事务、工作流和上传不会自动重试；认证拒绝只有显式设置 `--retry-authentication-errors` 后才会重试。
- `exec/interactive --parse-textfsm`：启用 TextFSM 解析命令输出；不传时默认跳过 TextFSM，除非你指定了手动模板。
- `exec/interactive --textfsm-template <path>`：使用指定 TextFSM 模板文件解析命令输出。对 `exec --template` 和 `interactive` 可以重复传多个，按命令顺序匹配；数量不足时复用最后一个模板。
- `show/exec/interactive --textfsm-strict-errors`：严格保留 TextFSM `-> Error` 规则，不在解析前过滤。
- `show/exec/interactive --textfsm-excel <file.xlsx>`：把 TextFSM 解析成功的表格行导出为 Excel。
- `textfsm template ...`：管理保存到 SQLite 的自定义 TextFSM 模板。
- `textfsm mapping ...`：管理自定义 `(device profile, command) -> TextFSM template` 映射。启用解析且没有显式指定模板文件时，自定义映射优先级高于内置 NTC 模板。
- `exec --template <name> --vars <file>`：为已保存命令模板加载 JSON 变量文件。
- `interactive --template <name>` / `interactive -t <name>`：运行已保存的交互式命令模板。
- `interactive --file <path>` / `interactive -f <path>`：从 TOML 文件运行临时交互式命令模板。
- `interactive --vars <file>` / `interactive -v <file>` / `interactive --vars-json <json>`：为交互式命令模板提供文件变量或内联 JSON 变量。
- `template --dry-run`：只渲染模板，不在目标上执行。
- 工作流步骤的 `run.mode`：指定每个操作的执行模式。
- `tx-workflow --dry-run`：只打印计划中的工作流，而不真正执行。

录制/回放相关参数（命令级参数）：

- `exec/interactive/tx-workflow --record-file <path>` / `-r <path>`：执行后保存录制 JSONL。
- `exec/interactive/tx-workflow --record-level <key-events-only|full>` / `-l <level>`：录制粒度。
- `session`：展示最近一条已保存的会话记录。
- `session list [device] [--limit N] [--json]`：按时间倒序列出会话记录。
- `session show [record_id] [--device <name>] [--json|--raw]`：展示记录详情；不传 ID 时展示符合条件的最近一条。
- `session delete <record_id> [--device <name>]`：删除已保存的会话记录。
- `session replay [record_file] [--id <record_id>] [--device <name>] [--list]`：检查数据库记录或 JSONL 文件。
- `session replay [record_file] [--id <record_id>] [--device <name>] --command <cmd> [--mode <mode>]`：回放单条命令输出。
- 回放得到的 `SessionEvent::CommandOutput` 可能额外包含 `exit_code`，尤其适用于 Linux shell 类流程。

## 模板语法

`rauto` 使用 Minijinja，它与 Jinja2 兼容。

**示例 `configure_vlan.j2`：**

```jinja
conf t
{% for vlan in vlans %}
vlan {{ vlan.id }}
 name {{ vlan.name }}
{% endfor %}
end
```

**示例变量：**

```json
{
  "vlans": [
    { "id": 10, "name": "市场部" },
    { "id": 20, "name": "工程部" }
  ]
}
```

## 贡献代码

欢迎贡献代码！请随时提交 Pull Request。

1. Fork 本仓库
2. 创建你的特性分支 (`git checkout -b feature/amazing-feature`)
3. 提交你的更改 (`git commit -m 'Add some amazing feature'`)
4. 推送到分支 (`git push origin feature/amazing-feature`)
5. 提交 Pull Request

## 许可证

Apache License 2.0
