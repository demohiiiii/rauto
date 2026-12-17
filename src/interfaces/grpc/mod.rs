mod auth;
mod mapping;

pub use auth::{IntegrationGrpcConfig, IntegrationGrpcConfigError};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, Version, header},
    response::Response,
    routing::post,
};
use netfact_protocol::agent::v1::{
    AgentInfoRequest, ListConnectionsRequest, ListCredentialsRequest,
};
use prost::Message;
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};
use tonic::{Code, Status, server::Grpc};
use tonic_prost::ProstCodec;

const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RPC_DURATION: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
enum Method {
    GetAgentInfo,
    ListConnections,
    ListCredentials,
    Unsupported,
}

pub(crate) fn routes(config: IntegrationGrpcConfig) -> Router {
    Router::new()
        .route(
            "/netfact.agent.v1.AgentTaskService/{*method}",
            post(dispatch),
        )
        .with_state(Arc::new(config))
}

async fn dispatch(
    State(config): State<Arc<IntegrationGrpcConfig>>,
    mut request: Request,
) -> Response {
    let start = Instant::now();
    let method = match request.uri().path() {
        "/netfact.agent.v1.AgentTaskService/GetAgentInfo" => Method::GetAgentInfo,
        "/netfact.agent.v1.AgentTaskService/ListConnections" => Method::ListConnections,
        "/netfact.agent.v1.AgentTaskService/ListCredentials" => Method::ListCredentials,
        _ => Method::Unsupported,
    };
    let principal = config.authenticate(request.headers());
    request.headers_mut().remove(header::AUTHORIZATION);
    let result = match (method, principal) {
        (Method::Unsupported, _) => Err(Code::Unimplemented),
        (_, None) => Err(Code::Unauthenticated),
        (_, Some(caller))
            if !caller.inventory
                || (matches!(method, Method::ListCredentials) && !caller.credentials) =>
        {
            Err(Code::PermissionDenied)
        }
        (_, Some(_)) if request.version() != Version::HTTP_2 || !is_grpc(&request) => {
            Err(Code::InvalidArgument)
        }
        (Method::GetAgentInfo, Some(caller)) => {
            unary::<AgentInfoRequest, _, _>(start, request, || {
                std::future::ready(Ok(mapping::info(caller)))
            })
            .await
        }
        (Method::ListConnections, Some(caller)) => {
            unary::<ListConnectionsRequest, _, _>(start, request, || {
                mapping::connections(caller.credentials)
            })
            .await
        }
        (Method::ListCredentials, Some(_)) => {
            unary::<ListCredentialsRequest, _, _>(start, request, mapping::credentials).await
        }
    };
    let trace_id = crate::infrastructure::runtime::new_id();
    let code = result.as_ref().err().copied().unwrap_or(Code::Ok);
    tracing::info!(?method, client_id = principal.map_or("anonymous", |caller| caller.id.as_str()), status = ?code,
        elapsed_ms = start.elapsed().as_millis(), %trace_id, "integration gRPC");
    result.unwrap_or_else(|code| failure(code, &trace_id))
}

fn grpc_timeout(headers: &HeaderMap) -> Result<Duration, Code> {
    let mut values = headers.get_all("grpc-timeout").iter();
    let Some(value) = values.next() else {
        return Ok(MAX_RPC_DURATION);
    };
    let text = value.to_str().map_err(|_| Code::InvalidArgument)?;
    if values.next().is_some() || !(2..=9).contains(&text.len()) {
        return Err(Code::InvalidArgument);
    }
    let (digits, unit) = text.split_at(text.len() - 1);
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Code::InvalidArgument);
    }
    let number = digits.parse::<u64>().map_err(|_| Code::InvalidArgument)?;
    let requested = match unit {
        "H" => Duration::from_secs(number * 3600),
        "M" => Duration::from_secs(number * 60),
        "S" => Duration::from_secs(number),
        "m" => Duration::from_millis(number),
        "u" => Duration::from_micros(number),
        "n" => Duration::from_nanos(number),
        _ => return Err(Code::InvalidArgument),
    };
    Ok(requested.min(MAX_RPC_DURATION))
}

fn is_grpc(request: &Request) -> bool {
    request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            matches!(
                value.split(';').next(),
                Some("application/grpc" | "application/grpc+proto")
            )
        })
}

