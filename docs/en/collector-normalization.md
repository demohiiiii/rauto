# Collector normalization with Rhai

[English](collector-normalization.md) | [简体中文](../zh-CN/collector-normalization.md)

rauto owns device collection and normalization. TextFSM extracts CLI fields into
JSON records; a Rhai function maps those records to IETF/YANG configuration and
vendor extensions. Devices that already return JSON can omit TextFSM. Scripts
run locally before rauto queues the results for delivery.

```mermaid
flowchart LR
    A[Device output] --> B[rauto: TextFSM or device JSON]
    B --> C[rauto: Rhai normalize]
    C --> D[SQLite history and immutable normalized capture]
    D --> E[gRPC with configuration chunks]
```

## Authoring contract

A normalizer definition contains `id`, `version`, optional `textfsm`, `script`,
and `complete` (default false). Each `(id, version)` is immutable. The local
`(profile, format)` binding chooses an explicit installed version. Scripts and
bindings are stored in rauto's SQLite, alongside its existing inventory; database
destinations remain fixed by startup arguments.

The registration JSON embeds template and script source as strings, not file
paths. When editing the example's separate source files, update these JSON fields
and register a new version.

The script exports `normalize(input)`. The input contains only:

- `rows`: the TextFSM array of field maps, or the device's parsed JSON value;
- `profile`: the concrete rauto profile;
- `format`: the device binding's format identifier.

TextFSM column names are lowercase; empty scalar fields are empty strings and
List fields remain arrays. Native device JSON keeps its original keys and nulls.
The host does not inject connection credentials, a separate raw-CLI field, a
database client, or report authority. Extracted rows and device JSON may still
contain sensitive configuration; normalization does not automatically redact it.
Return a Rhai map directly; no stdin/stdout protocol is involved:

```rhai
fn normalize(input) {
    let interfaces = [];
    for row in input.rows {
        interfaces.push(#{
            name: row.name,
            type: "iana-if-type:ethernetCsmacd",
            enabled: row.admin == "enable"
        });
    }
    #{data: #{"ietf-interfaces:interfaces": #{interface: interfaces}}}
}
```

`data` must be a JSON object following the loaded IETF models. Optional
`extensions` uses `namespaces`, `upserts`, and `deletes` with canonical entity
paths and complete YANG list keys. Unknown output fields are rejected. The script
cannot set space, device, session, sequence, or permissions. Current normalizers
produce configuration and attached extensions; independent custom objects and
graphs retain their dedicated database RPCs.

The host-provided `ipv4_prefix(mask)` checks contiguous IPv4 netmasks and returns
the prefix length. `ipv4_network(address, mask)` validates an IPv4 address and
a dotted mask or prefix length, returning its canonical network prefix. Rhai integers are signed 64-bit, floats are finite binary64,
and integers outside that range must be represented as strings. The normalizer
rejects out-of-range integers rather than silently rounding them. The database's
direct JSON/object interfaces retain their existing numeric precision contracts.

## Register and select a version

Use the same `RAUTO_HOME` as the running rauto. A complete synthetic example is
available in the sibling repository under
`rauto/examples/normalizers/vendor-interfaces.{json,textfsm,rhai,txt}`. From the
rauto repository:

```bash
rauto netfact normalizer register examples/normalizers/vendor-interfaces.json
rauto netfact normalizer bind \
  --profile fortinet --format example-interface-table \
  --normalizer-id vendor.example.interfaces --version 1
rauto netfact normalizer list
rauto netfact normalizer show builtin.huawei-vrp --version 1
```

This example expects a three-column table, not FortiOS `show full-configuration`.
A real deployment needs a template matching its actual command output. Existing
rauto device/profile/command configuration continues to select the SSH command;
normalizer bindings only select extraction and conversion.

Equivalent authenticated rauto management APIs are:

| Method and path | Body/result |
| --- | --- |
| `GET /api/netfact/normalizers` | Definitions and effective bindings |
| `GET /api/netfact/normalizers/{id}/{version}` | One immutable definition, including both sources; 404 if missing |
| `POST /api/netfact/normalizers` | Register the definition JSON |
| `PUT /api/netfact/normalizers/bindings` | `profile`, `format`, `normalizer_id`, `version` |

In the Web workbench, open **Management → Normalizers** (`/app/normalizers`). The searchable
catalog shows built-in and custom versions and their effective profile/format
bindings. Select a version to inspect its complete read-only Rhai and TextFSM
sources, coverage declaration and active bindings. **Export JSON** downloads the
same package accepted by the CLI. **Add normalizer** lets you import a JSON file
(up to 1 MiB) or enter an ID, version, Rhai script and optional TextFSM template.
The server checks template/script syntax before registration.

