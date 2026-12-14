# 多采集项推送

[English](../en/multi-source-collection.md) | [简体中文](multi-source-collection.md)

rauto 可以对同一台已保存的设备分别采集运行配置和路由表等运行数据。

## 由标准化器声明数据集

标准化器通过可选的 `dataset_id` 声明数据集，例如 `routing.ipv4`。省略时输出 IETF 配置，填写时输出运行数据集。该声明属于不可变的标准化器版本，并随每次采集结果冻结；后续更改 profile/format 绑定不会改变待发送数据的归属。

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

此示例要求设备输出已经是 JSON。文本输出需提供 TextFSM 模板和 Rhai 转换脚本。脚本返回 `#{data: records}`，每条记录的值必须为 JSON 对象；数据集不接受配置扩展或 delta 修改。每次观察保留来源命令、标准化器版本和原文。可通过标准化器 CLI 或 Web“标准化器”菜单注册自定义版本并绑定 profile/format；Web 编辑器及 JSON 导入导出均保留 `dataset_id`。

数据集身份为 **空间 + 设备 + 数据集 ID**，没有数据集作用域选择器。VRF、地址族等属性解析为记录字段，稳定记录 ID 也需包含这些区分信息，保证不同 VRF 的相同前缀可以共存：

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

示例 ID 用于说明身份组成；自定义标准化器应使用无歧义编码。内置标准化器采用带长度前缀的字段编码。后续可通过解析生成 VRF 实体及其与路由记录的图关系；当前尚未实现自动 VRF 图关系提取和路由分析。

## 绑定和采集

使用 `--netfact-endpoint` 和 `--netfact-space` 启动 `rauto web` 或 `rauto serve` 并保持运行。CLI 与服务使用相同的 `RAUTO_HOME`。以下示例使用已保存的华为连接 `Huawei-69`。

```sh
rauto netfact bind Huawei-69 --format huawei-vrp-running-config
rauto netfact bind Huawei-69 --kind route --format huawei-vrp-ipv4-routes
rauto netfact collect Huawei-69
rauto netfact collect Huawei-69 --kind route
rauto netfact bindings --json
rauto netfact status --json
```

不填 `--device-id` 时使用连接名。同一设备各采集项共用保存的连接和数据库连接 ID。绑定以 sink、连接名和 `kind` 为键。`running` 使用配置命令目录，要求配置标准化器；其他类型使用现有内置或自定义 **Show 对象**，要求标准化器声明 `dataset_id`。华为 `route` 对象解析为 `display ip routing-table verbose`。两个采集项不能同时写入同一设备的同一个数据集。

在 Web 的“数据推送”页面选择设备、采集项和兼容的标准化器。列表显示命令及自动生成的数据集 ID。点击“立即采集并入队”开始采集。也可以通过 rauto API 完成相同操作。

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

返回的 `[{"id":42,"sink_id":"primary"}]` 是本地持久化 Outbox 引用，由工作线程发送到启动时固定的目的端。原生单设备和批量 Show 成功执行后也会为匹配的运行数据绑定入队；配置获取继续使用原有采集路径。设备组、标签及正则规则当前仅用于 `running`，运行数据项采用显式设备绑定。[可复用定时器](timers.md)可触发每个设备或规则绑定，也能被普通定时任务共用。

## 转换与发布

`builtin.huawei-vrp-ipv4-routes@2` 使用严格 TextFSM 提取和 Rhai 转换，校验 Public 表头、报告的路由条数、路径必填字段及唯一身份。识别到明确的零条数后才输出空映射。命令失败、未知或截断输出、条数不匹配均不能入队替换。记录包含 `vrf: "public"`、`address_family: "ipv4"`；路由年龄保留在原文中但不进入标准化字段，ECMP 路径分别具有稳定 ID。

内置命令只采集 Public IPv4 表，完整上报因此覆盖该数据集的全部内容。要把多个 VRF 放入一个数据集，需使用实际覆盖全部目标 VRF 的命令或采集器和标准化器，一起输出带 VRF 字段的记录。仅包含某一个 VRF 的完整上报仍会替换设备的整个数据集，不会合并其他 VRF。需要独立替换的额外命令可声明不同的数据集 ID。

现有 `ReportV1.dataset` 携带：

```json
{
  "identity": {"dataset_id": "routing.ipv4", "collection_id": "route"},
  "records_json": "<UTF-8 object keyed by stable record IDs>",
  "raw": "<original command output>"
}
```

`records_json` 是 Protobuf `bytes`，占位文本用于说明其内容。`collection_id` 标识采集的 Show 对象并保障写入归属，不属于替换键；其他采集项不能接管已有数据集。修改或禁用绑定不会删除已发布的数据。

- `complete` 替换设备整个数据集，删除本次缺失的记录；`{}` 清空数据集。
- `partial` 向已有基线写入记录，不执行删除。
