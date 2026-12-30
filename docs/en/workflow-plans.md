# Workflow plans, submission and task management v1

[English](workflow-plans.md) | [简体中文](../zh-CN/workflow-plans.md)

Follow [inventory sync](inventory-sync.md) for Web login and instance checks. Check `/api/integrations/v1/capabilities?include=workflows` for `workflow.plan`. This means preview support, not execution permission or a nonempty catalog. Without `workflow.submit`, hide submission controls. Do not fall back to an existing execution endpoint.

## Publish on the rauto host

All existing and new templates start private. Save a transaction workflow named `report` using the existing Web editor or CLI. With the service's `RAUTO_HOME`, run from the repository root:

```sh
rauto tx-workflow publish report --file tests/fixtures/workflow-publication-v1.json
rauto tx-workflow unpublish report
```

The second command withdraws the template. Only the local CLI manages publication, not Web, the integration API or Agent gRPC. Ordinary Web sessions retain existing administrative permissions. Publication limits the new integration views, not the entire account. Content edits withdraw publication until reviewed and republished. Changes to content or publication increment `workflow_revision`, identical writes do not. Deleting and recreating a template gives it a new `workflow_id`.

All [publication file](../../tests/fixtures/workflow-publication-v1.json) fields are public. Never include credentials, commands or sensitive defaults. Supply `description`, publisher-declared `risk` (`read_only`, `change`, `high`) and `parameters` (`{}` if empty). Risk is not inferred. The file and plan body are each limited to 64 KiB.

- Up to 64 names, starting with an ASCII letter, followed by ASCII letters, digits or underscores, up to 64 characters total. Context, connection and credential names are reserved.
- Types are `string`, `integer` and `boolean`. Optional fields include `description`, `required`, `default` and `enum`. Defaults fill omitted values before checking required fields. No type coercion. Integers accept `minimum` / `maximum` within JSON safe bounds. Strings accept `max_length` up to 1024 characters and no control characters.
- Omit `enum` for unrestricted choices. If present it must contain 1–100 distinct values within the declared type and bounds. Explicit `null` is invalid for `default`, `enum`, numeric bounds and length constraints.
- Publication validates static workflow structure, operations and rollback policies. For dynamic workflows it checks template syntax and controls across all branches without evaluating expressions. Preview expands the workflow with actual parameters and validates the result.
- Use self-contained inline blocks, including loops and choices. Use `{{ vars.section }}` for parameters. `connection` exposes only `name`, `host`, `port` and `device_profile`. Rendering does not load external blocks, other connections, saved variables or secrets. Preview checks credential configuration without contacting devices, testing login or creating tasks. Preview-only workflows do not need the master key.

## Client contract

All paths below require Web login and use the `/api/integrations/v1` prefix.

1. `GET /workflows` returns an array with `workflow_id`, `workflow_revision`, `name`, `description`, `risk`, `allow_submit`. An empty array means no published workflows.
2. `GET /workflows/{id}` adds `parameters`, `min_targets: 1` and `max_targets: 1` for building a form.
3. `POST /workflow-plans` accepts JSON with revisions from the detail and confirmed inventory snapshot. No template content or custom connections are accepted.

```json
{"workflow_id":"wf_demo","workflow_revision":2,"targets":[{"connection_id":"conn_demo","revision":1}],"parameters":{"section":"system"}}
```

Example response with illustrative IDs and time:

```json
{
  "plan_id":"plan_demo", "expires_at":"2026-12-17T08:05:00Z",
  "workflow_id":"wf_demo", "workflow_revision":2,
  "targets":[{"connection_id":"conn_demo","revision":1,"name":"edge","host":"192.0.2.20","port":22}],
  "steps":[{"block":1,"step_count":2,"fail_fast":true,"rollback_policy":"none"}],
  "warnings":["preview_only"], "blockers":[], "can_submit":false
}
```

`steps` summarizes each block by position, step count, failure and rollback policy. Neither commands nor rendered names are returned. The opaque preview ID binds the session, instance and epoch, workflow and target revisions, credential version, effective parameters, command policy, rendered workflow and five-minute expiry. Refresh unsubmitted plans on expiry, session or input changes.

