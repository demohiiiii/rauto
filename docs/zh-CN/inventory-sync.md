# 只读连接同步 v1

[English](../en/inventory-sync.md) | [简体中文](inventory-sync.md)

Netterm 可通过普通 `rauto serve`、`rauto web` 或嵌入式 HTTP 服务按需拉取连接，可选同步凭证元数据。Agent 管理端口不提供这些集成路由。[可选的 gRPC 接口](integration-grpc.md)只支持账号预览，不提供版本化快照。无需安装 Agent、链接 SDK 或读取数据库。原有 `/api/connections` 和 `/api/credentials` 管理接口保持不变。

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

修订不超过 `9007199254740991`。普通清单不返回凭证、用户名、任意变量、路径或原始输出。仅修改凭证、绑定或变量不会推进资产修订，也不会使普通游标失效。写入请使用平台接口，直接修改 SQLite 会绕过事务修订逻辑。

改名时原名或新名如被调度、显式设备绑定或编排模板的固定目标列表引用，先解除引用。动态分组和标签规则继续按成员匹配。历史记录保留原名。由变量渲染的目标需要管理员自行核对。

## 可选：同步凭证元数据与绑定

以下均为 `GET`，前缀为 `/api/integrations/v1`。当前共享 Web 登录拥有设备凭证管理权限，因此也可读取凭证元数据；这不是独立的只读账号。`include` 只选择响应内容，不授予权限。每页均重新校验会话和权限，响应禁止缓存。普通 `capabilities` 仍只返回 `inventory.read`，兼容依赖该列表的旧模板预览。工作流另用 [`capabilities?include=workflows`](workflow-plans.md) 协商。

1. 请求 `capabilities?include=credentials`。核对实例、代次和 `inventory.read`、`credentials.metadata.read` 两项能力。旧服务可能忽略参数，或调用方只有资产权限；缺少新能力时只能读取普通清单，不能把缺少绑定字段解释为解绑。
2. 拉取 `connections?include=credentials&limit=100` 全部页面，后续页保留 `include=credentials`。每条必有 `credential_id`，字符串表示绑定，显式 `null` 表示未绑定。停用连接也在清单内。
3. 拉取 `credentials?limit=100` 全部页面。只接受 `limit`、`cursor`，按 `credential_id` 严格升序，仅列出上述连接引用的凭证。共享凭证只出现一次。两份清单和普通清单各用各的签名游标，不可混用。页大小均为 1 至 200，默认 100。
4. 所有页的 `instance_id`、`catalog_epoch`、`scope_id`（`web_inventory_credentials_v1`）、`catalog_revision` 和 `credential_catalog_revision` 必须一致。两份首页之间发生写入时，即使都返回 200 也可能不一致。出现差异或 `409` 时丢弃两份临时结果，从扩展连接第一页重拉，建议只自动重试一次。
5. 只接收完整末页，检查 ID 唯一且递增，凭证 ID 集合须恰好等于所有非空绑定的集合。缺字段、悬空绑定、重复游标、截断或超限均保留上次确认的快照。建议 Netterm 每份清单最多接收 8 MiB、1024 个后续游标。

[配对样例](../../tests/fixtures/credential-sync-v1.json)含两份空页、两台设备共用一份凭证和一台未绑定设备。凭证条目只包含以下六个字段：

| 字段 | 语义 |
| --- | --- |
| `credential_id` | 来源键为 `(instance_id, credential_id)`。更名保留 ID，同名删除再建获得新 ID |
| `revision` | 从 1 开始，每次成功保存递增，包括只换密码和重复保存。与本机凭证版本独立 |
| `name`、`username` | 必填，按领域规则去除首尾空白、保留大小写。用户名用于预填 SSH 登录名 |
| `auth_type` | `password`、`private_key`、`private_key_file` 或 `agent` |
| `has_auth_secret` | 仅表示服务端有非空认证存储引用。Agent 和无口令密钥文件可为 `false`，不表示本机已配置或认证可用 |

凭证目录修订从 0 开始。创建、保存、删除凭证，以及带绑定的连接增删、设绑、换绑或解绑，均在同一事务内推进一次。未引用的凭证变化也可导致跳号。只改地址、分组或启停仅推进资产修订；地址和绑定一起修改则两边各推进一次。计数溢出或写入失败时整笔回滚。CLI、Web 及批量导入复用相同规则，导入按成功行提交。

Netterm 应按 `connection_id` 确认设备，即使资产修订不变也检查换绑、用户名和凭证修订。用最终用户名去重；仅旧服务或明确空绑定可使用默认用户名。新映射默认为「待配置」，核对目标、用户名和关联设备后再应用本机密码、密钥文件或 Agent。来源消失不删除本机凭证。上述分页接口不解析或传输密码、密钥、口令、Enable 配置、令牌、密文、存储引用、文件路径或连接变量。工作流仍由服务端独立解析认证材料。

## 完整凭证一键同步

默认关闭。只在可信环境下用 `rauto serve --bind 127.0.0.1 --allow-credential-secret-export` 或 `rauto web --allow-credential-secret-export` 启动，也可设置 `RAUTO_ALLOW_CREDENTIAL_SECRET_EXPORT=1`。嵌入式服务设置 `ServeOptions.allow_credential_secret_export = true`。去掉开关和环境变量并重启即可关闭，已同步到客户端的凭证不会被撤回。

