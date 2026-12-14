# Managed Agent

## Startup

```sh
rauto agent --netfact-endpoint http://127.0.0.1:50051 \
  --netfact-space east --netfact-create-space --netfact-agent-id rauto-east
```

The listener defaults to `127.0.0.1:8123`; remote control uses an outbound gRPC
channel and does not need inbound listener access. Endpoint and
space come from startup flags or `RAUTO_NETFACT_*` environment variables and
cannot be changed by API. Source ID defaults to `rauto-<hostname>`. In password
mode use `--netfact-username` and `--netfact-password-env` and provision the
Agent account and space grant first. The username becomes the Agent ID.

`--agent-token` / `RAUTO_AGENT_TOKEN` protects the optional local API and is
required for non-loopback binding. This is separate from database credentials.
`--heartbeat-interval` / `RAUTO_AGENT_HEARTBEAT_INTERVAL` defaults to 30 seconds,
accepts 1–3600; `--probe-report-interval` /
`RAUTO_AGENT_PROBE_REPORT_INTERVAL` defaults to 300, and zero disables periodic
probes. `--port 0` allocates an ephemeral local port.

The Agent reports runtime status, inventory and asynchronous task results.
Device bindings, profiles, TextFSM templates and Rhai scripts stay local.

## Diagnose

Check endpoint, space, identity/grants, database authentication and outbound
control-channel connectivity. Channels allow 16 concurrent tasks and task
payloads/results below 16 MiB minus 4 KiB. Default timeout is 300 seconds;
`x-netfact-task-timeout-ms` accepts 1–3600000 milliseconds. Disconnects fail
pending calls without replay. Timeout/cancellation does not undo device actions
or stop accepted asynchronous jobs. Never replay device-changing requests based
only on a transport failure. Keep credentials out of logs and reports.

Use isolated temporary `RAUTO_HOME` for tests. Source: `src/agent/`,
`src/cli/args.rs`, and `docs/en/agent-control.md`. For device failures use
[Troubleshooting](troubleshooting.md); for a workbench use [Web](web-runbook.md).
