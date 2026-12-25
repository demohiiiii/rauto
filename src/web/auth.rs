use crate::application::inventory_sync::InventoryAccess;
use crate::web::error::ApiError;
#[cfg(feature = "agent")]
use crate::web::state::AppState;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::{
    Extension, Json,
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::Rng;
use rand::rand_core::UnwrapErr;
use rand::rngs::SysRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

const WEB_SESSION_COOKIE: &str = "rauto_web_session";
const WEB_SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Debug)]
pub struct WebAuth {
    password_digest: [u8; 32],
    sessions: Mutex<HashMap<String, WebSession>>,
}

#[derive(Debug)]
struct WebSession {
    expires: Instant,
    inventory_access: InventoryAccess,
    lifetime: tokio::sync::watch::Sender<()>,
}

#[derive(Clone)]
pub(crate) struct SessionLifetime {
    expires: Instant,
    revoked: tokio::sync::watch::Receiver<()>,
}

impl SessionLifetime {
    pub(crate) async fn ended(mut self) {
        tokio::select! {
            _ = self.revoked.changed() => (),
            _ = tokio::time::sleep_until(self.expires.into()) => (),
        }
    }
}

impl WebAuth {
    pub fn new(password: &str) -> Self {
        Self {
            password_digest: Sha256::digest(password.as_bytes()).into(),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn verify_password(&self, password: &str) -> bool {
        let candidate: [u8; 32] = Sha256::digest(password.as_bytes()).into();
        bool::from(self.password_digest.ct_eq(&candidate))
    }

    fn create_session(&self) -> String {
        let mut bytes = [0_u8; 32];
        UnwrapErr(SysRng).fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let mut sessions = self.sessions();
        remove_expired_sessions(&mut sessions);
        sessions.insert(
            token.clone(),
            WebSession {
                expires: Instant::now() + WEB_SESSION_TTL,
                inventory_access: InventoryAccess::WebManager,
                lifetime: tokio::sync::watch::Sender::new(()),
            },
        );
        token
    }

    fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        self.session(headers).is_some()
    }

    fn session(&self, headers: &HeaderMap) -> Option<(InventoryAccess, SessionLifetime)> {
        let token = session_cookie(headers)?;
        let mut sessions = self.sessions();
        remove_expired_sessions(&mut sessions);
        let session = sessions.get(token)?;
        Some((
            session.inventory_access,
            SessionLifetime {
                expires: session.expires,
                revoked: session.lifetime.subscribe(),
            },
        ))
    }

    #[cfg(test)]
    pub(crate) fn restrict_inventory(&self, token: &str) {
        let mut sessions = self.sessions();
        let session = sessions.get_mut(token).unwrap();
        session.inventory_access = InventoryAccess::InventoryOnly;
        session.lifetime.send_replace(());
    }

    fn revoke_session(&self, headers: &HeaderMap) {
        if let Some(token) = session_cookie(headers) {
            self.sessions().remove(token);
        }
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, WebSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Debug, Deserialize)]
pub struct WebLoginRequest {
    password: String,
}

#[derive(Debug, Serialize)]
pub struct WebAuthStatusResponse {
    mode: &'static str,
    authenticated: bool,
}

pub async fn web_auth_status(
    Extension(auth): Extension<Arc<WebAuth>>,
    headers: HeaderMap,
) -> Json<WebAuthStatusResponse> {
    Json(WebAuthStatusResponse {
        mode: "web",
        authenticated: auth.is_authenticated(&headers),
    })
}

#[cfg(feature = "agent")]
pub async fn agent_auth_status() -> Json<WebAuthStatusResponse> {
    Json(WebAuthStatusResponse {
        mode: "agent",
        authenticated: true,
    })
}

pub async fn web_login(
    Extension(auth): Extension<Arc<WebAuth>>,
    Json(request): Json<WebLoginRequest>,
) -> Result<Response, ApiError> {
    if request.password.is_empty() || !auth.verify_password(&request.password) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        return Err(unauthorized("Invalid Web password"));
    }

