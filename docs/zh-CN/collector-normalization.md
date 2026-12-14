# 采集端 Rhai 标准化

[English](../en/collector-normalization.md) | [简体中文](collector-normalization.md)

rauto 负责设备采集和标准化：TextFSM 将 CLI 字段提取为 JSON 记录，Rhai 函数再将
记录映射为 IETF/YANG 配置与厂商扩展。设备已经返回 JSON 时可以省略 TextFSM。
脚本在本地运行，rauto 将标准化结果写入投递队列。

```mermaid
flowchart LR
    A[设备输出] --> B[rauto：TextFSM 或设备 JSON]
    B --> C[rauto：Rhai 标准化]
    C --> D[SQLite 历史与固定的标准化结果]
    D --> E[gRPC 配置分块上传]
```

## 编写契约

标准化器定义包含 `id`、`version`、可选 `textfsm`、`script` 和 `complete`（默认 false）。
每个 `(id, version)` 不可覆盖。本地 `(profile, format)` 绑定显式选择已安装版本。
脚本与绑定保存在 rauto 的 SQLite，与现有设备清单一起管理；目标数据库仍由启动参数固定。

注册 JSON 的模板与脚本字段包含源码字符串，不接受文件路径。修改示例中的独立源码文件后，
应同步更新 JSON 字段，并注册新的版本。

脚本导出 `normalize(input)`，输入仅包含：

- `rows`：TextFSM 字段映射数组，或设备 JSON 解析后的值；
- `profile`：rauto 的具体设备 profile；
- `format`：设备绑定中的格式标识。

TextFSM 列名转为小写，空标量使用空字符串，List 字段保留数组；设备原生 JSON 保留原键名和 null。
宿主不注入连接凭据、独立的原始 CLI 字段、数据库客户端或报告授权。提取记录和设备 JSON
仍可能包含敏感配置，标准化不会自动脱敏。直接返回 Rhai map，不使用 stdin/stdout 协议：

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

`data` 必须是符合已加载 IETF 模型的 JSON 对象。可选 `extensions` 使用 `namespaces`、
`upserts`、`deletes`，实体路径须规范化并包含完整 YANG 列表主键。未知输出字段拒绝。
脚本不能设置空间、设备、会话、序号或权限。目前标准化器输出配置与关联扩展；独立自定义对象
和图仍使用数据库的专用 RPC。

宿主提供 `ipv4_prefix(mask)`，检查 IPv4 掩码连续性并返回前缀长度。Rhai 整数为有符号
64 位，浮点数为有限 binary64；超出整数范围的值必须用字符串表示。标准化器会拒绝越界整数，
不会静默舍入。数据库直接 JSON/对象入口继续遵循各自已有的数值精度契约。

`ipv4_network(address, mask)` 校验 IPv4 地址以及点分掩码或前缀长度，返回规范化的网络前缀。

## 注册与选择版本

使用与运行中 rauto 相同的 `RAUTO_HOME`。完整合成示例位于同级仓库
`rauto/examples/normalizers/vendor-interfaces.{json,textfsm,rhai,txt}`。在 rauto 仓库执行：

```bash
rauto netfact normalizer register examples/normalizers/vendor-interfaces.json
rauto netfact normalizer bind \
  --profile fortinet --format example-interface-table \
  --normalizer-id vendor.example.interfaces --version 1
rauto netfact normalizer list
rauto netfact normalizer show builtin.huawei-vrp --version 1
```

示例输入是三列表格，不是 FortiOS `show full-configuration`。实际部署需要匹配真实命令输出的
模板。SSH 命令继续由 rauto 已有设备/profile/命令配置选择；标准化器绑定只选择提取和转换逻辑。

等价的 rauto 管理 API 沿用现有认证：

| 方法和路径 | 请求/结果 |
| --- | --- |
| `GET /api/netfact/normalizers` | 定义和生效绑定 |
| `GET /api/netfact/normalizers/{id}/{version}` | 一个不可变版本的完整定义，包含两份源码；不存在时返回 404 |
| `POST /api/netfact/normalizers` | 注册定义 JSON |
| `PUT /api/netfact/normalizers/bindings` | `profile`、`format`、`normalizer_id`、`version` |

在 Web 工作台打开 **管理 → 标准化器**（`/app/normalizers`）。可搜索内置和自定义版本，查看生效的
profile/format 绑定。选择版本后可查看完整的只读 Rhai、TextFSM 源码、覆盖范围声明和
当前绑定。**导出 JSON** 下载的包可直接用于 CLI 注册。**添加标准化器**支持导入 JSON
文件（最多 1 MiB），或直接填写 ID、版本、Rhai 脚本和可选 TextFSM 模板。
服务器会在注册前检查模板和脚本语法。

**基于此创建**将已保存的定义复制为新草稿：内置定义改用 `custom.` ID；自定义定义保留
ID，但需要填写新版本。修改转换逻辑时请检查完整基线声明。已有版本不能覆盖，
`builtin.` ID 前缀保留给内置定义。注册不会自动启用版本。请在所选版本的绑定表单填写
具体 profile，以及设备绑定或规则使用的 format，再选择**应用绑定**。这会替换该
profile/format 的当前选择（包括内置默认值），对后续采集生效；已入队采集仍使用原版本。
注册和绑定分开执行，绑定失败不会丢失已注册的定义。未在启动时配置数据库目标也能使用
这一管理页面。

