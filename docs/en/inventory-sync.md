# Read-only inventory sync v1

[English](inventory-sync.md) | [简体中文](../zh-CN/inventory-sync.md)

Use the ordinary `rauto serve`, `rauto web` or embedded HTTP service. The Agent management port does not expose these routes. The existing `/api/connections` contract remains unchanged.

## Refresh

1. Use trusted HTTPS. Send the JSON field `password` to `POST /api/auth/login`, retain the session cookie in memory and attach it to every request. End the session with `POST /api/auth/logout`.
2. Call `GET /api/integrations/v1/capabilities`. Require `api_version` 1 and `inventory.read` in `capabilities`. `limits.max_page_size` is 200. Fall back to legacy manual import only when this endpoint returns 404.
3. Call `GET /api/integrations/v1/connections?limit=100`. The default is 100 and the range is 1 through 200. Items are ordered by `connection_id`. While `complete=false`, pass the opaque signed `next_cursor` as the next `cursor` query parameter.
4. Require matching `instance_id`, `catalog_epoch`, `scope_id` and `catalog_revision` across pages. Only use the assembled snapshot once `complete=true` and `next_cursor=null`, including for an empty inventory. Discard temporary pages on any failure and retain the last confirmed baseline.
5. Match by `(instance_id, connection_id)` and compare local values, the baseline and the new snapshot. Keep local entries that become invisible. Reconfirm changed endpoints and local credentials. Disabling a connection should leave open terminals alone.

The [shared JSON fixtures](../../tests/fixtures/inventory-v1.json) cover capabilities, an empty inventory, initial import, rename with an address change, a membership-only update, recreation under the same name and a pagination conflict. IDs are illustrative.

## Fields

| Field | Meaning |
| --- | --- |
| `instance_id` | Logical dataset. Pause and confirm the association if it changes at the same address |
| `catalog_epoch` | Recovery generation. Reconcile the baseline before comparing revisions in a new generation |
| `catalog_revision` | Starts at 0 on migration and advances once per transaction affecting the snapshot |
| `scope_id` | Shared Web scope `web_inventory_v1`, including disabled connections |
| `connection_id`, `revision` | Random stable ID and integer revision starting at 1. Copies and recreations get new IDs |
| `name`, `enabled` | Current name and availability. Renames retain the ID |
| `protocol`, `host`, `port` | SSH endpoint. Missing host or port produces a null protocol. Require all three before import |
| `groups`, `labels` | Sorted, distinct arrays, empty when absent |
| `device_profile`, `device_model`, `software_version` | Nullable device metadata |

Revisions are bounded by `9007199254740991`. Credentials, usernames, variables, paths and raw output are excluded. Credential-only or variable-only changes leave revisions unchanged. Direct SQLite edits bypass revision tracking.

Remove explicit references to either name from schedules, device bindings and static orchestration targets before renaming. Dynamic group and label rules follow membership. History keeps the original name. Review targets rendered from variables separately.

## Errors and maintenance

Errors include `code`, `message` and a per-request `trace_id`.

| HTTP | Code | Action |
| --- | --- | --- |
| 400 | `invalid_query`, `invalid_limit`, `invalid_cursor` | Correct parameters or discard the invalid cursor |
| 401 | `unauthorized` | Log in again |
| 409 | `snapshot_changed` | Restart at the first page |
| 500 | `inventory_read_failed` | Keep the baseline and report the trace ID |

Use the intended `RAUTO_HOME`. Run `rauto inventory reset-instance` before exposing an independent clone to assign a new instance, epoch and cursor signing key. Stop the service and other rauto processes before running `rauto backup restore <archive>`, which rotates the archived database's epoch. After an external rollback, run `rauto inventory rotate-epoch` to retain the instance and invalidate old baselines. Start the service after restoring database files. Ordinary restarts, upgrades and domain changes preserve identity.
