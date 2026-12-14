# 受管 Agent 控制

[English](../en/agent-control.md) | [简体中文](agent-control.md)

`rauto agent` 主动建立双向 gRPC 连接，接收任务并上报运行状态和设备清单。
远程控制无需开放本地 API 端口。仅需本地工作台时，使用 `rauto web`。

```sh
rauto agent \
  --netfact-endpoint http://127.0.0.1:50051 \
  --netfact-space east \
  --netfact-create-space \
  --netfact-agent-id rauto-east
```

端点和空间必填，不能通过 API 修改。来源 ID 可选，默认 `rauto-<hostname>`。
密码模式使用 `--netfact-username` 和 `--netfact-password-env` 替代来源 ID，
应先创建 Agent 账户并授予空间访问权限。TLS 参数和环境变量见 `rauto agent --help`。

## 本地监听与上报

本地监听默认是 `127.0.0.1:8123`；`--port 0` 分配临时端口。
`--agent-token` / `RAUTO_AGENT_TOKEN` 可选用于保护该监听，对外绑定时必须提供。
它独立于数据库认证。`--heartbeat-interval` / `RAUTO_AGENT_HEARTBEAT_INTERVAL`
默认 30 秒，接受 1–3600。`--probe-report-interval` /
`RAUTO_AGENT_PROBE_REPORT_INTERVAL` 默认 300 秒；零表示禁用周期设备探测。
Agent 身份在无认证模式下是来源 ID，在密码模式下是用户名。

每个空间/Agent 只有一条控制通道，最多同时执行 16 个任务，消息上限 16 MiB，
其中任务封装预留 4 KiB。配置摄取分块与此独立；任务上传和结果不分块。第一条
通道关闭前，第二条连接会被拒绝。断线后使用有上限的退避重连；等待中的调用失败，
不会重放。超时/取消仅尽力请求取消，不能撤销已完成的设备操作，也不能取消已经
接受的异步任务。长操作应使用异步任务 ID/事件/回调，不应从断线推断未执行。