    let token = auth.create_session();
    let mut response = Json(WebAuthStatusResponse {
        mode: "web",
        authenticated: true,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "{WEB_SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict"
        ))
        .map_err(|error| ApiError::from(anyhow::anyhow!(error)))?,
    );
    Ok(response)
}

pub async fn web_logout(
    Extension(auth): Extension<Arc<WebAuth>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth.revoke_session(&headers);

    let mut response = Json(WebAuthStatusResponse {
        mode: "web",
        authenticated: false,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static(
            "rauto_web_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        ),
    );
    Ok(response)
}

pub(super) async fn require_web_manager(
    Extension(access): Extension<InventoryAccess>,
    request: Request,
    next: Next,
) -> Response {
    if access != InventoryAccess::WebManager {
        return (
            axum::http::StatusCode::FORBIDDEN,
            Json(crate::web::models::ApiResponse::failure(
                "forbidden",
                "Web management access required",
            )),
        )
            .into_response();
    }
    next.run(request).await
}

pub async fn web_auth_middleware(
    State(auth): State<Arc<WebAuth>>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some((access, lifetime)) = auth.session(request.headers()) {
        request.extensions_mut().insert(access);
        request.extensions_mut().insert(lifetime);
        if let Some(token) = session_cookie(request.headers()) {
            let subject = WebSubject(Sha256::digest(token.as_bytes()).into());
            request.extensions_mut().insert(subject);
        }
        return next.run(request).await;
    }
    if request.uri().path().starts_with("/api/integrations/v1/") {
        return crate::web::handlers::integrations::unauthorized(request.uri().path());
    }
    unauthorized("Unauthorized: Web login required").into_response()
}

#[derive(Clone)]
pub(crate) struct WebSubject(pub [u8; 32]);

#[cfg(feature = "agent")]
pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(expected_token) = state
        .api_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    else {
        return next.run(request).await;
    };

    let auth_header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let bearer_token = auth_header
        .strip_prefix("Bearer ")
        .map(str::trim)
        .unwrap_or_default();
    let api_key = request
        .headers()
        .get("X-API-Key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or_default();

    if secure_token_eq(bearer_token, expected_token) || secure_token_eq(api_key, expected_token) {
        return next.run(request).await;
    }
    unauthorized("Unauthorized: invalid or missing API token").into_response()
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())?
        .split(';')
        .map(str::trim)
        .find_map(|cookie| cookie.strip_prefix(&format!("{WEB_SESSION_COOKIE}=")))
        .filter(|value| !value.is_empty())
}

fn remove_expired_sessions(sessions: &mut HashMap<String, WebSession>) {
    let now = Instant::now();
    sessions.retain(|_, session| session.expires > now);
}

#[cfg(any(feature = "agent", test))]
fn secure_token_eq(candidate: &str, expected: &str) -> bool {
    candidate.len() == expected.len() && bool::from(candidate.as_bytes().ct_eq(expected.as_bytes()))
}

fn unauthorized(message: &str) -> ApiError {
    ApiError {
        kind: crate::application::error::ErrorKind::Unauthorized,
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_session_requires_password_and_can_be_revoked() {
        let auth = WebAuth::new("correct-password");
        assert!(!auth.verify_password("wrong-password"));
        assert!(auth.verify_password("correct-password"));

        let token = auth.create_session();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("other=1; {WEB_SESSION_COOKIE}={token}"))
                .expect("valid cookie"),
        );
        assert!(auth.is_authenticated(&headers));
        auth.revoke_session(&headers);
        assert!(!auth.is_authenticated(&headers));
    }

    #[test]
    fn api_tokens_use_exact_constant_time_comparison() {
        assert!(secure_token_eq("secret", "secret"));
        assert!(!secure_token_eq("Secret", "secret"));
        assert!(!secure_token_eq("secret-extra", "secret"));
    }
}
