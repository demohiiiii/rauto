# Multiple collection items

[English](multi-source-collection.md) | [简体中文](../zh-CN/multi-source-collection.md)

rauto can collect the running configuration and operational data such as routing tables independently from the same saved device.

## Declare the dataset in the normalizer

A normalizer declares an optional `dataset_id`, such as `routing.ipv4`. Omitting it selects IETF configuration delivery. Setting it selects operational dataset delivery. The declaration is part of the immutable normalizer version and is frozen with each capture, so changing a profile/format binding cannot redirect queued data.

```json
{
  "id": "vendor.routes",
  "version": "1",
  "dataset_id": "routing.ipv4",
  "textfsm": null,
  "script": "fn normalize(input) { #{data: input.rows} }",
  "complete": true
}
```

This example expects the device output to already be JSON. For text output, provide a TextFSM template and a Rhai conversion script. Scripts return `#{data: records}`; each record value must be a JSON object. Configuration extensions and delta mutations are unsupported for datasets. Source commands, normalizer versions and original text are retained with every observation. Use the normalizer CLI or the Web **Normalizers** menu to register a custom version and bind it to a profile/format. The Web editor and JSON import/export preserve `dataset_id`.

Dataset identity is **space + device + dataset ID**. There is no dataset scope selector. Parse VRF, address family and similar properties into record fields. Include those distinguishing properties in stable record IDs, so identical prefixes in different VRFs coexist:

```json
{
  "public:ipv4:192.0.2.0/24:static:172.21.1.1:GE1/0/1": {
    "vrf": "public",
    "address_family": "ipv4",
    "prefix": "192.0.2.0/24",
    "protocol": "Static",
    "next_hop": "172.21.1.1",
    "interface": "GE1/0/1"
  }
}
```

The example ID illustrates identity components; custom normalizers should use an unambiguous encoding. The bundled normalizer uses length-prefixed components. Future parsing can create VRF entities and graph relationships to route records. Automatic VRF graph extraction and route analysis are not implemented yet.

## Bind and collect

Start `rauto web` or `rauto serve` with `--netfact-endpoint` and `--netfact-space`. Keep the service running and use the same `RAUTO_HOME` for CLI commands. This example uses a saved Huawei connection named `Huawei-69`.

```sh
rauto netfact bind Huawei-69 --format huawei-vrp-running-config
rauto netfact bind Huawei-69 --kind route --format huawei-vrp-ipv4-routes
rauto netfact collect Huawei-69
rauto netfact collect Huawei-69 --kind route
rauto netfact bindings --json
rauto netfact status --json
```

Omitted `--device-id` defaults to the saved connection name. Items for one device share the saved connection and database connection ID. Bindings are keyed by sink, connection and `kind`. `running` uses the configuration command catalog and requires a configuration normalizer. Other kinds use existing built-in/custom **Show objects** and require a normalizer declaring `dataset_id`. The Huawei `route` object resolves to `display ip routing-table verbose`. Two collection items cannot write the same device dataset.

In **Data delivery**, select a device, collection item and compatible normalizer. The list shows the command and derived dataset ID. Choose **Collect and queue** to start a capture. The same actions are available through the rauto API.

```http
POST /api/netfact/bindings
Content-Type: application/json

{"sink_id":"primary","connection_name":"Huawei-69","kind":"route","format":"huawei-vrp-ipv4-routes"}
```

```http
POST /api/netfact/collect
Content-Type: application/json

{"sink_id":"primary","connection_name":"Huawei-69","kind":"route"}
```

The result `[{"id":42,"sink_id":"primary"}]` references the durable local Outbox. The worker sends it to the startup destination. Successful native single/batch Show execution also queues a matching operational binding. Configuration fetch retains its capture path. Group/label/regex rules currently target `running`; operational items use explicit device bindings. [Reusable timers](timers.md) can trigger each device/rule binding and can also be shared by ordinary scheduled tasks.

## Conversion and publication

`builtin.huawei-vrp-ipv4-routes@2` uses strict TextFSM and Rhai conversion. It verifies the Public table header, reported route count, mandatory path fields and unique path identities. A recognized zero count produces an empty map. Failed commands, unrecognized/truncated output and count mismatches cannot queue a replacement. Records include `vrf: "public"` and `address_family: "ipv4"`. Route age remains in original text but is omitted from normalized fields; ECMP paths have separate stable IDs.

The bundled command collects the Public IPv4 table. A complete report therefore covers that entire dataset. To put multiple VRFs in one dataset, use a command/collector and normalizer that actually cover all of them, and return their VRF fields together. A complete report containing only one VRF replaces the entire device dataset; it does not merge other VRFs. Additional commands can use distinct dataset IDs where independent replacement is required.

The existing `ReportV1.dataset` payload carries:

```json
{
  "identity": {"dataset_id": "routing.ipv4", "collection_id": "route"},
  "records_json": "<UTF-8 object keyed by stable record IDs>",
  "raw": "<original command output>"
}
```

`records_json` is Protobuf `bytes`; the placeholder describes its content. `collection_id` identifies the collecting Show object and guards ownership; it is not part of the replacement key. A different collection cannot take over an existing dataset. Changing/disabling bindings does not delete published data.

- `complete` replaces the entire device dataset, removing absent records; `{}` clears it.
- `partial` upserts supplied records into an existing baseline without deletion.
