# Read-only inventory sync v1

[English](inventory-sync.md) | [简体中文](../zh-CN/inventory-sync.md)

Use the ordinary `rauto serve`, `rauto web` or embedded HTTP service to fetch connections and, optionally, credential metadata. The Agent management port does not expose these routes. The [optional gRPC interface](integration-grpc.md) supports account previews, not versioned snapshots. The existing `/api/connections` and `/api/credentials` management contracts remain unchanged.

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

Revisions are bounded by `9007199254740991`. The ordinary listing excludes credentials, usernames, variables, paths and raw output. Changes to credentials, bindings or variables alone leave asset revisions and ordinary cursors valid. Direct SQLite edits bypass revision tracking.

Remove explicit references to either name from schedules, device bindings and static orchestration targets before renaming. Dynamic group and label rules follow membership. History keeps the original name. Review targets rendered from variables separately.

## Optional credential metadata and bindings

Use `GET` under `/api/integrations/v1`. The shared Web login can manage device credentials and therefore read their metadata. It is not a separate read-only account. `include` selects a representation, not permissions. Every page checks the session and permission again and disallows caching. Plain `capabilities` still advertises only `inventory.read` for older template previews. Negotiate [workflows](workflow-plans.md) separately with `capabilities?include=workflows`.

1. Request `capabilities?include=credentials`. Check the instance, epoch and both `inventory.read` and `credentials.metadata.read`. Older servers may ignore the parameter. Without the latter capability, use only the ordinary inventory and never interpret missing fields as removal of a binding.
2. Fetch all pages of `connections?include=credentials&limit=100`, retaining `include=credentials` on subsequent pages. Every item has `credential_id`: a string for a binding or explicit `null` for an unbound connection. Disabled connections are included.
3. Fetch all pages of `credentials?limit=100`. Only `limit` and `cursor` are accepted. Items are in strictly increasing `credential_id` order. Only referenced credentials appear, once each. The two listings and the ordinary inventory have separate signed cursors. All use page sizes 1–200, default 100.
4. Require matching `instance_id`, `catalog_epoch`, `scope_id` (`web_inventory_credentials_v1`), `catalog_revision` and `credential_catalog_revision` on every page. A write between the two first pages can yield two successful but incompatible responses. On mismatch or `409`, discard both temporary results and restart from the first extended connection page. Retry automatically at most once.
5. Require complete final pages, unique increasing IDs and a credential ID set equal to the set of non-null bindings. Keep the last confirmed snapshot on missing fields, dangling references, duplicate cursors, truncation or limits exceeded. Suggested Netterm limits per listing: 8 MiB total and 1024 continuation cursors.

The [paired examples](../../tests/fixtures/credential-sync-v1.json) include both empty pages, two devices sharing one credential and one unbound device. Credential items contain exactly six fields:

| Field | Meaning |
| --- | --- |
| `credential_id` | Source key: `(instance_id, credential_id)`. Stable across renames, new on recreation |
| `revision` | Starts at 1. Every successful save, even password-only or identical, increments it independently of the local credential version |
| `name`, `username` | Required, trimmed and case-preserving. Prefill the SSH username from `username` |
| `auth_type` | `password`, `private_key`, `private_key_file` or `agent` |
| `has_auth_secret` | Only indicates a nonempty server-side authentication reference. May be false for Agent or a key file without a passphrase. It does not imply local configuration or usable authentication |

The credential catalog starts at 0. Creating, saving or deleting credentials, adding or deleting bound connections, and setting, switching or removing bindings each advance it once per transaction. Unreferenced changes can cause gaps. Address, group or enabled changes alone advance only asset revisions. Changing the address and binding together advances both catalogs once. Overflow or write failure rolls everything back. CLI, Web and imports share these rules; imports commit per successful row.

Match devices by `connection_id` and check bindings, usernames and credential revisions even if the asset revision is unchanged. Deduplicate using the final username. Use a default username only with a legacy service or an explicitly unbound device. Mark new mappings unconfigured; confirm the endpoint, matching username and selected devices before applying a local password, key file or Agent. Retain local credentials when a source disappears. These paginated endpoints never resolve or transmit passwords, keys, passphrases, Enable settings, tokens, ciphertext, storage references, file paths or connection variables. Workflows still resolve authentication on the server.

## One-click credential sync

Off by default. In a trusted deployment start `rauto serve --bind 127.0.0.1 --allow-credential-secret-export` or `rauto web --allow-credential-secret-export`, or set `RAUTO_ALLOW_CREDENTIAL_SECRET_EXPORT=1`. Embedded services set `ServeOptions.allow_credential_secret_export = true`. Remove both the flag and environment variable and restart to disable. This does not revoke copies already synchronized.