**开启后，持有 Web 管理会话的客户端可以下载所有设备的明文凭证，包括未绑定账号。** 远程连接必须经可信 HTTPS 网关，禁止记录请求头和响应体。服务本身不强制 TLS，不能将启用导出的明文 HTTP 端口直接暴露到网络。若不希望认证材料离开 rauto，改用[托管 SSH 终端](bastion.md)。

1. 在 Netterm 凭证中心选择「从 rauto 同步」。客户端使用 Web 登录 Cookie 请求 `GET /api/integrations/v1/capabilities?include=credentials`。只有 Web 管理员且开关开启时才声明 `credentials.secrets.read`。能力缺失或遇到 `403`、旧服务 `404` 时保留本机绑定，回退到元数据模式。Agent 和 gRPC 不支持导出。
2. 核对来源和同步范围。原生客户端以 `application/json` 调用 `POST /api/integrations/v1/credentials/export`，不发送 `Origin`（服务拒绝带该头的请求）。单条或多条用 `{"credential_ids":["cred_01"],"expected_credential_catalog_revision":12}`；全部用 `{"credential_ids":[]}`。必须明确给出数组。目录修订可省略，合并设备绑定时应传入。请求体最多 64 KiB，去重后最多 200 条；所选存储字段总量和序列化响应分别不得超过 8 MiB。超限返回 `400 invalid_query` 而非截断，此时先用 `GET /api/credentials` 取得 ID 和修订，再按同一修订分小批请求。每个服务最多同时导出两批，包含尚未释放的响应缓冲区。收到 `429 too_many_exports` 时稍后重试。
3. 响应包含 `instance_id`、`catalog_epoch`、`credential_catalog_revision` 和 `items`。按 `credential_id` 匹配，不依赖返回顺序。每项含 `revision`、`name`、`username`、`auth_type`、`password`、`private_key`、`private_key_path`、`passphrase`、`enable_enabled`、`enable_password`，不适用的认证字段为 `null`。内联私钥返回内容；文件型只返回服务端路径和可选口令，不读取文件；Agent 不提供密钥。后两种需本机已有相应文件或 Agent。
4. 核对实例、代次、修订后再整批应用，敏感内容只存入本机安全存储。缺少指定 ID 返回 `404 credential_not_found`，目录变化返回 `409 snapshot_changed`，密钥不可用或解密失败返回 `500 credential_secret_read_failed`。失败不返回部分数据；保留原绑定并按 `trace_id` 排查。响应禁止缓存，成功审计仅记录追踪 ID、数量和凭证 ID。

## 凭证中心：全部账号的元数据

Web 管理员可通过 `GET /api/credentials` 读取所有账号，包括 `connection_count` 为 0 的未绑定账号。响应仍为原有的管理接口数组，`id` 对应集成清单的 `credential_id`。`auth_type` 可用于预选认证方式。`private_key_path` 仅指服务端路径，不代表客户端存在同一文件。`has_password`、`has_passphrase` 和 `has_enable_password` 只表示服务端存储状态，不能用来判断本机是否已有可用凭证。

编辑时保留 `GET /api/credentials/{id}` 返回的 `ETag`，在同一 ID 的 `PUT` 或 `DELETE` 中原样作为 `If-Match` 发送，仅支持一个带双引号的修订号。版本过期返回 `412 credential_changed`，请重新加载并核对后再操作。省略请求头时兼容原写入行为。此版本号不是目录修订号。

响应头 `X-Rauto-Instance-Id`、`X-Rauto-Catalog-Epoch`、`X-Rauto-Credential-Catalog-Revision` 与数组来自同一次只读快照。独立刷新时无需传入版本。若要与设备清单合并，可在请求头 `X-Rauto-Expected-Credential-Catalog-Revision` 中传入清单的十进制凭证目录修订。重复或非法值返回 `400`，修订不符返回 `409`（`error.code` 为 `snapshot_changed`）。客户端还须核对实例与代次；不匹配或缺少响应头时不要自动合并。此接口不改变集成分页范围，也不向 Agent 或 gRPC 增加权限。

## 错误与运维

错误 JSON 包含 `code`、`message` 和单次请求的 `trace_id`。

| HTTP | `code` | 处理 |
| --- | --- | --- |
| 400 | `invalid_query`、`invalid_limit`、`invalid_cursor` | 检查参数，丢弃无效游标 |
| 401 | `unauthorized` | 重新登录，重新核对能力并从头读取 |
| 403 | `forbidden` | 缺少凭证读取权限，停止扩展同步并保留已确认绑定 |
| 409 | `snapshot_changed` | 快照已变化，从第一页重新读取；扩展同步须重拉两份清单 |
| 500 | `inventory_read_failed`、`credential_read_failed` | 数据损坏、引用悬空或读取失败。保留基线，报告追踪 ID 并排查数据 |

在目标 `RAUTO_HOME` 中，独立克隆部署首次开放访问前运行 `rauto inventory reset-instance`，同时更新实例、代次和游标签名密钥。恢复数据库前停止服务和其他 rauto 进程，使用 `rauto backup restore <归档路径>` 自动轮换备份库的代次。外部灾备回滚后运行 `rauto inventory rotate-epoch`，保留实例 ID。恢复后启动服务再同步。普通重启、升级和域名变更均无需运行这些命令。
