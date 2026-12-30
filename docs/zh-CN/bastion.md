# 跳板机接入 v1

[English](../en/bastion.md) | [简体中文](bastion.md)

原生终端客户端先完成[只读连接同步](inventory-sync.md)，再按需打开 WebSocket。只支持普通 `rauto serve`、`rauto web` 或嵌入式服务的 Web 管理会话，不开放给只读会话、Agent、gRPC 或浏览器页面。无需迁移数据库。

## 部署

```sh
cargo build --locked --no-default-features --features cli,server --bin rauto
target/debug/rauto serve --bind 127.0.0.1 --port 3000 \
  --enable-terminal-proxy --enable-connection-tunnel
```

按需保留开关。嵌入式调用使用 `serve_with_options` 的 `ServeOptions.bastion`，类型为 `BastionOptions`。

| 参数 | 环境变量 | 默认值 |
| --- | --- | --- |
| `--enable-terminal-proxy` | `RAUTO_ENABLE_TERMINAL_PROXY=1` | 关闭 |
| `--bastion-strict-host-key` | `RAUTO_BASTION_STRICT_HOST_KEY=true` | 关闭，默认首次自动信任 |
| `--enable-shared-terminal-session` | `RAUTO_ENABLE_SHARED_TERMINAL_SESSION=1` | 关闭，需同时开启托管终端 |
| `--shared-session-detach-grace-secs` | `RAUTO_SHARED_SESSION_DETACH_GRACE_SECS` | 30 秒，0 表示不保留重连窗口 |
| `--enable-connection-tunnel` | `RAUTO_ENABLE_CONNECTION_TUNNEL=1` | 关闭 |
| `--max-proxy-sessions` | `RAUTO_MAX_PROXY_SESSIONS` | 32，两种模式共享，含建链中 |
| `--proxy-idle-timeout-secs` | `RAUTO_PROXY_IDLE_TIMEOUT_SECS` | 1800 秒 |
| `--proxy-max-lifetime-secs` | `RAUTO_PROXY_MAX_LIFETIME_SECS` | 28800 秒 |

连接数、空闲和总时长上限均为正整数。建链使用设备 `connect_timeout_secs`，默认 60 秒，最多 300 秒。心跳和调整窗口不延长空闲时间。退出登录、会话失效、服务关闭、超时或设备断开都会结束转发。仅共享终端允许客户端断线后重新附着。

**安全边界**：生产环境使用受信任的 HTTPS/WSS 网关，转发 HTTP/1.1 Upgrade 和 Cookie，禁用缓存，网关超时应容许空闲会话。客户端不发 `Origin`；服务拒绝所有携带 `Origin` 的请求，网关不要剥离该头。Web 管理者也可以修改清单，稳定 ID 不能代替网络访问控制；应通过出站 ACL 限制服务进程可达的设备和端口。原始代理不执行命令黑名单或工作流审批，托管终端拥有目标账号的交互权限。

### 托管终端的主机信任

**默认行为变更**：隔离与共享托管终端对清单中已启用的设备采用首次自动信任（TOFU）。首次与某个主机和端口完成 SSH 握手时，rauto 会在**发送登录凭证之前**将主机密钥指纹写入 `$RAUTO_HOME/bastion_known_hosts`（默认 `~/.rauto/bastion_known_hosts`）。审计事件 `host_key_tofu_pinned` 记录连接 ID、主机、端口、算法和 SHA-256 指纹。即使随后登录失败，该记录也会保留。再次连接时必须匹配原指纹。

并发首连时只有实际写入指纹的请求会记录首次信任事件。等待文件锁期间取消不会保存指纹。可通过 `trace_id` 区分严格模式未预置（`host_key_missing`）、指纹冲突（`host_key_changed`）和存储错误（`host_key_store_failed`）。

TOFU 无法识别首次连接时的冒充者。在不可信网络中或需要沿用旧策略时，启动 `serve` 或 `web` 时加上 `--bastion-strict-host-key`，或设置 `RAUTO_BASTION_STRICT_HOST_KEY=true`；嵌入式服务设置 `options.bastion.host_key_policy = rauto::HostKeyPolicy::Strict`。严格模式拒绝未知端点且不会自动写入记录。请先通过设备控制台或可信配置管理系统核验指纹，再为每个端点预置一条记录。使用 rneter 指纹格式，而非 OpenSSH 公钥格式：