**Enabling this allows any client with a Web manager session to download all plaintext device credentials, even unbound accounts.** Use a trusted HTTPS gateway for remote access. Disable header and body logging. The service does not enforce TLS; never expose the plaintext HTTP port directly to the network. Use a [managed SSH terminal](bastion.md) instead if credentials must stay on rauto.

1. From Netterm's credential center select sync from rauto. Use the Web login Cookie with `GET /api/integrations/v1/capabilities?include=credentials`. Only Web managers on opted-in instances see `credentials.secrets.read`. If absent or on `403` or legacy `404`, retain local bindings and fall back to metadata. No Agent or gRPC export is available.
2. Confirm the source and selection. Native clients send `application/json` to `POST /api/integrations/v1/credentials/export` without `Origin` (requests carrying this header are rejected). Use `{"credential_ids":["cred_01"],"expected_credential_catalog_revision":12}` for selected IDs or `{"credential_ids":[]}` for all. The array is required. Supply the optional revision when joining device bindings. The body limit is 64 KiB; at most 200 unique credentials per request. Both the selected stored fields and the serialized response are limited to 8 MiB each. Oversized batches return `400 invalid_query` rather than a truncated list. Fetch IDs and revision from `GET /api/credentials` and request smaller batches at that same revision. Each service allows two concurrent exports, including outstanding response buffers. On `429 too_many_exports`, wait and retry.
3. The response contains `instance_id`, `catalog_epoch`, `credential_catalog_revision` and `items`. Match by `credential_id`, not order. Each item includes `revision`, `name`, `username`, `auth_type`, `password`, `private_key`, `private_key_path`, `passphrase`, `enable_enabled` and `enable_password`. Inapplicable authentication fields are `null`. Inline keys include their contents. File credentials include only a server path and optional passphrase, never file contents. Agent credentials contain no agent keys. Those last two methods require an existing local file or agent.
4. Check the instance, epoch and revision before applying all results. Use secure local storage. Missing IDs return `404 credential_not_found`, a changed catalog returns `409 snapshot_changed`, and key or decryption failures return `500 credential_secret_read_failed`. Errors never include partial results. Preserve local bindings and diagnose by `trace_id`. Responses prohibit caching. Success logs contain only the trace ID, count and credential IDs.

## Credential center: metadata for all accounts

Web administrators can use `GET /api/credentials` to list all accounts, including unbound accounts with `connection_count` zero. The management response remains an array. Match its `id` to the integration listing's `credential_id` and use `auth_type` to preselect the authentication method. `private_key_path` refers to a server path, not necessarily an existing client file. `has_password`, `has_passphrase` and `has_enable_password` describe server storage, not local credential availability.

For edits, retain the `ETag` from `GET /api/credentials/{id}` and send it unchanged as `If-Match` on `PUT` or `DELETE` for the same ID. Supply one quoted revision. A stale revision returns `412 credential_changed`; reload and review before retrying. Omitting the header preserves legacy write behavior. This is not the catalog revision.

The `X-Rauto-Instance-Id`, `X-Rauto-Catalog-Epoch` and `X-Rauto-Credential-Catalog-Revision` response headers come from the same read snapshot as the array. A standalone refresh needs no revision. When joining to device bindings, optionally send their decimal credential catalog revision in `X-Rauto-Expected-Credential-Catalog-Revision`. Duplicate or malformed values return `400`; a mismatch returns `409` with `error.code` set to `snapshot_changed`. Also check the instance and epoch. Do not automatically merge if headers are missing or identities differ. This does not expand the paginated integration listing or grant new Agent or gRPC permissions.

## Errors and maintenance

Errors include `code`, `message` and a per-request `trace_id`.

| HTTP | Code | Action |
| --- | --- | --- |
| 400 | `invalid_query`, `invalid_limit`, `invalid_cursor` | Correct parameters or discard the invalid cursor |
| 401 | `unauthorized` | Log in again, recheck capabilities and restart |
| 403 | `forbidden` | Stop extended sync and keep confirmed bindings |
| 409 | `snapshot_changed` | Restart at the first page, fetching both listings for extended sync |
| 500 | `inventory_read_failed`, `credential_read_failed` | Corrupt data, dangling binding or read failure. Keep the baseline and report the trace ID |

Use the intended `RAUTO_HOME`. Run `rauto inventory reset-instance` before exposing an independent clone to assign a new instance, epoch and cursor signing key. Stop the service and other rauto processes before running `rauto backup restore <archive>`, which rotates the archived database's epoch. After an external rollback, run `rauto inventory rotate-epoch` to retain the instance and invalidate old baselines. Start the service after restoring database files. Ordinary restarts, upgrades and domain changes preserve identity.
