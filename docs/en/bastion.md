# Bastion access v1

[English](bastion.md) | [简体中文](../zh-CN/bastion.md)

Native terminal clients can open a WebSocket after [inventory sync](inventory-sync.md). Only Web manager sessions on `rauto serve`, `rauto web` or the embedded HTTP service can use these routes. They are not available to inventory-only sessions, Agent, gRPC or browser pages. No database migration is required.

## Deployment

```sh
cargo build --locked --no-default-features --features cli,server --bin rauto
target/debug/rauto serve --bind 127.0.0.1 --port 3000 \
  --enable-terminal-proxy --enable-connection-tunnel
```

Enable only the modes you need. Embedded hosts set `ServeOptions.bastion` (`BastionOptions`) when calling `serve_with_options`.

| Flag | Environment | Default |
| --- | --- | --- |
| `--enable-terminal-proxy` | `RAUTO_ENABLE_TERMINAL_PROXY=1` | Off |
| `--bastion-strict-host-key` | `RAUTO_BASTION_STRICT_HOST_KEY=true` | Off; trust on first use |
| `--enable-shared-terminal-session` | `RAUTO_ENABLE_SHARED_TERMINAL_SESSION=1` | Off; also requires the terminal proxy |
| `--shared-session-detach-grace-secs` | `RAUTO_SHARED_SESSION_DETACH_GRACE_SECS` | 30 seconds; 0 disables reattachment |
| `--enable-connection-tunnel` | `RAUTO_ENABLE_CONNECTION_TUNNEL=1` | Off |
| `--max-proxy-sessions` | `RAUTO_MAX_PROXY_SESSIONS` | 32 across both modes, including handshakes |
| `--proxy-idle-timeout-secs` | `RAUTO_PROXY_IDLE_TIMEOUT_SECS` | 1800 seconds |
| `--proxy-max-lifetime-secs` | `RAUTO_PROXY_MAX_LIFETIME_SECS` | 28800 seconds |

Session count, idle timeout and lifetime must be positive. Setup uses the saved `connect_timeout_secs` (default 60, capped at 300 seconds). Heartbeats and window changes do not reset the idle timer. Logout, session expiry, service shutdown, timeouts and upstream disconnects end forwarding. Only shared terminals can survive a client disconnect.

**Security boundary:** use a trusted HTTPS/WSS gateway in production. Forward HTTP/1.1 Upgrade and Cookie, disable caching and allow idle connections. Native clients omit `Origin`; the service rejects any request carrying it. Do not strip it at the gateway. Web managers can edit inventory, so stable IDs are not network access controls. Restrict outbound addresses and ports with network ACLs. Raw streams do not enforce command blacklists or workflow approvals. A managed terminal grants interactive access as the target account.

### SSH host trust for managed terminals

**Default change:** isolated and shared terminals now use trust on first use (TOFU) for enabled inventory devices. On the first SSH handshake for a host and port, rauto saves the host key fingerprint in `$RAUTO_HOME/bastion_known_hosts` (default `~/.rauto/bastion_known_hosts`) **before sending login credentials**. The `host_key_tofu_pinned` audit event records the connection ID, host, port, algorithm and SHA-256 fingerprint. A failed login does not remove the pin. Subsequent connections must match it.

Only the request that actually writes a new pin emits the first-use event. Cancelling a request while it waits for the file lock does not add a pin. Use `trace_id` to distinguish missing strict-mode entries (`host_key_missing`), conflicts (`host_key_changed`) and storage failures (`host_key_store_failed`).

TOFU cannot detect an impostor on first contact. For untrusted networks or to keep the previous behavior, start `serve` or `web` with `--bastion-strict-host-key`, set `RAUTO_BASTION_STRICT_HOST_KEY=true`, or set `options.bastion.host_key_policy = rauto::HostKeyPolicy::Strict` when embedding. Strict mode rejects unknown endpoints without adding entries. Verify each fingerprint through a trusted console or configuration system and provision one entry per endpoint. Use rneter fingerprints, not OpenSSH public key records:

