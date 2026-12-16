# 只读连接同步 v1

[English](../en/inventory-sync.md) | [简体中文](inventory-sync.md)

Netterm 可通过普通 `rauto serve`、`rauto web` 或嵌入式 HTTP 服务按需拉取连接。Agent 管理端口不提供这两条路由。无需安装 Agent、链接 SDK 或读取数据库。原有 `/api/connections` 保持不变。

## 拉取流程

1. 使用受信任的 HTTPS 地址，通过 `POST /api/auth/login` 提交 JSON 字段 `password`。仅在当前会话保存返回的 Cookie，每次请求都带上它。结束时调用 `POST /api/auth/logout`。
2. 请求 `GET /api/integrations/v1/capabilities`，确认 `api_version` 为 `1`，`capabilities` 包含 `inventory.read`。`limits.max_page_size` 为 200。仅能力接口返回 404 时可回到旧版手动新增导入。
3. 请求 `GET /api/integrations/v1/connections?limit=100`。`limit` 默认 100，范围 1 至 200。按 `connection_id` 升序读取。中间页 `complete=false`，将 `next_cursor` 原样作为下一页的 `cursor` 查询参数。游标由服务签名，客户端无需解析。
4. 核对每页的 `instance_id`、`catalog_epoch`、`scope_id` 和 `catalog_revision` 一致。只有最后一页 `complete=true` 且 `next_cursor=null` 时才可使用整轮结果。空目录也返回完整末页。任一页失败则丢弃临时结果，保留上次确认的基线。
5. 用 `(instance_id, connection_id)` 比较上次基线、本地值和新快照。远端缺失仅表示当前不可见，保留本地记录。地址、端口或协议变化时重新确认目标和本机凭证。停用不应关闭已打开的终端。

可直接复用[契约样例](../../tests/fixtures/inventory-v1.json)。`initial`、`renamed`、`group_only`、`recreated` 依次展示首次拉取、改名并更换地址、仅分组变化、删除后同名重建。另有 `capabilities`、`empty` 和 `pagination_conflict`。示例 ID 已简化。

## 字段与一致性

| 字段 | 含义 |
| --- | --- |
| `instance_id` | 逻辑数据集标识。地址不变但实例变化时暂停原关联，等待确认 |
| `catalog_epoch` | 数据代次。变化后重新核对基线，禁止跨代比较修订号 |
| `catalog_revision` | 目录级整数，每个影响快照的写事务递增一次。首次迁移从 0 开始 |
| `scope_id` | 当前共享 Web 权限范围 `web_inventory_v1`，包含停用连接 |
| `connection_id`、`revision` | 随机稳定 ID，单条修订从 1 开始。复制、删除后重建获得新 ID |
| `name`、`enabled` | 当前名称和启用状态。改名保留 ID |
| `protocol`、`host`、`port` | 保存的 SSH 端点。缺地址或端口时协议为 `null`，不推断默认端口。任一缺失时禁止直接导入 |
| `groups`、`labels` | 完整分组与标签，排序去重，缺失时为 `[]` |
| `device_profile`、`device_model`、`software_version` | 可为空的设备模板、型号和软件版本 |

修订不超过 `9007199254740991`。接口不返回凭证、用户名、任意变量、路径或原始输出。仅修改凭证或变量不会推进同步修订。写入请使用平台接口，直接修改 SQLite 会绕过事务修订逻辑。

改名时原名或新名如被调度、显式设备绑定或编排模板的固定目标列表引用，先解除引用。动态分组和标签规则继续按成员匹配。历史记录保留原名。由变量渲染的目标需要管理员自行核对。

## 错误与运维

错误 JSON 包含 `code`、`message` 和单次请求的 `trace_id`。

| HTTP | `code` | 处理 |
| --- | --- | --- |
| 400 | `invalid_query`、`invalid_limit`、`invalid_cursor` | 检查参数，丢弃无效游标 |
| 401 | `unauthorized` | 重新登录 |
| 409 | `snapshot_changed` | 快照已变化，从第一页重新读取 |
| 500 | `inventory_read_failed` | 保留基线，报告追踪 ID 并排查数据 |

在目标 `RAUTO_HOME` 中，独立克隆部署首次开放访问前运行 `rauto inventory reset-instance`，同时更新实例、代次和游标签名密钥。恢复数据库前停止服务和其他 rauto 进程，使用 `rauto backup restore <归档路径>` 自动轮换备份库的代次。外部灾备回滚后运行 `rauto inventory rotate-epoch`，保留实例 ID。恢复后启动服务再同步。普通重启、升级和域名变更均无需运行这些命令。
