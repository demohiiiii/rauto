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
| `--enable-connection-tunnel` | `RAUTO_ENABLE_CONNECTION_TUNNEL=1` | Off |
| `--max-proxy-sessions` | `RAUTO_MAX_PROXY_SESSIONS` | 32 across both modes, including handshakes |
| `--proxy-idle-timeout-secs` | `RAUTO_PROXY_IDLE_TIMEOUT_SECS` | 1800 seconds |
| `--proxy-max-lifetime-secs` | `RAUTO_PROXY_MAX_LIFETIME_SECS` | 28800 seconds |

Limits must be positive. Setup uses the saved `connect_timeout_secs` (default 60, capped at 300 seconds). Heartbeats and window changes do not reset the idle timer. Logout, session expiry, service shutdown, timeouts and either peer disconnecting end forwarding.

**Security boundary:** use a trusted HTTPS/WSS gateway in production. Forward HTTP/1.1 Upgrade and Cookie, disable caching and allow idle connections. Native clients omit `Origin`; the service rejects any request carrying it. Do not strip it at the gateway. Web managers can edit inventory, so stable IDs are not network access controls. Restrict outbound addresses and ports with network ACLs. Raw streams do not enforce command blacklists or workflow approvals. A managed terminal grants interactive access as the target account.

### Pin the SSH host for managed terminals

Verify the algorithm and SHA-256 fingerprint through a trusted console or configuration system. Install one entry per endpoint in `$RAUTO_HOME/bastion_known_hosts` (default `~/.rauto/bastion_known_hosts`). This uses rneter fingerprints, not OpenSSH public key records. Example placeholders:

```text
edge.example.net:22 ssh-ed25519 SHA256:<verified-fingerprint>
[2001:db8::1]:2222 ssh-ed25519 SHA256:<verified-fingerprint>
```

Match the inventory hostname exactly. Restrict read, write and locking access to the service account (`0600` on Unix). Backup and restore exclude this file. Missing, conflicting or changed pins prevent authentication. Verify rotations independently before replacing an entry.

Inventory currently identifies SSH endpoints only; ports do not imply Telnet. The terminal uses the bound login credential, never the Enable password. Supported methods are password, server-side key file, server-side SSH Agent on non-Windows systems and inline keys on Linux via `memfd` and `/proc/self/fd`. Use Ed25519/ECDSA for direct keys; rneter disables direct RSA keys in interactive sessions. `balanced` uses modern algorithms; `legacy-compatible` allows a fallback on negotiation failure. The interactive API cannot enforce `secure`, so this profile returns `unsupported_security_profile` rather than downgrading. Use a tunnel for client-managed policies.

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

**Connection tunnel:** `GET /api/integrations/v1/tunnels/{connection_id}?expected_revision=7`. After `{"type":"ready","session_id":"tun_01","connection_id":"conn_01"}`, use only binary messages and native WebSocket control frames. Close means EOF. rauto does not consult the credential store or inspect the inner TCP protocol. The client must verify the device host key and authenticate SSH/SFTP with its own keys or agent.

**Errors and audit:** before upgrade expect `{code,message,trace_id}` including `401 unauthorized`, `403 forbidden`, `400 invalid_query`, `400 invalid_upgrade`, `404 connection_not_found`, `409 snapshot_changed` or `429 too_many_sessions`. Setup failures after upgrade send an event such as `{"type":"error","code":"host_key_untrusted","message":"Cannot open upstream session","trace_id":"trace_01"}` before closing. Correlate `bastion session` logs by `trace_id` and `session_id`. They record the connection ID, mode, immediate peer (possibly a reverse proxy), start, end, duration and reason, not terminal contents. Embedded hosts must disable low-level WebSocket/SSH frame tracing and sensitive header logging.