**数据推送 → 绑定设备**提供标准化器下拉选择框，无需手填格式。选项展示已安装
标准化器的 ID、版本、profile 和 format，并按保存连接的具体 profile 筛选。自定义版本
在**标准化器**页面设置 profile/format 绑定后即可选择。已有格式不可用时仍显示原值并
提示，重新选择后才能保存；切换设备会清除不兼容的格式。动态规则也使用同一选择框。
规则和自动识别连接的选项按格式合并，展示每种 profile 绑定的版本，采集时按设备实际
profile 解析；每种匹配的 profile 都需要绑定所选格式。CLI/API 修改目录后刷新
**数据推送**页面。选择操作保存现有格式映射，不修改共享的标准化器绑定，也不会
单独固定设备的标准化器版本。

CLI 的 `list` 返回包含目录和生效绑定的 JSON；`show <id> --version <version>` 返回
一个版本的完整 JSON 定义，版本不存在时失败。可将输出保存为文件，编辑后作为自定义包
注册。CLI 和 Web 使用相同的 SQLite 目录及不可变版本规则。数据库不需要配置解析器绑定。

rauto 自带 `builtin.cisco-ios@1`，用于 `cisco_ios` / `cisco-ios-running-config`，映射受支持的
接口名称、描述、shutdown 状态与静态 IPv4 地址。未映射的接口与全局配置语句按行数组保存到
`vendor.cisco`。它不提供标准 VRF、路由、ACL 或 FortiOS 转换。本地显式绑定可覆盖该默认选择。

rauto 还内置 `builtin.huawei-vrp@1`，用于 `huawei` / `huawei-vrp-running-config`。
它映射接口、静态 IPv4 地址、显式 VPN 绑定与基础 IPv4 静态路由，其余语句保留在
`vendor.huawei`。有挂载配置的 VPN 使用 IETF 网络实例；空 VPN 声明保持私有内容，
因为当前挂载要求存在子数据。

## 覆盖范围、耐久性与来源

`complete=true` 显式声明覆盖完整配置模型，不能从匹配到部分 TextFSM 行推断，只能用于完整
基线。合成示例本身只有接口，因此是完整配置。真实设备上的子集提取模板不能声明整机完整。
首次发布、来源/模型变化及标准化器变化都需要 complete 基线，partial 报告不能初始化这些状态。
非空文本没有匹配任何 TextFSM 记录时拒绝。删除要求 delta 语义，当前 complete/partial 标准化器
不支持删除。

采集在执行命令前固定标准化器。转换在 SQLite 写事务之前执行，失败时既不保存配置快照，也不
写入 Outbox。提交前重新检查当前设备绑定、清单、来源会话和所选标准化器；并发变化需要重新采集。

标准化结果、覆盖声明、版本与摘要随 capture 保存，并与本地历史在同一事务提交。投递阶段分配
报告身份和序号，再固定 Protobuf 字节。已有 capture 的重试不会重新执行脚本，即使插件升级或
进程重启也一样。原始设备配置保留在 rauto 历史，同时通过 `YangPayload.raw` 随标准化 JSON 和扩展推送。
数据库保存版本化原文，并在发布事务中同步维护全文索引。编码报告限额同时计算原文与标准化内容。

报告携带 `transformation`：`parser_id`、`parser_version`、`code_digest`、`format`、可选
`template_digest` 和 `binding_revision=0`。代码摘要覆盖整个不可变标准化器定义，模板另有 SHA-256
摘要。查询/历史/快照的 `parsing` 元数据返回这些来源信息。它是采集方声明的证据，不是权限或
某段程序确实运行过的证明。数据库检查它与 collector 元数据的一致性，并独立校验全部标准与私有输出。

ACK 表示数据库耐久接收；`published` 才表示校验及原子发布成功。非法输出被隔离，当前配置不变。

## 执行预算

每次调用使用独立 Engine/Scope，按脚本摘要缓存最多 32 个编译 AST。最多并行执行四次转换，
阻塞工作真正结束后才释放槽位；等待槽位超过五秒失败。脚本限制 1000 万次操作、32 层调用、
表达式深度、五秒 progress 截止时间、数组/map 各 100000 项及单字符串 64 MiB。脚本和模板分别
最多 256 KiB，输入/输出最多 64 MiB，提取记录最多 100000 行，JSON 嵌套深度受限。目录最多
128 个不可变版本和 4096 个绑定。

宿主不注册文件、网络或进程函数，禁用 import 和 `eval`，丢弃 print/debug 输出。错误消息不包含
脚本抛出的值或配置内容。这些是应用预算，不是整个进程内存的硬沙箱。TextFSM/原生辅助函数与 JSON
转换不计入 Rhai 操作计数。转换仍会一次处理完整的采集结果。
