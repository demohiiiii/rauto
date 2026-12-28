use crate::application::task_runs;
use crate::config::command_blacklist;
use crate::infrastructure::backup;
use crate::web::error::ApiError;
use crate::web::models::{
    BackupCreateRequest, BackupCreateResponse, BackupMeta, BackupRestoreRequest,
    BackupRestoreResponse, BlacklistCheckRequest, BlacklistCheckResponse, BlacklistDeleteResponse,
    BlacklistPatternEntry, BlacklistUpsertRequest, BlacklistUpsertResponse, TaskRunDetailResponse,
    TaskRunListItem, TaskRunsQuery,
};
use crate::web::state::AppState;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::fs;
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tokio::io::AsyncReadExt;

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ImportTemplateQuery {
    lang: Option<String>,
}

pub async fn health() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

pub async fn list_task_runs(
    Query(query): Query<TaskRunsQuery>,
) -> Result<Json<Vec<TaskRunListItem>>, ApiError> {
    task_runs::list(query).await.map(Json)
}

pub async fn get_task_run_detail(
    Path(task_id): Path<String>,
) -> Result<Json<TaskRunDetailResponse>, ApiError> {
    task_runs::detail(&task_id).await.map(Json)
}

pub async fn list_backups() -> Result<Json<Vec<BackupMeta>>, ApiError> {
    let files = backup::list_backups()?;
    let rows = files
        .into_iter()
        .map(|path| {
            let meta = fs::metadata(&path).ok();
            let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified_ms = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            BackupMeta {
                path: name.clone(),
                name,
                size_bytes,
                modified_ms,
            }
        })
        .collect();
    Ok(Json(rows))
}

pub async fn create_backup(
    Json(req): Json<BackupCreateRequest>,
) -> Result<Json<BackupCreateResponse>, ApiError> {
    if req
        .output
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err(ApiError::bad_request(
            "custom backup output paths are not supported by the Web API",
        ));
    }
    let saved = backup::create_backup(None)
        .await
        .map_err(|_| ApiError::internal("Unable to create backup"))?;
    let name = saved
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| ApiError::bad_request("generated backup name is invalid"))?;
    Ok(Json(BackupCreateResponse {
        path: name.to_string(),
    }))
}

pub async fn list_blacklist_patterns() -> Result<Json<Vec<BlacklistPatternEntry>>, ApiError> {
    let items = command_blacklist::list_patterns()
        .await
        .map_err(ApiError::from)?
        .into_iter()
        .map(|pattern| BlacklistPatternEntry { pattern })
        .collect::<Vec<_>>();
    Ok(Json(items))
}

pub async fn add_blacklist_pattern(
    Json(req): Json<BlacklistUpsertRequest>,
) -> Result<Json<BlacklistUpsertResponse>, ApiError> {
    let (added, path) = command_blacklist::add_pattern(&req.pattern)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(BlacklistUpsertResponse {
        pattern: req.pattern.trim().to_string(),
        added,
        path: path.to_string_lossy().to_string(),
    }))
}

pub async fn delete_blacklist_pattern(
    Path(pattern): Path<String>,
) -> Result<Json<BlacklistDeleteResponse>, ApiError> {
    let deleted = command_blacklist::delete_pattern(&pattern)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(BlacklistDeleteResponse { pattern, deleted }))
}

pub async fn check_blacklist_command(
    Json(req): Json<BlacklistCheckRequest>,
) -> Result<Json<BlacklistCheckResponse>, ApiError> {
    let blocked = command_blacklist::find_blocked_command(&req.command)
        .await
        .map_err(ApiError::command_policy)?;
    Ok(Json(BlacklistCheckResponse {
        command: req.command.trim().to_string(),
        blocked: blocked.is_some(),
        pattern: blocked.map(|item| item.pattern),
    }))
}