```text
edge.example.net:22 ssh-ed25519 SHA256:<已核实的指纹>
[2001:db8::1]:2222 ssh-ed25519 SHA256:<已核实的指纹>
```

主机名必须与清单一致。仅允许服务账户读写和锁定该文件（Unix 建议 `0600`）。备份和恢复不包含此文件，迁移服务时需单独保留。两种策略下，指纹变更、记录冲突或文件读写失败都会阻止认证并返回 `host_key_untrusted`。轮换时请独立核验新指纹，再替换对应记录。不要删除整个文件来解决指纹不匹配，否则所有端点都将失去原有的信任记录。

当前清单仅标识 SSH，不按端口猜测 Telnet。托管终端使用绑定的登录凭证，只有共享模式会为自动化模式切换加载 Enable 口令。支持密码、服务端私钥文件、非 Windows 的服务端 SSH Agent，以及 Linux 上通过 `memfd` 和 `/proc/self/fd` 使用的内联私钥。直接使用的密钥请选 Ed25519/ECDSA，rneter 交互接口禁用直接 RSA 私钥。`balanced` 使用现代算法，`legacy-compatible` 可在协商失败时回退；当前 rneter 交互接口不能强制 `secure`，该模式返回 `unsupported_security_profile`，不降级。需要客户端认证策略时使用隧道。

## 客户端协议

1. 复用 `POST /api/auth/login` 返回的 Cookie。请求 `GET /api/integrations/v1/capabilities?include=bastion`，按 `terminal.proxy`、`tunnel.connect` 分别展示入口。旧版本返回 `400 invalid_query` 或能力缺失时隐藏相应入口，不影响普通同步或本地跳板。启用时 `limits` 额外返回 `max_proxy_sessions`、`proxy_idle_timeout_secs`、`proxy_max_lifetime_secs`。不带 `include` 的响应不变。
2. 使用已启用且端点完整的 `connection_id`，建议传入单条连接的 `revision` 作为 `expected_revision`，不是目录修订。只能传下方列出的参数，不能指定主机、端口或认证材料。
3. 用同一 Cookie 升级连接。等待 `ready` 后才发业务帧；客户端每条消息和每帧最多 65536 字节。忽略服务端新增的 JSON 字段。双向二进制为原始字节，不保证消息边界对应字符、命令或 SSH 数据包。

**托管终端**：`GET /api/integrations/v1/terminals/{connection_id}?expected_revision=7&cols=120&rows=36&term=xterm-256color`。行列为 1–4096，终端类型为 1–64 个 ASCII 字母、数字或 `-._+`，示例即默认窗口和类型。文本帧示例（依次为服务端就绪、客户端调整窗口、客户端心跳、服务端应答、服务端结束）：

```jsonl
{"type":"ready","session_id":"term_01","connection_id":"conn_01","protocol":"ssh","device_name":"edge"}
{"type":"resize","cols":140,"rows":42}
{"type":"ping","ts":1735000000}
{"type":"pong","ts":1735000000}
{"type":"closed","reason":"eof"}
```

`closed` 为尽力发送，rneter 未提供退出码。其他原因包括 `idle_timeout`、`max_lifetime`、`session_expired`、`server_shutdown`、`protocol_error` 和 `upstream_error`。

### 共享托管终端

启动时加 `--enable-terminal-proxy --enable-shared-terminal-session`。确认 `?include=bastion` 声明 `terminal.shared_session` 后，用 `GET /api/integrations/v1/terminals/{connection_id}?mode=shared&expected_revision=7` 升级。连接必须显式配置设备 profile，不会为自动探测另开 SSH。省略 `mode` 或使用 `mode=isolated` 仍是原有独立终端。隧道不支持共享参数。

`ready` 增加 `mode`、`shared_session_id`、`owner`、`device_profile` 和 `device_mode`（尚未识别时为 `null`）。等待设备提示符后，使用同一登录 Cookie，在 `POST /api/exec/batch-execute`、`/api/interactive/batch-execute`、`/api/tx/workflow` 或 `/api/orchestrate` 正文中添加绑定。例如：