**Create from this** copies a saved definition into a new draft. Built-ins get a
`custom.` ID; custom definitions keep their ID and require a new version. Review
the complete-baseline declaration when changing conversion logic. Existing
versions cannot be overwritten, and the `builtin.` ID prefix is reserved.
Registration does not activate a version. In the selected version's binding form,
enter a concrete profile and the format used by device bindings/rules, then choose
**Apply binding**. This replaces that profile/format's current selection, including
a built-in default, for future captures. Queued captures retain their original
version. Registration and binding are separate operations; a binding failure does
not discard the registered definition. This management view works even when no
database destination was configured at startup.

**Data delivery → Bind device** offers a normalizer dropdown instead of a
free-text format field. Choices show the installed ID, version, profile and format,
filtered to the saved connection's concrete profile. Custom versions become
available after applying their profile/format binding in **Normalizers**. An
unavailable saved format stays visible with a warning and must be replaced before
saving. Changing the device clears a format that does not match its profile.
Dynamic rules use the same dropdown. For rules and autodetected connections,
choices are grouped by format and show the versions bound to each profile;
collection resolves the actual device profile. Every matching profile must have
a binding for that format. Refresh **Data delivery** after CLI/API catalog
changes. Selecting an option saves the existing format mapping; it does not
replace a shared normalizer binding or pin a per-device version.

CLI `list` returns the catalog and effective bindings as JSON; `show <id>
--version <version>` returns one complete definition as JSON and fails for a
missing version. Its output can be saved, edited and registered as a custom
package. Both local CLI and Web management use the same SQLite catalog and
immutable-version rules. No database-side parser binding is required.

rauto bundles `builtin.cisco-ios@1` for `cisco_ios` /
`cisco-ios-running-config`. It maps supported interface names, descriptions,
shutdown state and static IPv4 addresses. Unmapped interface and global statements
are retained under `vendor.cisco` as line arrays. It does not claim standard VRF,
route, ACL or FortiOS conversion. Explicit local bindings override this default.

rauto also bundles `builtin.huawei-vrp@1` for `huawei` /
`huawei-vrp-running-config`. It maps interfaces, static IPv4 addresses, explicit
VPN bindings and basic IPv4 static routes, retaining other statements under
`vendor.huawei`. VPNs with mounted configuration use IETF network instances;
empty VPN declarations stay private because the current mount requires child
data.

## Scope, durability and provenance

`complete=true` explicitly asserts coverage of the entire configuration model;
it is not inferred from matching some TextFSM rows. Use it only for a full
baseline. The synthetic example contains only interfaces and is complete by
construction. A template extracting a subset of a real device must not claim
whole-device coverage. First publication, source/model changes, and normalizer
changes require a complete baseline; partial reports cannot initialize them.
Nonempty text with zero TextFSM matches is rejected. Deletes require delta
semantics and are not supported by current complete/partial normalizers.

Collection pins the normalizer before executing the command. Conversion runs
before the SQLite write transaction. A failure saves neither the configuration
snapshot nor its Outbox item. Before commit, rauto rechecks the current device
binding, inventory, source session and selected normalizer. A concurrent change
requires a fresh collection.

The normalized result, declared coverage, version and digests are stored with the
capture in the same transaction as local history. Delivery assigns the report
identity and sequence and freezes Protobuf bytes. Retrying an existing capture
never reruns the script, including after a plugin upgrade or process restart.
The raw device configuration stays in rauto history and is also included in
`YangPayload.raw`, alongside normalized JSON and extensions. The database stores
versioned original text and atomically publishes its full-text index. The encoded
report limit counts both raw and normalized content.

Reports carry `transformation` provenance: `parser_id`, `parser_version`,
`code_digest`, `format`, optional `template_digest`, and `binding_revision=0`.
The code digest covers the entire immutable normalizer definition; the template
also has its own SHA-256 digest. Query/history/snapshot `parsing` metadata returns
this provenance. It is collector-reported evidence, not permission or proof that
a particular program ran. The database checks consistency with collector
metadata and validates all standard and private output independently.

An ACK means durable database acceptance. `published` means successful validation
and atomic publication; invalid output is quarantined without changing current
configuration.

## Execution budgets

Each call uses a fresh Engine/Scope; up to 32 compiled ASTs are cached by script
digest. Four conversions run concurrently; slots remain occupied until blocking
work actually exits. Slot acquisition times out after five seconds. Scripts have
10 million operations, 32 call levels, bounded expression depth, a five-second
progress deadline, 100000 array/map entries, and 64 MiB per string. Definitions
are limited to 256 KiB each for script and template; input/output are limited to
64 MiB, with 100000 extracted rows and bounded JSON nesting. Registration allows
128 immutable versions and 4096 bindings.

No filesystem, network or process functions are registered; imports and `eval`
are disabled, and print/debug output is discarded. Error messages omit script
thrown values and configuration contents. These are application budgets, not a
hard aggregate process-memory sandbox. TextFSM/native helpers and JSON conversion
run outside Rhai's operation counter. Limits do not make parsing incremental:
conversion still processes one complete capture.