Check `blockers` even on `200`. Blocked responses have null `plan_id` and `expires_at` and include a `trace_id` for looking up redacted categories in server logs. Successful previews omit `trace_id`. `warnings` includes `preview_only` for non-executable templates and may include `configuration_change` or `high_risk`.

- `target_disabled`, `incomplete_endpoint`, `credential_unavailable`: the target is disabled, incomplete or lacks credential configuration.
- `unsupported_profile`: executable plans require an explicit built-in device profile, not autodetection or a custom profile.
- `missing_variable`, `invalid_template`, `invalid_control`: an active branch needs a missing variable, rendering failed, or a loop or choice is invalid.
- `invalid_workflow`, `execution_policy_denied`: the expanded workflow failed validation or command policy checks.

Errors include `code`, `message` and `trace_id`. Log in on `401`, reselect an available workflow or target on `404`, refresh revisions on `409 plan_stale`, and fix form inputs on `422 invalid_parameters` / `invalid_targets`. `invalid_request` covers malformed bodies, unknown fields, size and content type. Retain the trace ID on `500 workflow_read_failed`.

## Master key recovery

Only executable plans need encrypted snapshots. For `500 workflow_read_failed`, use `trace_id` to find `stage`, `backend`, `error_kind`, `retryable` and, when available, `os_status` in the service logs. If `stage` is `master_key`, check the account and session running `rauto serve`, not just your interactive shell. Changing `HOME` or `RAUTO_HOME` does not guarantee an isolated OS keyring.

- **First encrypted write:** if Linux has no session bus or the macOS default user keychain probe returns `-25307`, rauto may create `$RAUTO_HOME/keys/master.key` (directory `0700`, file `0600`). This requires no existing key, encrypted credentials, snapshots or verification record. A verified file key remains in use across restarts, even if a keychain becomes available.
- **Locked or denied:** macOS cancellation, authentication and interaction errors (`-128`, `-25293`, `-25308`, `-25315`) do not trigger file fallback. Unlock the original keychain and check access for the service account. Other probe errors and failures after a successful probe also stop initialization.
- **Missing or mismatched key:** for `missing` or `history_mismatch`, restore the matching key from the original keyring or a trusted backup. A rauto backup includes `keys/master.key` when present, but never exports the OS keyring key. Protect archives containing both the key and the database. Stop the service before restoring the database.

Restore access to the original keyring or `keys/master.key`, then retry preview in the same process. Only successful initialization is cached. A failed save returns no plan ID and queues no task. Queued snapshots remain pending. The worker retries transient failures after 5 seconds and missing keys or denied access after 60 seconds. A successful executable preview also wakes the queue.

On first use after an upgrade, rauto checks candidate keys against existing credentials and snapshots. One damaged snapshot does not block healthy records if some history authenticates and no other key conflicts. If nothing authenticates, or different file and keyring keys authenticate different records, rauto refuses to write. Restore the original storage access rather than replacing keys or deleting ciphertext.

After verification, the database stores an encrypted verification record, not the master key. Keep the original key even after removing all credentials and plans. Restore backups with the key matching that database.

## Confirmation, submission and recovery

The example and existing publications default to preview only. After reviewing every branch, add `"allow_submit": true` at the top level and republish via the local CLI. Each executable string parameter requires an `enum`. Permission covers enabled connections visible to the shared Web administrator, not a per-device grant. This terminal integration uses regular Web service HTTP only; there is no new Agent, gRPC or Web editor action.

1. Require both `workflow.submit` and `can_submit: true`. Show the target, risks and steps. Generate and persist a fresh random `Idempotency-Key` per user confirmation (prefer UUIDs; 1–128 ASCII letters, digits, `-` or `_`).
2. In the same login session, `POST /workflow-runs` with one `Idempotency-Key` header and `Content-Type: application/json`. Send `{"plan_id":"plan_demo"}` with an optional [shared terminal binding](bastion.md) (1 KiB maximum). Atomic acceptance returns `202`:

```json
{"accepted":true,"task_id":"task_demo","operation":"tx_workflow","status":"queued"}
```