pub async fn restore_backup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BackupRestoreRequest>,
) -> Result<Json<BackupRestoreResponse>, ApiError> {
    let archive_name = req.archive.trim();
    let archive = backup::backup_path_by_name(archive_name)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    tokio::task::spawn_blocking(move || backup::restore_backup(&archive, req.replace, None))
        .await
        .map_err(|_| ApiError::internal("Unable to restore backup"))?
        .map_err(|error| {
            if let Some(reason) = error.downcast_ref::<backup::OfflineRestoreRequired>() {
                ApiError::conflict(reason.to_string())
            } else {
                ApiError::internal("Unable to restore backup")
            }
        })?;
    crate::config::paths::ensure_default_layout().map_err(ApiError::from)?;
    state.inventory_changed();
    Ok(Json(BackupRestoreResponse {
        restored: true,
        archive: archive_name.to_string(),
        replace: req.replace,
    }))
}

pub async fn download_backup(Path(name): Path<String>) -> Result<Response, ApiError> {
    let path = backup::backup_path_by_name(&name)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| ApiError::internal("Unable to open backup"))?;
    let length = file
        .metadata()
        .await
        .map_err(|_| ApiError::internal("Unable to read backup metadata"))?
        .len();
    let chunks = futures_util::stream::try_unfold(file.take(length), |mut reader| async move {
        if reader.limit() == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        let mut chunk = vec![0; reader.limit().min(64 * 1024) as usize];
        reader.read_exact(&mut chunk).await?;
        Ok(Some((chunk, reader)))
    });
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("backup.tar.gz");
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/gzip"),
    );
    let disposition = format!("attachment; filename=\"{}\"", filename);
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(ApiError::from)?,
    );
    Ok((headers, Body::from_stream(chunks)).into_response())
}

pub async fn download_connection_import_template(
    Query(query): Query<ImportTemplateQuery>,
) -> Result<Response, ApiError> {
    let is_zh = query.lang.as_deref().map(str::trim).is_some_and(|value| {
        value.eq_ignore_ascii_case("zh") || value.eq_ignore_ascii_case("zh-cn")
    });
    let filename = if is_zh {
        "rauto-connection-import-template-zh.csv"
    } else {
        "rauto-connection-import-template-en.csv"
    };
    let content = if is_zh {
        "\u{feff}连接名,主机地址,设备凭证,端口,连接超时秒,设备型号,序列号,软件版本,SSH安全级别,Linux Shell,设备模板\n"
    } else {
        "name,host,credential,port,connect_timeout_secs,device_model,serial_number,software_version,ssh_security,linux_shell_flavor,output_encoding,device_profile\n"
    };
    csv_download_response(filename, content)
}

pub async fn download_credential_import_template(
    Query(query): Query<ImportTemplateQuery>,
) -> Result<Response, ApiError> {
    let is_zh = query.lang.as_deref().map(str::trim).is_some_and(|value| {
        value.eq_ignore_ascii_case("zh") || value.eq_ignore_ascii_case("zh-cn")
    });
    let filename = if is_zh {
        "rauto-credential-import-template-zh.csv"
    } else {
        "rauto-credential-import-template-en.csv"
    };
    let content = if is_zh {
        "\u{feff}凭证名称,登录用户名,认证类型,登录密钥,私钥内容,私钥口令,Enable密钥,启用Enable\n"
    } else {
        "name,login_username,auth_type,login_secret,private_key,passphrase,enable_secret,enable_enabled\n"
    };
    csv_download_response(filename, content)
}

fn csv_download_response(filename: &str, content: &str) -> Result<Response, ApiError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    let disposition = format!("attachment; filename=\"{}\"", filename);
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(ApiError::from)?,
    );
    Ok((headers, content.as_bytes().to_vec()).into_response())
}

#[cfg(test)]
mod tests {
    use super::create_backup;
    use crate::web::models::BackupCreateRequest;
    use axum::Json;

    #[tokio::test]
    async fn web_backup_creation_rejects_custom_output_paths() {
        let error = create_backup(Json(BackupCreateRequest {
            output: Some("/tmp/rauto-owned.tar.gz".to_string()),
        }))
        .await
        .expect_err("custom host output path should be rejected");

        assert_eq!(
            error.kind,
            crate::application::error::ErrorKind::InvalidRequest
        );
    }
}
