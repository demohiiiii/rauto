# Rhai 标准化器示例

[English](README.md) | [简体中文](README.zh-CN.md)

本示例将 `vendor-interfaces.txt` 中的合成三列表格转换为 IETF 接口配置和关联的
`vendor.example` 扩展，不适用于解析 FortiOS 配置。

`vendor-interfaces.json` 是注册包，`textfsm` 与 `script` 字段包含内联源码。
同目录的 `.textfsm`、`.rhai` 文件仅方便阅读；修改它们后，应同步修改 JSON 字段，
再以新的不可变版本注册。标准化器宿主不会按文件路径加载源码。

在 rauto 仓库执行，使用与运行服务相同的 `RAUTO_HOME`：

```bash
rauto netfact normalizer register examples/normalizers/vendor-interfaces.json
rauto netfact normalizer bind \
  --profile fortinet --format example-interface-table \
  --normalizer-id vendor.example.interfaces --version 1
rauto netfact normalizer list
```

此绑定选择转换器，设备命令与采集仍通过 rauto 已有的保存连接、profile 和命令目录
配置。只有覆盖完整配置时才能设置 `complete=true`。编写契约、执行限额和 API
见[采集端标准化](../../docs/zh-CN/collector-normalization.md)。
