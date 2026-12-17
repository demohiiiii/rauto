# Netterm 只读 gRPC 预览（P0）

[English](../en/integration-grpc.md) | [简体中文](integration-grpc.md)

普通服务默认关闭集成 gRPC。显式启用时复用 `netfact-protocol 0.0.1` 的 `netfact.agent.v1.AgentTaskService` 和生成的 `AgentTaskServiceClient`，不需要注册 Agent。此版本只适合按需预览连接并预填用户名。持续同步、来源绑定、后台更新和删除判断仍应使用[带修订号的 HTTP 快照](inventory-sync.md)。

## 配置与启动

为每个客户端独立生成 32 个加密安全随机字节，用无填充 base64url 编码为令牌文本。将文本放入客户端系统凭据存储；对**令牌文本的 UTF-8 字节**计算 SHA-256，不包含换行。服务端 JSON 只保存 64 位小写十六进制摘要，文件仅允许服务账号读取。不要复用 Web 密码或 Agent Token。替换示例中的占位值并设置未来的 RFC 3339 到期时间。

```json
{
  "clients": [
    {
      "id": "netterm-east",
      "token_sha256": "<替换为令牌文本的 SHA-256 小写十六进制摘要>",
      "scopes": ["inventory.read", "credentials.metadata.read"],
      "expires_at": "2030-01-01T00:00:00Z"
    }
  ]
}
```

`clients` 不可为空。ID 长 1–128 个字符，只允许 ASCII 字母、数字、点、短横线和下划线。ID、摘要不能重复。每个客户端的权限列表非空、不能重复，只接受上面两种权限。配置无法读取或格式无效时启动失败，不会降级为匿名访问。替换文件后重启服务完成轮换或撤销；每次调用都会检查到期时间。

```sh
rauto serve --bind 127.0.0.1 --port 3000 --integration-grpc-config /etc/rauto/integration.json
# 或者启用 Web 界面，环境变量的值是文件路径
RAUTO_INTEGRATION_GRPC_CONFIG=/etc/rauto/integration.json rauto web --bind 127.0.0.1 --port 3000
```

分别使用 `cli,server` 或 `web` 特性。HTTP/1.1 接口与 HTTP/2 gRPC 共用端口。明文直连仅限受信任的回环环境。远程部署应通过支持 HTTP/2、gRPC trailers 和后端 HTTP/2 的 TLS 入口，限制对后端监听地址的访问，不记录请求头。Web Cookie、`x-api-key` 和 Agent Token 均不能替代集成令牌。

嵌入式服务需要 `server` 特性。原 `rauto::serve(listener, password, shutdown)` 始终关闭集成 gRPC，不读取 CLI 环境变量。显式启用时：

```rust
let mut options = rauto::ServeOptions::default();
options.integration_grpc = Some(rauto::IntegrationGrpcConfig::from_file(config_path)?);
rauto::serve_with_options(listener, password, options, shutdown).await?;
```

## 联调示例

服务端为每次 RPC 设置 30 秒的处理上限。客户端可通过 `grpc-timeout` 指定更短的时限，如 `500m` 表示 500 毫秒。超时返回 `DEADLINE_EXCEEDED`，格式错误或重复的超时字段返回 `INVALID_ARGUMENT`。

保存或导入连接时，SSH 端口可以留空，填写时范围为 1–65535。缺少主机或端口的连接不参与预览。已存储的零端口仍被视为损坏数据，需修正对应连接后重新读取。

每个一元请求均为空消息，必须在初始 metadata 中提供唯一的 `authorization: Bearer <token>`。调用方身份由服务端根据摘要确定。以下按 protobuf 字段名展示脱敏结果，其余字段均为默认值。

| 方法 | 必需权限 | 返回范围 |
| --- | --- | --- |
| `GetAgentInfo` | `inventory.read` | 名称、版本、实际获授权限，`managed=false`，不返回全局统计 |
| `ListConnections` | `inventory.read` | 仅启用且主机和端口齐全的 SSH 连接；无凭证权限时所有绑定字段均为空 |
| `ListCredentials` | 两项权限 | 仅上述连接引用的凭证，按 ID 去重，只有下方五项字段 |

```text
GetAgentInfo
  name=rauto version=0.5.3 managed=false capabilities=[inventory.read, credentials.metadata.read]
ListConnections
  name=core-a host=192.0.2.10 port=22 credential_id=cred-east credential_name=East
  name=core-b host=192.0.2.11 port=22 credential_id=cred-east credential_name=East
  name=lab-c  host=192.0.2.12 port=22 credential_id="" credential_name=""
ListCredentials
  id=cred-east name=East username=ops auth_type=agent has_auth_secret=false
```

通过 `credential_id` 匹配 `id`，两台 `core` 均预填 `ops`。`lab-c` 可用默认用户名，否则提示补填。认证类型为 `password`、`private_key`、`private_key_file` 或 `agent`。`has_auth_secret` 仅表示服务端存在非空存储引用。接口不读取钥匙串、不传输密码、私钥、文件路径、Enable 配置或连接变量。本机认证必须由用户另行选择并确认。

两次列表读取之间可能发生变化。缺失、重复或多余凭证均应丢弃本轮预览。不要用服务名或连接名充当稳定 ID。请求、响应各限 4 MiB，超过返回 `RESOURCE_EXHAUSTED`，不截断。缺失、错误或过期令牌返回 `UNAUTHENTICATED`，权限不足返回 `PERMISSION_DENIED`，其他 Agent 方法一律 `UNIMPLEMENTED`。数据损坏、悬空绑定或存储失败时整次读取失败。记录错误 metadata 中的 `x-rauto-error-code` 和 `x-rauto-trace-id` 排查，不要记录令牌或自动切换认证方式。
