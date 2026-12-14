# Rhai normalizer example

[English](README.md) | [简体中文](README.zh-CN.md)

This package converts the synthetic three-column table in
`vendor-interfaces.txt` into IETF interface configuration and attached
`vendor.example` extensions. It is not a FortiOS configuration parser.

`vendor-interfaces.json` is the registration package. Its `textfsm` and `script`
fields contain inline source, also shown in the `.textfsm` and `.rhai` files for
reading. If you edit those source files, update the JSON fields before registering
a new immutable version. File paths are not loaded by the normalizer host.

From the rauto repository, using the running service's `RAUTO_HOME`:

```bash
rauto netfact normalizer register examples/normalizers/vendor-interfaces.json
rauto netfact normalizer bind \
  --profile fortinet --format example-interface-table \
  --normalizer-id vendor.example.interfaces --version 1
rauto netfact normalizer list
```

The binding selects a converter, not the device command. Configure the command
and collection through rauto's existing saved connections, profiles and command
catalog. Set `complete=true` only for full configuration coverage. See
[collector normalization](../../docs/en/collector-normalization.md) for the
contract, execution limits and API.