3. After a timeout, disconnect or `503`, first `GET /workflow-runs/by-request/{request_id}` using the original key. `200` returns the original receipt. Use its `task_id` with `GET /tasks/{task_id}` for status. Only on `404 request_not_found` retry with **the same key and plan**. Obtain fresh confirmation for any new plan or key.
4. Receipts survive login changes for the shared Web principal on this instance. They are retained indefinitely with tasks, independent of plan expiry. The same key and plan return the same receipt. A different plan with that key returns `409 idempotency_conflict`. Invalid keys return `400 invalid_idempotency_key`. Reusing a consumed plan under a new key, expiry, revision or policy changes return `409 plan_stale`; preview again and obtain fresh confirmation.

Executable snapshots are encrypted and cleared on claim. The five-minute deadline applies only to acceptance. Work continues after the client closes. The regular server resumes queued tasks on restart and rechecks publication, target, credentials and policy after acquiring the device lock. Started tasks with uncertain results become `interrupted`. Verify device state manually before retrying.

For a shared submission, keep the terminal attached until the worker takes control. A binding is fixed at acceptance; retrying the same key and plan does not change it. If the terminal is detached, has new unsubmitted input or no longer exists when the worker starts (including after a service restart), the run fails without opening another connection. Once the worker takes control, a WebSocket disconnect does not interrupt the transaction or rollback.

## Polling and cancellation

Check `tasks.read` and `tasks.cancel` separately. Both endpoints require an authenticated Web session and check ownership against the current instance and shared Web administrator. Expired sessions receive `401`. Missing tasks, tasks from another instance and other task sources all return `404 task_not_found`.

`GET /api/integrations/v1/tasks/{task_id}?after_seq=3` returns current status and events with `seq` greater than 3. The default cursor is 0. Each page contains up to 100 events ordered by `seq`. Pass `next_seq` as the next cursor and fetch immediately when `has_more` is true. An empty page preserves the cursor. Invalid cursors return `400 invalid_query`. Deduplicate by `(task_id, seq)`. During a disconnect show “status unknown” and resume with the same cursor.

```json
{
  "task_id": "task_demo", "operation": "tx_workflow", "status": "cancelled",
  "outcome": "partial_success",
  "targets": [{
    "connection_id": "conn_demo", "reason": "cancelled",
    "counts": {"total":2,"succeeded":1,"failed":0,"skipped":1,"pending":0,"unknown":0}
  }],
  "events": [
    {"seq":4,"event_type":"step_completed","stage":"cancelling","occurred_at":"2026-12-17T08:01:02Z",
     "progress":{"block":1,"committed":true,"steps":[{"step":1,"execution":"succeeded","rollback":"not_needed"}]}},
    {"seq":5,"event_type":"failed","stage":"cancelled","occurred_at":"2026-12-17T08:01:02Z"}
  ],
  "next_seq":5, "has_more":false
}
```

Target `counts` measure transaction blocks. `pending` covers waiting and active blocks. `unknown` indicates results requiring verification. Each `step_completed` event reports one block with forward and rollback states for individual steps. Block and step numbers start at 1. Display `status` and event `stage`, and check `outcome` for partial success. `outcome` is `null` until completion. `reason` can be `null`, `plan_stale`, `snapshot_unavailable`, `preparation_failed`, `execution_failed`, `block_failed`, `cancelled` or `interrupted`.

Send an empty `POST /api/integrations/v1/tasks/{task_id}/cancel`. The response includes `task_id` and `status`. Repeated requests are safe.

| State at request | Response and next action |
| --- | --- |
| `queued` | `200 cancelled`, removed from the queue immediately |
| `running`, `cancelling` | `202 cancelling`, keep polling until terminal |
| `success`, `failed`, `cancelled`, `interrupted` | `200` with the existing terminal state |

The worker checks for cancellation while connecting and before the first block. If all blocks use rollback policy `none`, it also checks between blocks. Workflows with rollback policies run as one rneter transaction to preserve cross-block rollback. Once the final unit starts, the actual execution result determines the terminal state. Cancellation skips remaining work where possible. Verify changes already applied using the step records. The compatibility endpoint `GET /api/tasks/{task_id}` represents cancellation and interruption as `failed` with the reason in `result_summary.details.reason`.
