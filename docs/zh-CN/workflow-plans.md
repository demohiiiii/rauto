# 工作流计划、提交和任务管理 v1

[English](../en/workflow-plans.md) | [简体中文](workflow-plans.md)

沿用[连接同步](inventory-sync.md)的普通 Web 登录和实例校验。在 `/api/integrations/v1/capabilities?include=workflows` 中检查 `workflow.plan`。它仅表示支持预览，不表示有可用模板或执行权限。没有 `workflow.submit` 时隐藏提交按钮。不要用已有的执行接口代替提交。

## 在 rauto 主机上发布

新建和升级前的模板默认均不公开。先用现有 CLI 或 Web 编辑器保存一个名为 `report` 的事务工作流。选择与服务相同的 `RAUTO_HOME`，从仓库根目录运行：

```sh
rauto tx-workflow publish report --file tests/fixtures/workflow-publication-v1.json
rauto tx-workflow unpublish report
```

第二条用于下架。发布只开放给本机 CLI，不在 Web、集成 API 或 Agent gRPC 中提供发布操作。普通 Web 会话本身仍有原来的管理权限，发布清单只约束新的集成接口，并非独立的只读账号。模板内容改变自动下架，复核后重新发布。发布配置改变、下架、内容改变均增加 `workflow_revision`，重复相同操作不增加。删除重建会分配新的 `workflow_id`。

[发布文件示例](../../tests/fixtures/workflow-publication-v1.json)中所有字段均为公开信息，不要填写凭证、设备命令或敏感默认值。必须提供 `description`、发布者声明的 `risk`（`read_only`、`change`、`high`）及 `parameters`（无参数时为 `{}`）。风险等级不代表自动判定。发布文件与计划请求分别限制为 64 KiB。

- 最多 64 个参数，名称为 ASCII 字母开头的字母、数字或下划线，最长 64 字符。连接字段、凭证字段和模板上下文保留字不能作参数名。
- 支持 `string`、`integer`、`boolean`，可指定 `description`、`required`、`default` 和 `enum`。仅缺省时填入默认值，仍缺少必填项时拒绝。类型不做隐式转换。整数支持 `minimum` / `maximum`（JSON 安全整数），字符串支持 `max_length`（最多 1024 字符，不允许控制字符）。
- 不限制枚举时省略 `enum`。显式提供时须包含 1 至 100 个不重复、类型和范围均有效的值。`default`、`enum` 和数值或长度约束均不能为 `null`。
- 发布时校验静态工作流的结构、操作和回滚策略。动态模板会检查所有分支的模板语法和控制结构，不执行表达式。预览时才按实际参数展开并校验结果。
- 仅支持内联事务块，可使用循环和分支。使用 `{{ vars.section }}` 访问参数，`connection` 仅提供 `name`、`host`、`port`、`device_profile`。渲染不加载外部块、其他连接、连接变量或秘密。预览检查凭证配置是否齐全，不连接设备、不验证实际登录能力、不创建任务。仅供预览的工作流不需要主密钥。

## Netterm 联调

以下路径都以 `/api/integrations/v1` 为前缀，均需登录。

1. `GET /workflows` 返回数组，每项含 `workflow_id`、`workflow_revision`、`name`、`description`、`risk`、`allow_submit`。空数组表示没有已发布模板。
2. `GET /workflows/{id}` 还返回 `parameters`、`min_targets: 1` 和 `max_targets: 1`。按参数定义生成表单。
3. `POST /workflow-plans` 发送 JSON，版本从模板详情和已确认的连接快照读取。请求不得携带模板正文或自定义连接。

```json
{"workflow_id":"wf_demo","workflow_revision":2,"targets":[{"connection_id":"conn_demo","revision":1}],"parameters":{"section":"system"}}
```

成功响应示例（标识和时间仅作示意）：

```json
{
  "plan_id":"plan_demo", "expires_at":"2026-12-17T08:05:00Z",
  "workflow_id":"wf_demo", "workflow_revision":2,
  "targets":[{"connection_id":"conn_demo","revision":1,"name":"edge","host":"192.0.2.20","port":22}],
  "steps":[{"block":1,"step_count":2,"fail_fast":true,"rollback_policy":"none"}],
  "warnings":["preview_only"], "blockers":[], "can_submit":false
}
```

`steps` 按块列出序号、步骤数、失败停止与回滚策略，不返回原始命令或渲染后的块名称。预览标识绑定会话、实例和代次、模板版本、目标版本、凭证版本、实际参数、命令策略、渲染结果和五分钟有效期。未提交时，到期、切换登录或修改输入后须重新预览。

