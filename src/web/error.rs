pub use crate::application::error::ApiError;
use crate::application::error::ErrorKind;
use crate::web::models::ApiResponse;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match self.kind {
            ErrorKind::InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request"),
            ErrorKind::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            ErrorKind::Shared(reason) => (reason.http_status(), reason.code()),
            ErrorKind::PreconditionFailed => {
                (StatusCode::PRECONDITION_FAILED, "credential_changed")
            }
            ErrorKind::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ErrorKind::Conflict => (StatusCode::CONFLICT, "conflict"),
            ErrorKind::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable"),
            ErrorKind::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
        };
        (status, Json(ApiResponse::failure(code, self.message))).into_response()
    }
}

impl crate::application::shared_sessions::SharedError {
    pub(crate) fn http_status(self) -> StatusCode {
        if matches!(self, Self::Forbidden) {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::CONFLICT
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::json;

    #[tokio::test]
    async fn api_error_uses_the_unified_response_envelope() {
        let response = ApiError::bad_request("invalid command").into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("read error response");
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).expect("deserialize error response");

        assert_eq!(value["success"], json!(false));
        assert_eq!(value["error"]["code"], json!("invalid_request"));
        assert_eq!(value["error"]["message"], json!("invalid command"));
        assert!(value["result_summary"].is_null());
        assert!(value["data"].is_null());
    }

    #[tokio::test]
    async fn status_codes_map_to_stable_error_codes() {
        for (kind, status, expected) in [
            (
                ErrorKind::Unauthorized,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
            ),
            (ErrorKind::NotFound, StatusCode::NOT_FOUND, "not_found"),
            (ErrorKind::Conflict, StatusCode::CONFLICT, "conflict"),
            (
                ErrorKind::Unavailable,
                StatusCode::SERVICE_UNAVAILABLE,
                "service_unavailable",
            ),
            (
                ErrorKind::Internal,
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
            ),
        ] {
            let response = ApiError {
                kind,
                message: "failure".to_string(),
            }
            .into_response();
            assert_eq!(response.status(), status);
            let bytes = to_bytes(response.into_body(), 64 * 1024)
                .await
                .expect("read error response");
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).expect("deserialize error response");
            assert_eq!(value["error"]["code"], json!(expected));
        }
    }
}
