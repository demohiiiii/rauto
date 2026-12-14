# Managed Agent control

[English](agent-control.md) | [简体中文](../zh-CN/agent-control.md)

`rauto agent` opens an outbound gRPC stream to receive tasks and report runtime
status and device inventory. Remote control requires no inbound access to the
local API. For a standalone workbench, use `rauto web`.

```sh
rauto agent \
  --netfact-endpoint http://127.0.0.1:50051 \
  --netfact-space east \
  --netfact-create-space \
  --netfact-agent-id rauto-east
```

The endpoint and space are required, and cannot change through an API. Source ID
is optional and defaults to `rauto-<hostname>`. Password mode uses
`--netfact-username` and `--netfact-password-env` instead of the source ID; first
provision the Agent account and grant access to the space. See `rauto agent --help`
for TLS options and environment variables.

## Local listener and reporting

The local listener defaults to `127.0.0.1:8123`; `--port 0` assigns an ephemeral
port. `--agent-token` / `RAUTO_AGENT_TOKEN` optionally protects that listener and
is required for non-loopback binding. It is separate from database authentication.
`--heartbeat-interval` / `RAUTO_AGENT_HEARTBEAT_INTERVAL` defaults to 30 seconds
and accepts 1–3600. `--probe-report-interval` /
`RAUTO_AGENT_PROBE_REPORT_INTERVAL` defaults to 300 seconds; zero disables
periodic device probes. Agent identity is the source ID in open mode or username
in password mode.

Each space/Agent has one control channel, up to 16 concurrent tasks, and 16 MiB
messages with 4 KiB reserved for task framing. Configuration ingestion chunking
is independent; task uploads and results are not chunked. A second channel is
rejected until the first closes. Lost channels reconnect with bounded backoff;
pending calls fail and are not replayed. Timeout/cancellation requests best-effort
cancellation but cannot undo completed device operations or cancel an already
accepted asynchronous job. Use asynchronous task IDs/events/callbacks for long
operations, and never infer non-execution from a disconnect.
