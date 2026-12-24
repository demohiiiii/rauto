use crate::application::inventory_sync::{self, SyncError};
use crate::config::device_credential_import;
use crate::config::device_credential_store::{
    self, CredentialError, DeviceCredentialInput, DeviceCredentialMeta,
};
use crate::web::error::ApiError;
use crate::web::models::{DeviceCredentialResponse, UpsertDeviceCredentialRequest};
use axum::Json;
use axum::extract::{Multipart, Path};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

fn expected_revision(headers: &HeaderMap) -> Result<Option<i64>, ApiError> {
    let mut values = headers.get_all(header::IF_MATCH).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let revision = value
        .to_str()
        .ok()
        .and_then(|tag| tag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| {
            !digits.starts_with('0') && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|digits| digits.parse().ok());
    match (revision, values.next()) {
        (Some(revision), None) => Ok(Some(revision)),
        _ => Err(ApiError::bad_request(
            "Expected one quoted credential revision in If-Match",
        )),
    }
}

fn write_error(error: anyhow::Error, expected: Option<i64>) -> ApiError {
    if expected.is_some()
        && matches!(
            error.downcast_ref::<CredentialError>(),
            Some(CredentialError::Changed | CredentialError::Missing(_))
        )
    {
        return ApiError {
            kind: crate::application::error::ErrorKind::PreconditionFailed,
            message: CredentialError::Changed.to_string(),
        };
    }
    ApiError::credential(error)
}

pub(super) fn credential_response(
    credential: DeviceCredentialMeta,
    referencing_connections: Vec<String>,
) -> DeviceCredentialResponse {
    DeviceCredentialResponse {
        id: credential.id,
        name: credential.name,
        username: credential.username,
        auth_type: credential.auth_type,
        has_auth_secret: credential.has_auth_secret,
        has_password: credential.has_password,
        private_key_path: credential.private_key_path,
        has_passphrase: credential.has_passphrase,
        has_enable_password: credential.has_enable_password,
        enable_enabled: credential.enable_enabled,
        connection_count: credential.connection_count,
        referencing_connections,
    }
}

fn metadata_list(credentials: Vec<DeviceCredentialMeta>) -> Json<Vec<DeviceCredentialResponse>> {
    Json(
        credentials
            .into_iter()
            .map(|credential| credential_response(credential, Vec::new()))
            .collect(),
    )
}

pub async fn credential_catalog(headers: HeaderMap) -> Result<Response, ApiError> {
    let mut revisions = headers
        .get_all("x-rauto-expected-credential-catalog-revision")
        .iter();
    let expected = match revisions.next() {
        None => None,
        Some(value) => match value
            .to_str()
            .ok()
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u64>().ok())
        {
            Some(revision) if revisions.next().is_none() => Some(revision),
            _ => return Err(ApiError::bad_request("Invalid credential catalog revision")),
        },
    };
    let snapshot = match inventory_sync::credential_catalog(expected).await {
        Ok(snapshot) => snapshot,
        Err(SyncError::SnapshotChanged) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(crate::web::models::ApiResponse::failure(
                    "snapshot_changed",
                    "Credential catalog changed; refresh and retry",
                )),
            )
                .into_response());
        }
        Err(_) => return Err(ApiError::internal("Unable to read credential catalog")),
    };
    let (Ok(instance), Ok(epoch)) = (
        HeaderValue::from_str(&snapshot.instance_id),
        HeaderValue::from_str(&snapshot.catalog_epoch),
    ) else {
        return Err(ApiError::internal("Invalid credential catalog identity"));
    };
    let mut headers = HeaderMap::new();
    headers.insert("x-rauto-instance-id", instance);
    headers.insert("x-rauto-catalog-epoch", epoch);
    headers.insert(
        "x-rauto-credential-catalog-revision",
        HeaderValue::from(snapshot.revision),
    );
    Ok((headers, metadata_list(snapshot.items)).into_response())
}

#[cfg(any(feature = "agent", test))]
pub async fn list_credentials() -> Result<Json<Vec<DeviceCredentialResponse>>, ApiError> {
    let credentials = device_credential_store::list_credentials()
        .await
        .map_err(ApiError::credential)?;
    Ok(metadata_list(credentials))
}

pub async fn create_credential(
    Json(request): Json<UpsertDeviceCredentialRequest>,
) -> Result<Json<DeviceCredentialResponse>, ApiError> {
    let record = device_credential_store::create(&credential_input(request)?)
        .await
        .map_err(ApiError::credential)?;
    Ok(Json(credential_response(record.meta, record.references)))
}

pub async fn get_credential(
    Path(id): Path<String>,
) -> Result<(HeaderMap, Json<DeviceCredentialResponse>), ApiError> {
    let record = device_credential_store::credential_detail(&id)
        .await
        .map_err(ApiError::credential)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{}\"", record.revision))?,
    );
    Ok((
        headers,
        Json(credential_response(record.meta, record.references)),
    ))
}

pub async fn update_credential(
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<UpsertDeviceCredentialRequest>,
) -> Result<Json<DeviceCredentialResponse>, ApiError> {
    let expected = expected_revision(&headers)?;
    let record = device_credential_store::update(&id, expected, &credential_input(request)?)
        .await
        .map_err(|error| write_error(error, expected))?;
    Ok(Json(credential_response(record.meta, record.references)))
}

pub async fn delete_credential(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let expected = expected_revision(&headers)?;
    let deleted = device_credential_store::delete(&id, expected)
        .await
        .map_err(|error| write_error(error, expected))?;
    Ok(Json(json!({ "deleted": deleted })))
}

pub async fn import_credentials(
    mut multipart: Multipart,
) -> Result<Json<device_credential_import::DeviceCredentialImportReport>, ApiError> {
    let mut file_name = None;
    let mut file_bytes = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("failed to read upload field: {}", error)))?
    {
        if field.name() != Some("file") {
            continue;
        }
        file_name = field.file_name().map(ToOwned::to_owned);
        file_bytes = Some(field.bytes().await.map_err(|error| {
            ApiError::bad_request(format!("failed to read upload file: {}", error))
        })?);
        break;
    }

    let file_name = file_name
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("upload file name is required"))?;
    let file_bytes = file_bytes.ok_or_else(|| ApiError::bad_request("upload file is required"))?;
    let report =
        device_credential_import::import_credentials_from_web_bytes(&file_name, &file_bytes)
            .await
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(Json(report))
}

fn credential_input(
    request: UpsertDeviceCredentialRequest,
) -> Result<DeviceCredentialInput, ApiError> {
    let private_key_path = request
        .private_key_path
        .as_deref()
        .map(crate::infrastructure::path_policy::resolve_private_key_file)
        .transpose()?
        .map(|path| path.to_string_lossy().to_string());
    Ok(DeviceCredentialInput {
        name: request.name,
        username: request.username,
        auth_type: request.auth_type,
        password: request.password,
        private_key: request.private_key,
        private_key_path,
        passphrase: request.passphrase,
        enable_password: request.enable_password,
        enable_enabled: request.enable_enabled,
    })
}