async fn unary<Input, Output, Call>(
    start: Instant,
    request: Request,
    handler: impl Fn() -> Call + Send,
) -> Result<Response, Code>
where
    Input: Message + Default + 'static,
    Output: Message + 'static,
    Call: Future<Output = Result<Output, Status>> + Send,
{
    let deadline = start + grpc_timeout(request.headers())?;
    if Instant::now() >= deadline {
        return Err(Code::DeadlineExceeded);
    }
    let service = tower::service_fn(move |message: tonic::Request<Input>| {
        let call = handler();
        async move {
            if message.metadata().contains_key("authorization") {
                return Err(Status::unauthenticated("Unexpected authorization trailer"));
            }
            call.await.map(tonic::Response::new)
        }
    });
    let response = timeout_at(
        deadline,
        Grpc::new(ProstCodec::<Output, Input>::default())
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES)
            .unary(service, request),
    )
    .await
    .map_err(|_| Code::DeadlineExceeded)?;
    if Instant::now() >= deadline {
        return Err(Code::DeadlineExceeded);
    }
    if let Some(status) = response.extensions().get::<Status>() {
        return Err(match status.code() {
            Code::OutOfRange => Code::ResourceExhausted,
            code => code,
        });
    }
    Ok(response.map(axum::body::Body::new))
}

fn failure(code: Code, trace_id: &str) -> Response {
    let (mut status, category) = match code {
        Code::Unauthenticated => (
            Status::unauthenticated("Integration token required"),
            "unauthenticated",
        ),
        Code::PermissionDenied => (
            Status::permission_denied("Insufficient permissions"),
            "forbidden",
        ),
        Code::Unimplemented => (
            Status::unimplemented("Method not available"),
            "unimplemented",
        ),
        Code::ResourceExhausted => (
            Status::resource_exhausted("Message exceeds 4 MiB"),
            "message_too_large",
        ),
        Code::Unavailable => (Status::unavailable("Inventory unavailable"), "unavailable"),
        Code::DataLoss => (
            Status::data_loss("Invalid inventory data"),
            "invalid_inventory",
        ),
        Code::Internal => (Status::internal("Cannot complete request"), "internal"),
        Code::DeadlineExceeded => (
            Status::deadline_exceeded("Request timed out"),
            "deadline_exceeded",
        ),
        Code::Cancelled => (Status::cancelled("Request cancelled"), "cancelled"),
        Code::InvalidArgument => (
            Status::invalid_argument("Invalid gRPC request"),
            "invalid_request",
        ),
        _ => (Status::new(code, "Cannot complete request"), "rpc_failed"),
    };
    status.metadata_mut().insert(
        "x-rauto-error-code",
        tonic::metadata::MetadataValue::from_static(category),
    );
    status.metadata_mut().insert(
        "x-rauto-trace-id",
        trace_id.parse().expect("hexadecimal trace ID"),
    );
    status.into_http()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grpc_timeout_validates_units_and_caps_the_request() {
        let mut headers = HeaderMap::new();
        assert_eq!(grpc_timeout(&headers), Ok(MAX_RPC_DURATION));
        for (text, expected) in [
            ("99999999H", MAX_RPC_DURATION),
            ("1M", MAX_RPC_DURATION),
            ("2S", Duration::from_secs(2)),
            ("15m", Duration::from_millis(15)),
            ("3u", Duration::from_micros(3)),
            ("00000001n", Duration::from_nanos(1)),
            ("0n", Duration::ZERO),
        ] {
            headers.insert("grpc-timeout", text.parse().unwrap());
            assert_eq!(grpc_timeout(&headers), Ok(expected));
        }
        for text in ["", "S", "+1S", "-1S", "123456789n", "1s", "1.5S", "1m,2m"] {
            headers.insert("grpc-timeout", text.parse().unwrap());
            assert_eq!(grpc_timeout(&headers), Err(Code::InvalidArgument));
        }
        headers.insert("grpc-timeout", "1S".parse().unwrap());
        headers.append("grpc-timeout", "2S".parse().unwrap());
        assert_eq!(grpc_timeout(&headers), Err(Code::InvalidArgument));
    }

    #[tokio::test]
    async fn unary_deadline_drops_an_unfinished_call() {
        let request = axum::http::Request::builder()
            .header("grpc-timeout", "20m")
            .body(axum::body::Body::from(vec![0; 5]))
            .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let call =
            unary::<AgentInfoRequest, AgentInfoRequest, _>(Instant::now(), request, move || {
                let sender = sender.clone();
                async move {
                    sender.send(()).unwrap();
                    sender.closed().await;
                    Ok(AgentInfoRequest {})
                }
            });
        let result = tokio::time::timeout(Duration::from_secs(2), call)
            .await
            .unwrap();
        assert_eq!(result.unwrap_err(), Code::DeadlineExceeded);
        assert_eq!(receiver.try_recv(), Ok(()));
        assert!(receiver.is_closed());
    }
}
