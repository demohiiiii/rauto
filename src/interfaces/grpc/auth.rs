use axum::http::{HeaderMap, header::AUTHORIZATION};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;
use subtle::ConstantTimeEq;

pub struct IntegrationGrpcConfig {
    clients: Vec<Client>,
}

struct Client {
    principal: Principal,
    digest: [u8; 32],
    expires_at: DateTime<Utc>,
}

pub(super) struct Principal {
    pub id: String,
    pub inventory: bool,
    pub credentials: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    clients: Vec<ClientConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientConfig {
    id: String,
    token_sha256: String,
    scopes: Vec<String>,
    expires_at: String,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IntegrationGrpcConfigError {
    #[error("integration-grpc-config: cannot read file")]
    Read,
    #[error("integration-grpc-config: invalid JSON or schema")]
    Invalid,
    #[error("integration-grpc-config: empty clients")]
    Empty,
    #[error("integration-grpc-config: invalid or duplicate client id")]
    ClientId,
    #[error("integration-grpc-config: invalid or duplicate token_sha256")]
    Digest,
    #[error("integration-grpc-config: invalid or duplicate scopes")]
    Scopes,
    #[error("integration-grpc-config: invalid expires_at")]
    Expiry,
}

impl IntegrationGrpcConfig {
    /// Loads and validates a gRPC client configuration file.
    ///
    /// # Errors
    /// Returns an error when the file cannot be read or its JSON configuration is invalid.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, IntegrationGrpcConfigError> {
        let contents = std::fs::read(path).map_err(|_| IntegrationGrpcConfigError::Read)?;
        Self::from_json(&contents)
    }

    /// Parses and validates a gRPC client configuration.
    ///
    /// # Errors
    /// Returns an error when the JSON configuration contains invalid clients, scopes, digests, or expiry values.
    pub fn from_json(contents: &[u8]) -> Result<Self, IntegrationGrpcConfigError> {
        use IntegrationGrpcConfigError as ConfigError;
        let file: ConfigFile =
            serde_json::from_slice(contents).map_err(|_| ConfigError::Invalid)?;
        if file.clients.is_empty() {
            return Err(ConfigError::Empty);
        }
        let mut ids = HashSet::new();
        let mut digests = HashSet::new();
        let mut clients = Vec::with_capacity(file.clients.len());
        for entry in file.clients {
            if !(1..=128).contains(&entry.id.len())
                || !entry
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                || !ids.insert(entry.id.clone())
            {
                return Err(ConfigError::ClientId);
            }
            let mut digest = [0; 32];
            if entry
                .token_sha256
                .bytes()
                .any(|byte| byte.is_ascii_uppercase())
                || hex::decode_to_slice(entry.token_sha256, &mut digest).is_err()
                || digest == <[u8; 32]>::from(Sha256::digest(b""))
                || !digests.insert(digest)
            {
                return Err(ConfigError::Digest);
            }
            let expires_at = DateTime::parse_from_rfc3339(&entry.expires_at)
                .map_err(|_| ConfigError::Expiry)?
                .to_utc();
            let mut principal = Principal {
                id: entry.id,
                inventory: false,
                credentials: false,
            };
            if entry.scopes.is_empty() {
                return Err(ConfigError::Scopes);
            }
            for scope in entry.scopes {
                match scope.as_str() {
                    "inventory.read" if !principal.inventory => principal.inventory = true,
                    "credentials.metadata.read" if !principal.credentials => {
                        principal.credentials = true
                    }
                    _ => return Err(ConfigError::Scopes),
                }
            }
            clients.push(Client {
                principal,
                digest,
                expires_at,
            });
        }
        Ok(Self { clients })
    }

    pub(super) fn authenticate(&self, headers: &HeaderMap) -> Option<&Principal> {
        let mut values = headers.get_all(AUTHORIZATION).iter();
        let token = values.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
        if values.next().is_some()
            || token.is_empty()
            || token
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte == b',')
        {
            return None;
        }
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let mut matched = None;
        for client in &self.clients {
            if bool::from(client.digest.ct_eq(&digest)) {
                matched = Some(client);
            }
        }
        matched
            .filter(|client| client.expires_at > Utc::now())
            .map(|client| &client.principal)
    }
}
