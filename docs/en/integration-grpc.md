# Netterm read-only gRPC preview (P0)

[English](integration-grpc.md) | [简体中文](../zh-CN/integration-grpc.md)

Integration gRPC is off by default. Opt in to use `netfact.agent.v1.AgentTaskService` and its generated `AgentTaskServiceClient` from `netfact-protocol 0.0.1` without registering an Agent. Use this for on-demand previews and SSH username autofill only. Keep using [versioned HTTP snapshots](inventory-sync.md) for persistent source bindings, background refreshes and deletion decisions.

## Setup

Generate 32 independently random bytes per client with a cryptographically secure generator. Encode them as unpadded base64url text. Store that token in the client's system credential store. Hash the **UTF-8 bytes of the token text**, without a newline, using SHA-256. Only the 64 lowercase hexadecimal digest characters belong in the server JSON. Restrict file access to the service account. Never reuse a Web password or an Agent token. Replace the placeholder and select a future RFC 3339 expiry.

```json
{
  "clients": [
    {
      "id": "netterm-east",
      "token_sha256": "<replace with the lowercase SHA-256 hex digest of the token text>",
      "scopes": ["inventory.read", "credentials.metadata.read"],
      "expires_at": "2030-01-01T00:00:00Z"
    }
  ]
}
```

At least one client is required. IDs are 1–128 ASCII letters, digits, dots, hyphens or underscores. IDs and digests must be unique. Scopes must be nonempty, distinct and drawn from the two shown above. An unreadable or invalid configuration stops startup. Replace the file and restart to rotate or revoke access. Expiration is checked on every call.

```sh
rauto serve --bind 127.0.0.1 --port 3000 --integration-grpc-config /etc/rauto/integration.json
# Alternatively, with the UI; the variable holds a file path
RAUTO_INTEGRATION_GRPC_CONFIG=/etc/rauto/integration.json rauto web --bind 127.0.0.1 --port 3000
```

Build with `cli,server` or `web`, respectively. HTTP/1.1 and HTTP/2 gRPC share a port. Use plaintext direct connections only on trusted loopback. For remote access, use a TLS gateway supporting HTTP/2 to the backend and gRPC trailers. Restrict direct access to the backend and disable header logging. Web cookies, `x-api-key` and Agent tokens do not grant integration access.

Embedded services require `server`. The existing `rauto::serve(listener, password, shutdown)` stays off for gRPC regardless of CLI environment variables. To opt in:

```rust
let mut options = rauto::ServeOptions::default();
options.integration_grpc = Some(rauto::IntegrationGrpcConfig::from_file(config_path)?);
rauto::serve_with_options(listener, password, options, shutdown).await?;
```

## Client contract

The server limits each RPC to 30 seconds of processing time. Clients can set a shorter `grpc-timeout`, for example `500m` for 500 milliseconds. An expired deadline returns `DEADLINE_EXCEEDED`. Malformed or duplicate timeout headers return `INVALID_ARGUMENT`.

When saving or importing a connection, leave the SSH port blank or specify a value from 1 to 65535. Previews skip connections without a host or port. An existing zero port is still treated as corrupt data. Correct that connection before retrying the preview.

Send one `authorization: Bearer <token>` in the initial metadata of each empty unary request. The server derives the client ID from the digest match. Examples below use protobuf field names. Other fields retain protobuf defaults.

| Method | Required scopes | Result |
| --- | --- | --- |
| `GetAgentInfo` | `inventory.read` | Name, version, granted capabilities, `managed=false`; no global statistics |
| `ListConnections` | `inventory.read` | Enabled SSH endpoints with both host and port. Binding fields stay empty without metadata permission |
| `ListCredentials` | Both | Only credentials referenced by those endpoints, once per ID, with the five fields below |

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

Match `credential_id` to `id` to prefill `ops` for both core devices. For `lab-c`, use a default username or prompt. Authentication types are `password`, `private_key`, `private_key_file` and `agent`. `has_auth_secret` only reflects a nonempty server-side reference. No keyring access, passwords, private keys, file paths, Enable settings or connection variables are involved. Users must separately choose and confirm local authentication.

Writes can occur between calls. Discard previews with missing, duplicate or extra credentials. Neither service nor connection names are stable IDs. Requests and responses are each limited to 4 MiB; oversized lists fail with `RESOURCE_EXHAUSTED` rather than truncating. Missing, invalid and expired tokens yield `UNAUTHENTICATED`, insufficient scopes yield `PERMISSION_DENIED`, and all other Agent methods yield `UNIMPLEMENTED`. Corrupt data, dangling bindings and storage errors fail the entire read. Use `x-rauto-error-code` and `x-rauto-trace-id` from error metadata for support. Do not log tokens or switch authentication modes automatically.