`200` 仍须检查 `blockers`。阻断时 `plan_id` 和 `expires_at` 为 `null`，可用响应中的 `trace_id` 查询服务端脱敏分类。预览通过时不返回 `trace_id`。`warnings` 中的 `preview_only` 表示模板仅供预览，还可能包含 `configuration_change` 或 `high_risk`。

- `target_disabled`、`incomplete_endpoint`、`credential_unavailable`：目标停用、地址不全或凭证未配置。
- `unsupported_profile`：可执行计划要求连接明确配置内置设备类型，暂不支持自动探测或自定义类型。
- `missing_variable`、`invalid_template`、`invalid_control`：已选分支缺少变量、模板渲染失败或循环和分支控制无效。
- `invalid_workflow`、`execution_policy_denied`：展开后的工作流无效或命令策略拒绝。

错误返回 `code`、`message`、`trace_id`。`401` 重新登录，`404` 重新选择已发布模板或目标，`409 plan_stale` 刷新版本，`422 invalid_parameters` / `invalid_targets` 修正表单。`invalid_request` 表示请求格式、字段、大小或内容类型不符合要求。`500 workflow_read_failed` 请保留追踪 ID。

## 主密钥恢复

只有可执行计划需要加密保存快照。遇到 `500 workflow_read_failed` 时，用 `trace_id` 在服务日志中查找 `stage`、`backend`、`error_kind`、`retryable` 和 `os_status`（如有）。如果 `stage` 为 `master_key`，请核对实际运行 `rauto serve` 的账号和登录会话，不能只看当前终端。修改 `HOME` 或 `RAUTO_HOME` 不能保证隔离系统钥匙串。

- **首次写入加密数据**：Linux 缺少会话总线，或 macOS 探测默认用户钥匙串时返回 `-25307`，且没有现存密钥、加密凭证、快照或校验记录时，rauto 才可创建 `$RAUTO_HOME/keys/master.key`（目录 `0700`，文件 `0600`）。重启后即使钥匙串恢复可用，仍优先使用验证通过的原文件密钥。
- **钥匙串锁定或拒绝访问**：macOS 取消授权、认证失败或交互受限（`-128`、`-25293`、`-25308`、`-25315`）不会触发文件回退。请解锁原钥匙串，并核对服务账号的访问权限。其他探测异常或探测成功后的读写故障也会中止初始化。
- **密钥缺失或不匹配**：遇到 `missing` 或 `history_mismatch`，请从原钥匙串或可信备份恢复匹配的密钥。rauto 备份会包含已存在的 `keys/master.key`，但不会导出系统钥匙串中的主密钥。请特别保护同时含有密钥与数据库的归档，恢复数据库前先停服。

恢复原钥匙串或 `keys/master.key` 的访问权限后，可在同一进程重试预览。服务只缓存成功的初始化结果。保存失败不会返回计划 ID，也不会创建任务。已排队的快照会保留：暂时性故障每 5 秒重试，缺失、拒绝访问等故障每 60 秒重试。成功生成可提交计划也会唤醒队列。

升级旧库后首次使用时，rauto 用历史凭证和快照验证候选密钥。只要能验证部分历史且没有其他密钥与之冲突，单条损坏的快照不会阻止使用正常记录。若历史密文全部无法验证，或文件和钥匙串中的不同密钥分别能验证部分记录，rauto 会拒绝写入。请恢复原存储访问，不要覆盖密钥或删除密文。

验证成功后，数据库会保存一条独立的加密校验记录，不保存主密钥。即使凭证和计划全部清空，仍须保留原密钥。恢复备份时请使用与该数据库匹配的密钥。

## 确认、提交和恢复

示例文件和旧发布配置默认只读。管理员审核模板及所有分支后，在发布文件顶层添加 `"allow_submit": true` 并用本机 CLI 重新发布。可执行模板的每个字符串参数都必须限定 `enum`。授权适用于共享 Web 管理主体可见且启用的连接，不是按设备单独授权。此流程面向终端的普通服务 HTTP 接口，不增加 Agent、gRPC 或 Web 编辑器入口。

1. 仅在能力包含 `workflow.submit` 且预览返回 `can_submit: true` 时显示确认操作。向用户展示目标、风险和步骤。每次确认生成并保存一个随机 `Idempotency-Key`（建议 UUID，1–128 个 ASCII 字母、数字、`-` 或 `_`）。
2. 同一登录会话 `POST /workflow-runs`，带一个 `Idempotency-Key` 请求头和 `Content-Type: application/json`。正文为 `{"plan_id":"plan_demo"}`，可附加[共享终端绑定](bastion.md)，最多 1 KiB。原子入队后返回 `202`：