```json
{"targets":["edge"],"command":"show clock","shared_session_id":"shs_01","shared_session_policy":"require_shared","pre_exec_policy":"reject_dirty_line"}
```

- 不传绑定字段或指定 `isolated` 时使用原连接池。`require_shared` 要求明确的 ID，指定 ID 时只能命中一个匹配目标；跨登录返回 403，会话失效或设备 profile、SSH 安全策略、Shell 类型、输出编码不匹配时返回 `409 shared_session_unavailable`。`attach_if_active` 不传 ID 时逐目标匹配当前登录的共享终端，无匹配才使用连接池。
- 默认不发送回车探测。未提交输入返回 `409 terminal_input_dirty`，无法确认提示符时返回 `409 terminal_prompt_unavailable`。只有用户确认丢弃当前行后才能指定 `clear_line` 并传入 ID：若有脏输入，发送 Ctrl+C，最多等待两秒确认新提示符。
- 终端收到 `control_changed`、`owner: automated` 时禁用键盘，保存 `run_id`。误发输入返回 `input_rejected`；窗口变化延至归还控制权。收到 `control_changed`、`owner: interactive` 后恢复输入，并读取 `status` 和 `device_mode`。归还时若无法确认最新提示符，`device_mode` 为 `unknown`，不要沿用旧模式。
- 发送 `{"type":"cancel_exec","run_id":"run_01"}` 申请取消。对应的 `exec_notice` 仅报告 `cancellation_requested` 或 `run_not_active`，不代表最终结果。如果自动化已接管终端但仍在等待设备锁，取消后无需等设备空闲，也不会下发待执行的命令。已开始的步骤或事务在安全边界处理取消，不中断回滚。
- 同一登录和目标只允许一个交互端。断线后在 `limits.shared_session_detach_grace_secs` 内追加 `&resume_session_id=shs_01` 重连；保留原配额和总时长，不重放离线数据。慢客户端可能收到 `closed`、`reason: resync_required`。断开不取消正在执行的任务；宽限期结束且任务完成后释放连接。
- 审计按 `shared_session_id`、`connection_id`、`trace_id` 和 `run_id` 关联。人工输入不录制，自动化录制带有 `source: automated` 和 `run_id`，不保存原始分片。私密应答暂停回显直到下一个提示符；含敏感变量时可能暂停整次回显。只有提示和应答均可公开时才设 `record_input = true`。不要把秘密硬编码为普通命令。

### 本地执行前渲染

`POST /api/interactive/render` 接受 `template_name`、`builtin_template_name`、`content` 三选一，以及可选 `vars`、`default_mode`。例如 `{"content":"name='check'\ncommand='show {{item}}'","vars":{"item":"clock"},"default_mode":"Enable"}`。返回 rneter `CommandFlow` JSON，不连接设备或解析已保存的连接凭证。结果可能含调用方传入的应答，不应缓存或记录。客户端可用本地 `rneter::session::live::ShellIo` 接管自己的 PTY，无需引入 rauto 数据库。

### 其他代理与错误

**连接隧道**：`GET /api/integrations/v1/tunnels/{connection_id}?expected_revision=7`。收到 `{"type":"ready","session_id":"tun_01","connection_id":"conn_01"}` 后只传二进制和 WebSocket 原生控制帧，关闭即流结束。rauto 不读取凭证库、不验证 TCP 内层协议。客户端必须自行验证目标主机密钥，并用本机密钥或 Agent 完成 SSH/SFTP 认证。

**失败与审计**：升级前为 `{code,message,trace_id}`，包括 `401 unauthorized`、`403 forbidden`、`400 invalid_query`、`400 invalid_upgrade`、`404 connection_not_found`、`409 snapshot_changed`、`429 too_many_sessions`。升级后建链失败返回 `{"type":"error","code":"host_key_untrusted","message":"Cannot open upstream session","trace_id":"trace_01"}` 等事件后关闭。按 `trace_id`、`session_id` 查找 `bastion session` 日志，记录连接 ID、模式、直接对端（可能是反向代理）、起止、耗时及原因，不记录终端内容。嵌入式服务须自行禁用底层 WebSocket/SSH 帧跟踪和敏感请求头日志。
