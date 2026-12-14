# Reusable timers

[English](timers.md) | [简体中文](../zh-CN/timers.md)

A timer owns a name, a five-field cron expression, an IANA timezone and an enabled
flag. Collection bindings and ordinary scheduled tasks reference its stable ID.
Definitions and references live in rauto's SQLite database and are managed through
CLI, authenticated APIs and the Web **Timers** menu. Run `rauto web`, `rauto serve`
or `rauto agent` continuously; a one-off CLI command does not run the scheduler.
CLI management must use the service's `RAUTO_HOME`.

## Collect and push on a timer

Start the service with a [delivery destination](multi-source-collection.md#bind-and-collect). Save devices,
profiles, Show objects and normalizers in the existing catalogs. Create a timer:

```sh
rauto timer create --content '{"name":"every-five-minutes","cron_expression":"*/5 * * * *","timezone":"Asia/Shanghai"}'
rauto timer list
```

Copy the returned `id` (for example `timer-…`) and use it as `TIMER_ID` below:

```sh
rauto netfact bind Huawei-69 --format huawei-vrp-running-config --timer-id TIMER_ID
rauto netfact bind Huawei-69 --kind route \
  --format huawei-vrp-ipv4-routes --timer-id TIMER_ID
rauto netfact rule set east-huawei --group east --vendor-regex '(?i)^huawei$' \
  --format huawei-vrp-running-config --timer-id TIMER_ID
```

Use different timer IDs for different collection intervals. Omit `--timer-id` to
save a manual-only binding or remove an existing timer assignment. Without a
timer, successful native Show/configuration fetch and `netfact collect` still
capture bound data. Explicit device bindings override selector rules, including
an explicit disabled binding. Group/label/regex rules currently collect `running`;
operational Show datasets use explicit device bindings. See
[multiple collection items](multi-source-collection.md) for datasets and normalizer declarations.

In Web, create a timer under **Timers**, then select it in the device or
rule binding editor. Lists display the assigned timer and its paused state.

Each trigger follows this path:

1. The existing persistent scheduler enqueues and claims a collection run.
2. Device bindings select their saved collection item; rules re-evaluate the
   current inventory and exclude explicit overrides. Conflicting rules fail the
   run before sending device commands.
3. `running` uses configuration fetch; another collection item executes its saved
   Show object. Commands, profiles and credentials remain in rauto's catalogs.
4. TextFSM/Rhai normalization and existing binding/session freshness checks apply.
   A successful capture is written to the durable SQLite Outbox.
5. The delivery worker sends reports to the destination pinned at startup and
   tracks the database receipt independently of the timer.

A successful collection task means local reports were queued, not that the
database has published them. Check **Tasks**, `rauto netfact status --json` and
the database query interface for execution, delivery and published data. The
scheduled collection task result includes `timer_id`, `target` and
`queued_deliveries`. A rule with no current effective members succeeds with an
empty result. If a member collection fails, other members are still attempted and
the run fails with a bounded error summary; already queued reports remain valid.

If the process stops after enqueue and before completion, a worker can reclaim
the same `netfact_collect` run after the lease expires. It reuses the original
delivery ID for each completed connection, collection kind and sink in that run,
even after terminal reports are pruned. The record lives as long as the run.
Device reads interrupted before commit may repeat. Manual collection, later
timer firings and ordinary scheduled tasks remain independent.

## Reuse a timer in an ordinary task

The scheduled-task editor provides a **Timer** selector. Selecting a timer makes
its cron/timezone authoritative; overlap, misfire and runtime policies remain
properties of the task. Existing inline cron tasks remain supported.

```json
{
  "name": "scheduled-backup",
  "timer_id": "TIMER_ID",
  "action": {
    "type": "config_fetch",
    "targets": ["Huawei-69"],
    "kind": "running"
  },
  "overlap_policy": "skip",
  "misfire_policy": "fire_once",
  "max_runtime_seconds": 3600
}
```

Save through `rauto schedule create --file task.json` or `POST /api/schedules`.
`cron_expression` may be omitted when `timer_id` is supplied. Returned schedule
records contain the effective cron/timezone. Replacing `timer_id` with null (or
omitting it in a replacement request) requires a valid inline cron expression.
Referenced timers may be paused; assigning one keeps the task enabled while
pausing its automatic triggers. A task can also be independently disabled.

Collection plans share the existing scheduler's persistent queue, leases and
history, with overlap `skip`, misfire `fire_once`, a 3600-second runtime limit and
four concurrent runs across the runtime. Members of one selector rule execute
sequentially within that limit. Collection plans are controlled through bindings
and are excluded from ordinary schedule CRUD lists; their task results remain
visible in **Tasks**. Each explicitly configured plan runs independently.

## Lifecycle and management

```sh
rauto timer show every-five-minutes
rauto timer disable TIMER_ID
rauto timer enable TIMER_ID
rauto timer update TIMER_ID --content '{"name":"hourly","cron_expression":"0 * * * *","timezone":"Asia/Shanghai","enabled":true}'
rauto timer delete TIMER_ID
```

- Editing a timer updates all referring schedules atomically and calculates their
  next occurrences after the change. Pausing cancels queued automatic runs and
  stops future triggers; resuming schedules the next occurrence without replaying
  all paused intervals. Already running work and queued delivery reports continue.
- Ordinary manual schedule runs and manual collection are independent of timer
  enablement. Unbinding or disabling a binding stops its future automatic runs;
  removing a saved device releases its timer references and disables its explicit
  bindings while retaining delivery evidence.
- A timer with any references, including disabled tasks or bindings, cannot be
  deleted (HTTP 409). First remove timer assignments or delete referencing ordinary
  tasks. Delete an unreferenced timer to remove only its time definition.
- During runtime downtime, existing misfire policy applies: managed collection
  plans fire once after restart, rather than replaying every missed occurrence.
  All future times are computed in the timer's timezone, including daylight saving
  transitions. Cron has minute resolution.
- The collector must have its startup-selected sink and a ready source session.
  Failed collection attempts are recorded; delivery retries use the existing
  durable Outbox. Schedules do not create or modify database destinations.
- HTTP changes wake the scheduler immediately. CLI changes in the same database
  are discovered within its existing 30-second scan interval.

## HTTP contracts

Timer endpoints use the same authentication as rauto management APIs and are
available in Web/Serve and Agent runtimes. They do not add database HTTP APIs.

| Method and path | Request / result |
| --- | --- |
| `GET /api/timers` | List `StoredTimer` objects |
| `POST /api/timers` | `TimerDefinition`; HTTP 201 and created `StoredTimer` |
| `GET /api/timers/{id}` | One `StoredTimer`; HTTP 404 if missing |
| `PUT /api/timers/{id}` | Replace `TimerDefinition`; updated `StoredTimer` |
| `DELETE /api/timers/{id}` | `{"id":"…","changed":true}`; HTTP 409 while referenced |
| `POST /api/timers/{id}/enable` | Resume; updated `StoredTimer` |
| `POST /api/timers/{id}/disable` | Pause; updated `StoredTimer` |
| `POST /api/schedules/preview` | `{"cron_expression":"*/5 * * * *","timezone":"UTC"}`; `{"next_runs":["…"]}` |

`TimerDefinition` requires `name` (1–120 characters after trimming) and
`cron_expression` (minute, hour, day of month, month, day of week). `timezone`
defaults to `Asia/Shanghai`; `enabled` defaults to true. Unknown fields, invalid
cron/timezone and expressions with no future occurrence are rejected (HTTP 400).
Names are unique (HTTP 409). IDs are generated and immutable. CLI selectors accept
an ID or exact name; HTTP references require IDs.

`StoredTimer` flattens the definition alongside `id`, `reference_count`,
`created_at` and `updated_at` (RFC 3339). The count includes ordinary task and
managed collection-plan references, including disabled ones; it is not a device
count. `POST /api/netfact/bindings`, `POST /api/netfact/binding-rules` and schedule
create/update requests accept optional nullable `timer_id`. A missing referenced
timer rejects the write without changing the old binding or schedule.