```text
edge.example.net:22 ssh-ed25519 SHA256:<verified-fingerprint>
[2001:db8::1]:2222 ssh-ed25519 SHA256:<verified-fingerprint>
```

Match the inventory hostname exactly. Restrict read, write and locking access to the service account (`0600` on Unix). Backup and restore exclude this file; preserve it separately when moving the service. In both modes, a changed or conflicting key or a storage error blocks authentication with `host_key_untrusted`. Verify rotations independently before replacing an entry. Do not delete the file to resolve a mismatch: this would reset trust for every endpoint.

Inventory currently identifies SSH endpoints only; ports do not imply Telnet. The terminal uses the bound login credential. Only shared mode loads the Enable password for automated mode changes. Supported methods are password, server-side key file, server-side SSH Agent on non-Windows systems and inline keys on Linux via `memfd` and `/proc/self/fd`. Use Ed25519/ECDSA for direct keys; rneter disables direct RSA keys in interactive sessions. `balanced` uses modern algorithms; `legacy-compatible` allows a fallback on negotiation failure. The interactive API cannot enforce `secure`, so this profile returns `unsupported_security_profile` rather than downgrading. Use a tunnel for client-managed policies.

## Client protocol

1. Keep the Cookie from `POST /api/auth/login` in memory. Call `GET /api/integrations/v1/capabilities?include=bastion` and check `terminal.proxy` and `tunnel.connect` independently. Hide missing modes, including on `400 invalid_query` from older servers, without breaking ordinary sync or local jump hosts. When enabled, `limits` also contains `max_proxy_sessions`, `proxy_idle_timeout_secs` and `proxy_max_lifetime_secs`. Plain capabilities are unchanged.
2. Choose an enabled `connection_id` with a complete endpoint. Send its individual `revision` as the optional `expected_revision`, not a catalog revision. Only the parameters below are accepted. Never supply a host, port or credentials.
3. Upgrade with the same Cookie. Wait for `ready` before sending application data. The client limit is 65536 bytes per frame and message. Ignore extra server JSON fields. Binary data is a byte stream in both directions; frame boundaries need not match characters, commands or SSH packets.

**Managed terminal:** `GET /api/integrations/v1/terminals/{connection_id}?expected_revision=7&cols=120&rows=36&term=xterm-256color`. Dimensions are 1–4096; the terminal name is 1–64 ASCII letters, digits or `-._+`. The example shows the default dimensions and type. Text messages below show server readiness, client resize, client heartbeat, server reply and server closure in order:

```jsonl
{"type":"ready","session_id":"term_01","connection_id":"conn_01","protocol":"ssh","device_name":"edge"}
{"type":"resize","cols":140,"rows":42}
{"type":"ping","ts":1735000000}
{"type":"pong","ts":1735000000}
{"type":"closed","reason":"eof"}
```

`closed` is best effort; rneter does not expose an exit code. Other reasons include `idle_timeout`, `max_lifetime`, `session_expired`, `server_shutdown`, `protocol_error` and `upstream_error`.

### Shared managed terminals

Start with `--enable-terminal-proxy --enable-shared-terminal-session`. Check for `terminal.shared_session` with `?include=bastion` before upgrading `GET /api/integrations/v1/terminals/{connection_id}?mode=shared&expected_revision=7`. Configure an explicit device profile: the server will not open a second SSH connection to probe it. Omitting `mode` or specifying `mode=isolated` preserves the independent terminal. Tunnels do not accept sharing options.

The `ready` event adds `mode`, `shared_session_id`, `owner`, `device_profile` and `device_mode` (`null` until identified). Wait for the device prompt. With the same login Cookie, include the binding in `POST /api/exec/batch-execute`, `/api/interactive/batch-execute`, `/api/tx/workflow` or `/api/orchestrate`. Example:

```json
{"targets":["edge"],"command":"show clock","shared_session_id":"shs_01","shared_session_policy":"require_shared","pre_exec_policy":"reject_dirty_line"}
```

- Omitting the binding or selecting `isolated` uses the regular pool. `require_shared` needs an ID. An explicit ID must match a single target and the same login. Another login gets 403; a stale binding or mismatched profile, SSH policy, shell flavor or encoding gets `409 shared_session_unavailable`. Without an ID, `attach_if_active` checks each target and uses the pool only when there is no matching session.
- The server does not send Enter to probe a prompt. Unsubmitted input returns `409 terminal_input_dirty`; an unrecognized prompt returns `409 terminal_prompt_unavailable`. Only after the user confirms discarding the line, send `clear_line` with an explicit ID. For dirty input the server sends Ctrl+C and waits up to two seconds for a fresh prompt.
- On `control_changed` with `owner: automated`, disable the keyboard and retain `run_id`. Stray input gets `input_rejected`; the latest resize is applied when control returns. Re-enable input on `control_changed` with `owner: interactive` and read `status` and `device_mode`. If the latest prompt cannot be confirmed at handoff, `device_mode` is `unknown`; do not reuse the previous mode.
- Send `{"type":"cancel_exec","run_id":"run_01"}` to request cancellation. The matching `exec_notice` reports `cancellation_requested` or `run_not_active`, not the final outcome. If automation owns the terminal but is still waiting for the device lock, cancellation stops the wait without sending the pending commands. Steps and transactions already in progress handle cancellation at safe boundaries without interrupting rollback.
- Only one interactive client can attach per login and target. Reattach within `limits.shared_session_detach_grace_secs` using `&resume_session_id=shs_01`. This retains the original slot and lifetime without replaying missed output. Slow clients may receive `closed` with `reason: resync_required`. Disconnecting does not cancel automation. Once the grace period has elapsed and execution has ended, the server releases the connection.
- Correlate audit events by `shared_session_id`, `connection_id`, `trace_id` and `run_id`. Manual keystrokes are not recorded. Automated recordings include `source: automated` and `run_id`, not raw chunks. Private replies suppress output until the next prompt; sensitive variables can mute the entire run. Set `record_input = true` only for public prompts and replies. Never hard-code secrets in commands.

### Rendering for local execution

`POST /api/interactive/render` accepts exactly one of `template_name`, `builtin_template_name` and `content`, plus optional `vars` and `default_mode`. Example: `{"content":"name='check'\ncommand='show {{item}}'","vars":{"item":"clock"},"default_mode":"Enable"}`. The response is rneter `CommandFlow` JSON. The server neither connects to devices nor resolves saved credentials. Do not cache or log the result: it may contain answers supplied by the caller. A local client can use `rneter::session::live::ShellIo` with its own PTY without embedding rauto or opening its database.

### Other proxy modes and errors

**Connection tunnel:** `GET /api/integrations/v1/tunnels/{connection_id}?expected_revision=7`. After `{"type":"ready","session_id":"tun_01","connection_id":"conn_01"}`, use only binary messages and native WebSocket control frames. Close means EOF. rauto does not consult the credential store or inspect the inner TCP protocol. The client must verify the device host key and authenticate SSH/SFTP with its own keys or agent.

**Errors and audit:** before upgrade expect `{code,message,trace_id}` including `401 unauthorized`, `403 forbidden`, `400 invalid_query`, `400 invalid_upgrade`, `404 connection_not_found`, `409 snapshot_changed` or `429 too_many_sessions`. Setup failures after upgrade send an event such as `{"type":"error","code":"host_key_untrusted","message":"Cannot open upstream session","trace_id":"trace_01"}` before closing. Correlate `bastion session` logs by `trace_id` and `session_id`. They record the connection ID, mode, immediate peer (possibly a reverse proxy), start, end, duration and reason, not terminal contents. Embedded hosts must disable low-level WebSocket/SSH frame tracing and sensitive header logging.
