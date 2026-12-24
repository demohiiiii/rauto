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

Registration and changes to the reported device list still trigger a status check
when periodic probes are disabled. The Agent sends the ordered inventory first,
then probes that same snapshot after the server confirms the full device count.
It runs at most 64 background probes at a time, with a five-second timeout per
device. A newer inventory replaces unfinished probes. Failed reports are retried
on the next successful heartbeat or inventory check. A failed status report does
not force an unchanged, confirmed inventory to be resent.

Manual HTTP and gRPC probes share a separate limit of 64 concurrent connections
per Agent. Within one request, duplicate names and `.toml` aliases trigger one
probe per saved connection. Each input still gets a result under its original name.

Each space/Agent has one control channel, up to 16 concurrent tasks, and 16 MiB
messages with 4 KiB reserved for task framing. Configuration ingestion chunking
is independent; task uploads and results are not chunked. A second channel is
rejected until the first closes. Lost channels reconnect with bounded backoff;
pending calls fail and are not replayed. Timeout/cancellation requests best-effort
cancellation but cannot undo completed device operations or cancel an already
accepted asynchronous job. Use asynchronous task IDs/events/callbacks for long
operations, and never infer non-execution from a disconnect.

## Task acceptance and recovery

Asynchronous commands, templates, transaction workflows, and orchestrations require
a nonblank `task_id`. HTTP and gRPC share IDs within a database. Tracked synchronous
requests must also use a fresh ID when supplying one. Surrounding whitespace is
trimmed. The Agent accepts an asynchronous request (HTTP `202`) only after saving
its local record. Up to 16 asynchronous jobs can be pending admission or running
at once across control channel reconnects.

- An existing ID returns HTTP `409` / gRPC `ALREADY_EXISTS` without replacing the
  record or repeating the operation. If the first response was lost, query
  `GET /api/tasks/{task_id}` with the original ID and verify the task and device state.
- Shutdown, exhausted execution or reporting capacity, and acceptance write
  failures return HTTP `503` / gRPC `UNAVAILABLE`.
- Shutdown or request cancellation abandons admission while waiting for a database
  write lock. Once commit starts, a disconnect does not undo it or cancel an accepted
  asynchronous job. Task lists read only summaries. Task details read status, events,
  and artifacts from a single database snapshot.
- The Agent saves task events and results locally before best-effort remote
  reporting. Each task has an ordered queue that may skip progress events under
  load but reserves a slot for the final callback. Reporting failures never retry
  device operations. Graceful shutdown waits for local task completion, then gives
  pending reports up to three seconds to drain.
- When full persistence fails, the Agent retries a summary without recording or
  artifacts and reports `task_persistence_failed`. If even the summary cannot be
  saved, synchronous calls return `503` and the Agent does not send a success
  callback. Check the device before retrying; persistence retries never rerun commands.
- On restart, the Agent marks unfinished managed executions as `failed` without
  replaying them. An interrupted operation may already have changed the device.
  Verify its state before deciding whether to run again with a new ID.

This does not change the `request_id` confirmation and lookup flow for
[workflow plans](workflow-plans.md).