```json
{"accepted":true,"task_id":"task_demo","operation":"tx_workflow","status":"queued"}
```

3. 超时、断线或 `503` 时先 `GET /workflow-runs/by-request/{request_id}`，路径参数即原键。`200` 返回原受理回执。使用回执中的 `task_id` 查询 `GET /tasks/{task_id}`。仅 `404 request_not_found` 时才用**原键和原计划**重试。新计划和新键都需要用户重新确认。
4. 同一实例的共享 Web 主体在重新登录后仍可查回执。幂等记录随任务永久保留，不按计划有效期清理。相同键和计划始终返回原回执；同键不同计划返回 `409 idempotency_conflict`。无效键返回 `400 invalid_idempotency_key`。已消费计划换键、过期、版本或执行策略变化返回 `409 plan_stale`，需重新预览并由用户再次确认。

服务端加密暂存可执行计划，领取任务后清除快照。五分钟限制只针对受理。关闭客户端后任务继续执行。普通服务重启后恢复排队任务，在取得设备执行锁后再次复核发布授权、目标、凭证和策略。已开始且结果未知的任务进入 `interrupted`，重试前需人工核实设备状态。

共享提交时请保持终端在线，直到执行器接管。受理时确定的绑定不会因使用相同幂等键和计划重试而改变。若出队时终端已断开、有新的未提交输入或已不存在（包括服务重启），任务失败，不另建连接。接管后 WebSocket 断线不打断事务或回滚。

## 查询任务与取消

分别检查 `tasks.read` 和 `tasks.cancel`。两个接口均要求普通 Web 登录，按当前实例及共享 Web 管理主体核对任务归属。登录失效返回 `401`。其他实例、其他任务来源和缺失任务统一返回 `404 task_not_found`。

`GET /api/integrations/v1/tasks/{task_id}?after_seq=3` 返回当前状态和序号大于 3 的事件。首次查询可省略 `after_seq`，默认值为 0。每页最多 100 条，按 `seq` 升序返回。用 `next_seq` 继续查询，`has_more` 为真时立即取下一页。空页保留原游标。无效游标返回 `400 invalid_query`。客户端按 `(task_id, seq)` 去重，通信中断时显示“状态未知”，恢复后沿用原游标。

```json
{
  "task_id": "task_demo", "operation": "tx_workflow", "status": "cancelled",
  "outcome": "partial_success",
  "targets": [{
    "connection_id": "conn_demo", "reason": "cancelled",
    "counts": {"total":2,"succeeded":1,"failed":0,"skipped":1,"pending":0,"unknown":0}
  }],
  "events": [
    {"seq":4,"event_type":"step_completed","stage":"cancelling","occurred_at":"2026-12-17T08:01:02Z",
     "progress":{"block":1,"committed":true,"steps":[{"step":1,"execution":"succeeded","rollback":"not_needed"}]}},
    {"seq":5,"event_type":"failed","stage":"cancelled","occurred_at":"2026-12-17T08:01:02Z"}
  ],
  "next_seq":5, "has_more":false
}
```

各目标的 `counts` 按事务块统计。`pending` 包含执行中和等待中的块，`unknown` 表示结果待核实。`step_completed` 事件按块列出各步骤的正向执行与回滚状态，块和步骤均从 1 编号。展示时使用 `status` 和事件 `stage`，结合 `outcome` 判断是否部分成功。任务终结前 `outcome` 为 `null`。`reason` 可为 `null`、`plan_stale`、`snapshot_unavailable`、`preparation_failed`、`execution_failed`、`block_failed`、`cancelled` 或 `interrupted`。

`POST /api/integrations/v1/tasks/{task_id}/cancel` 发送空请求，响应包含 `task_id` 与 `status`。可安全重复调用。

| 请求时状态 | 响应与后续处理 |
| --- | --- |
| `queued` | `200 cancelled`，立即移出队列 |
| `running`、`cancelling` | `202 cancelling`，继续轮询至终态 |
| `success`、`failed`、`cancelled`、`interrupted` | `200`，返回已有终态 |

执行器在等待连接期间和发送首个事务块前检查取消请求。全部块都采用 `none` 回滚策略时，执行器还会在块之间检查。含回滚策略的工作流由 rneter 整体执行，以保留跨块回滚。最后一个执行单元已开始时，最终状态取实际执行结果。取消只跳过尚可停止的工作，已执行的变更需根据步骤记录核实。兼容接口 `GET /api/tasks/{task_id}` 将取消与中断表示为 `failed`，具体原因在 `result_summary.details.reason`。
