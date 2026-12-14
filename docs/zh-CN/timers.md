# 可复用定时器

[English](../en/timers.md) | [简体中文](timers.md)

定时器定义名称、五段式 Cron 表达式、IANA 时区和启用状态。采集推送绑定与普通
定时任务通过稳定 ID 引用它。定义和引用保存在 rauto 的 SQLite 数据库中，通过
CLI、认证 API 和 Web **定时器**菜单管理。请持续运行 `rauto web`、`rauto serve`
或 `rauto agent`；单次 CLI 命令不会启动调度器。CLI 管理需要与服务使用相同的
`RAUTO_HOME`。

## 按定时器采集推送

启动服务时指定[推送目标](multi-source-collection.md#绑定和采集)，并通过现有目录管理设备、profile、
Show 对象及标准化器，再创建定时器：

```sh
rauto timer create --content '{"name":"every-five-minutes","cron_expression":"*/5 * * * *","timezone":"Asia/Shanghai"}'
rauto timer list
```

复制返回的 `id`（例如 `timer-…`），替换下面的 `TIMER_ID`：

```sh
rauto netfact bind Huawei-69 --format huawei-vrp-running-config --timer-id TIMER_ID
rauto netfact bind Huawei-69 --kind route \
  --format huawei-vrp-ipv4-routes --timer-id TIMER_ID
rauto netfact rule set east-huawei --group east --vendor-regex '(?i)^huawei$' \
  --format huawei-vrp-running-config --timer-id TIMER_ID
```

不同采集周期可以使用不同的定时器 ID。不传 `--timer-id` 表示仅手动采集，或清除
已有定时器引用。不绑定定时器时，成功的原生 Show/配置获取操作和 `netfact collect`
仍会采集绑定数据。显式设备绑定优先于规则，显式停用的绑定也会阻止继承规则。
设备组、标签和正则规则当前只采集 `running`，运行数据集使用显式设备绑定；数据集
及标准化器声明细节见[多采集项推送](multi-source-collection.md)。

在 Web 的**定时器**菜单创建定时器后，在**数据推送**的设备绑定或规则绑定编辑器中选择。
列表会显示绑定的定时器及暂停状态。

每次触发按以下路径处理：

1. 现有持久化调度器将采集任务入队并领取执行。
2. 设备绑定选择已保存的采集项；规则重新匹配当前设备清单并排除显式覆盖设备。
   规则发生冲突时，本轮任务在发送设备命令前失败。
3. `running` 复用配置获取，其他采集项执行已保存的 Show 对象。命令、profile 和
   凭据仍由 rauto 的现有目录管理。
4. 经过 TextFSM/Rhai 标准化以及现有绑定和会话有效性检查后，成功的采集结果写入
   SQLite 持久 Outbox。
5. 推送工作器向启动时固定的数据库目标发送报告，并独立跟踪数据库回执。

采集任务成功表示本地报告已经入队，不代表数据库已经发布。通过**任务**页面、
`rauto netfact status --json` 和数据库查询接口分别查看执行、投递与已发布数据。
定时采集任务结果包含 `timer_id`、`target` 和 `queued_deliveries`。规则当前没有有效
设备时，成功返回空结果。某台设备采集失败时，仍会尝试其他设备，并以有长度限制的
错误摘要将本轮任务标记为失败；已经入队的报告仍有效。

如果进程在报告入队后、调度完成前退出，租约到期后可重新领取同一次 `netfact_collect` 运行。
调度器按运行 ID、连接名、采集项和目标查找已入队记录，复用原投递编号并跳过已完成的设备采集。
记录随调度运行保留，即使终态报告已清理也有效。事务提交前中断的设备读取可能再次执行。
手动采集、下一次触发和普通定时任务各自独立。

## 普通任务引用定时器

定时任务编辑器提供**定时器**选择框。选择后，由定时器统一管理 Cron 表达式与
时区，重叠、错过触发和运行时限策略仍由任务管理。原有直接填写 Cron 的任务仍受支持。

```json
{
  "name": "scheduled-backup",
  "timer_id": "TIMER_ID",
  "action": {
    "type": "config_fetch",
    "targets": ["Huawei-69"],
    "kind": "running"
  },
  "overlap_policy": "skip",
  "misfire_policy": "fire_once",
  "max_runtime_seconds": 3600
}
```

通过 `rauto schedule create --file task.json` 或 `POST /api/schedules` 保存。
指定 `timer_id` 时可以省略 `cron_expression`；返回的任务记录包含实际生效的 Cron
与时区。将 `timer_id` 改为 null，或在替换请求中省略它时，必须提供有效的内联 Cron。
可以引用暂停的定时器，此时任务本身保持启用，但自动触发暂停；任务也可以独立停用。

采集计划复用现有调度器的持久队列、租约和历史，固定使用重叠 `skip`、错过触发
`fire_once`、3600 秒运行时限，整个运行时最多并发执行四个任务。同一规则下的设备
在该时限内依次采集。采集计划通过绑定管理，不显示在普通任务 CRUD 列表中；执行
结果仍显示在**任务**页面。每个显式配置的计划独立执行。

## 生命周期与管理

```sh
rauto timer show every-five-minutes
rauto timer disable TIMER_ID
rauto timer enable TIMER_ID
rauto timer update TIMER_ID --content '{"name":"hourly","cron_expression":"0 * * * *","timezone":"Asia/Shanghai","enabled":true}'
rauto timer delete TIMER_ID
```

- 修改定时器会在同一事务中更新全部引用任务，并重新计算修改之后的下次触发时间。
  暂停会取消尚未执行的自动任务并停止后续触发；恢复后从下一个时间点开始，不逐个
  补发暂停期间的所有周期。已经运行的任务和已经入队的推送报告继续处理。
- 普通任务手动执行和手动采集不受定时器启用状态限制。解绑或停用绑定会停止该绑定
  的后续自动任务；删除已保存设备会释放对应定时器引用并停用显式绑定，同时保留
  投递证据。
- 只要仍被任何任务或绑定引用，即使引用方已停用，也不能删除定时器（HTTP 409）。
  请先解除定时器分配，或删除引用它的普通任务。删除没有引用的定时器只会删除时间定义。
- 运行时停机期间遵循现有错过触发策略：采集计划重启后补执行一次，不重放全部错过
  周期。后续时间按定时器时区计算，包括夏令时变化。Cron 精度为分钟。
- 采集器需要启动时选定的 sink 和已准备好的源会话。失败的采集会记录执行结果，投递
  重试复用持久 Outbox。定时任务不会创建或修改数据库目标。
- HTTP 修改会立即唤醒调度器；使用同一数据库的 CLI 修改将在现有的最长 30 秒扫描
  周期内生效。

## HTTP 契约

定时器端点沿用 rauto 管理 API 的认证方式，Web/Serve 和 Agent 运行时均可使用。
这些端点不会为数据库增加 HTTP API。

| 方法与路径 | 请求 / 返回 |
| --- | --- |
| `GET /api/timers` | `StoredTimer` 对象列表 |
| `POST /api/timers` | `TimerDefinition`；HTTP 201 和新建的 `StoredTimer` |
| `GET /api/timers/{id}` | 单个 `StoredTimer`；不存在时 HTTP 404 |
| `PUT /api/timers/{id}` | 替换 `TimerDefinition`；返回更新后的 `StoredTimer` |
| `DELETE /api/timers/{id}` | `{"id":"…","changed":true}`；被引用时 HTTP 409 |
| `POST /api/timers/{id}/enable` | 恢复触发；返回更新后的 `StoredTimer` |
| `POST /api/timers/{id}/disable` | 暂停触发；返回更新后的 `StoredTimer` |
| `POST /api/schedules/preview` | `{"cron_expression":"*/5 * * * *","timezone":"UTC"}`；返回 `{"next_runs":["…"]}` |

`TimerDefinition` 必须提供 `name`（去除首尾空格后 1–120 个字符）与
`cron_expression`（分钟、小时、日、月、星期）。`timezone` 默认为 `Asia/Shanghai`，
`enabled` 默认为 true。未知字段、非法 Cron/时区以及没有未来触发时间的表达式会被
拒绝（HTTP 400）。名称不能重复（HTTP 409），ID 自动生成且不能修改。CLI 可以用 ID
或完整名称选择定时器，HTTP 引用必须使用 ID。

`StoredTimer` 在同一层级包含定义字段和 `id`、`reference_count`、`created_at`、
`updated_at`（RFC 3339）。引用数量包含普通任务和托管采集计划，包括停用项，并非
设备数量。`POST /api/netfact/bindings`、`POST /api/netfact/binding-rules` 与普通任务
创建/更新请求都接受可选、可为 null 的 `timer_id`。引用不存在的定时器会拒绝整次写入，
保留原来的绑定或任务。
