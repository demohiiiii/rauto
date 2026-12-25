use super::{CREDENTIAL_EXPORT, CREDENTIALS, Client, EXTENDED_CAPS, credentials, db, revisions};
use crate::domain::credential::{DeviceAuthType, DeviceCredentialInput};
use crate::web::server::{AppState, WebAuth, web_routes};
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek},
    sync::Arc,
};
use tower::ServiceExt;

async fn enabled() -> (Client, Arc<WebAuth>) {
    let state = AppState::for_web(Default::default(), Default::default(), true);
    let auth = Arc::new(WebAuth::new("test-password"));
    let client = Client::login_to(web_routes(state, auth.clone())).await;
    (client, auth)
}

async fn export(client: &Client, request: Value, expected: StatusCode) -> Value {
    let response = client
        .call("POST", CREDENTIAL_EXPORT, request, expected)
        .await;
    if !expected.is_success() {
        assert_eq!(response.as_object().unwrap().len(), 3);
        assert!(response["trace_id"].as_str().unwrap().starts_with("trace_"));
        assert!(!response.to_string().contains("redact-"));
    }
    response
}

#[tokio::test]
async fn exports_only_selected_credentials_or_all_including_unbound() -> anyhow::Result<()> {
    let Some(mut logs) = super::super::isolated_audit_log()? else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let path = root.path().join("rauto.db");
    let _guard = db::override_test_db_path(path.clone());
    db::init().await?;
    let (client, _) = enabled().await;
    let caps = client.get(EXTENDED_CAPS).await;
    assert_eq!(
        caps["capabilities"],
        json!([
            "inventory.read",
            "credentials.metadata.read",
            "credentials.secrets.read"
        ])
    );
    assert_eq!(
        client.get(super::CAPABILITIES).await["capabilities"],
        json!(["inventory.read"])
    );
    let all = json!({"credential_ids":[]});
    assert_eq!(
        export(&client, all.clone(), StatusCode::OK).await["items"],
        json!([])
    );
    let base = DeviceCredentialInput {
        username: "redact-login".into(),
        ..Default::default()
    };
    let password = credentials::create(&DeviceCredentialInput {
        name: "password-ops".into(),
        password: Some("redact-password".into()),
        enable_enabled: true,
        enable_password: Some("redact-enable".into()),
        ..base.clone()
    })
    .await?;
    let inline = credentials::create(&DeviceCredentialInput {
        name: "inline".into(),
        auth_type: DeviceAuthType::PrivateKey,
        private_key: Some("redact-key\nsecond line\n".into()),
        passphrase: Some("redact-passphrase".into()),
        ..base.clone()
    })
    .await?;
    credentials::create(&DeviceCredentialInput {
        name: "file".into(),
        auth_type: DeviceAuthType::PrivateKeyFile,
        private_key_path: Some("/nonexistent/redact-path".into()),
        passphrase: Some("redact-file-phrase".into()),
        ..base.clone()
    })
    .await?;
    credentials::create(&DeviceCredentialInput {
        name: "agent".into(),
        auth_type: DeviceAuthType::Agent,
        ..base
    })
    .await?;
    let revision = revisions().await?.1;
    let result = export(&client, all, StatusCode::OK).await;
    assert_eq!(result["instance_id"], caps["instance_id"]);
    assert_eq!(result["catalog_epoch"], caps["catalog_epoch"]);
    assert_eq!(result["credential_catalog_revision"], revision);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    let find = |kind: &str| items.iter().find(|item| item["auth_type"] == kind).unwrap();
    assert_eq!(
        find("password"),
        &json!({"credential_id":password.meta.id,"revision":1,"name":"password-ops","username":"redact-login","auth_type":"password","password":"redact-password","private_key":null,"private_key_path":null,"passphrase":null,"enable_enabled":true,"enable_password":"redact-enable"})
    );
    assert_eq!(
        find("private_key")["private_key"],
        "redact-key\nsecond line\n"
    );
    assert_eq!(find("private_key")["passphrase"], "redact-passphrase");
    assert_eq!(
        find("private_key_file")["private_key_path"],
        "/nonexistent/redact-path"
    );
    assert_eq!(find("private_key_file")["passphrase"], "redact-file-phrase");
    assert!(find("private_key_file")["private_key"].is_null());
    for field in [
        "password",
        "private_key",
        "private_key_path",
        "passphrase",
        "enable_password",
    ] {
        assert_eq!(find("agent").get(field), Some(&Value::Null));
    }
    let selected = json!({"credential_ids":[inline.meta.id, inline.meta.id],"expected_credential_catalog_revision":revision});
    let subset = export(&client, selected.clone(), StatusCode::OK).await;
    assert_eq!(subset["items"], json!([find("private_key")]));
    assert_eq!(client.get(CREDENTIALS).await["items"], json!([]));
    let metadata = client.get("/api/credentials").await;
    assert!(!metadata.to_string().contains("redact-password"));
    credentials::delete(&password.meta.id, None).await?;
    assert_eq!(
        export(&client, selected, StatusCode::CONFLICT).await["code"],
        "snapshot_changed"
    );
    logs.rewind()?;
    let mut audit = String::new();
    logs.read_to_string(&mut audit)?;
    assert!(audit.contains("credential_export") && audit.contains(&inline.meta.id));
    assert!(!audit.contains("redact-") && !audit.contains(client.session_value()));
    db::close_test_db(&path).await;
    Ok(())
}

#[tokio::test]
async fn requires_native_web_manager_and_explicit_valid_selection() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("rauto.db");
    let _guard = db::override_test_db_path(path.clone());
    db::init().await?;
    let (mut client, auth) = enabled().await;
    let all = json!({"credential_ids":[]});
    let cookie = std::mem::take(&mut client.cookie);
    assert_eq!(
        export(&client, all.clone(), StatusCode::UNAUTHORIZED).await["code"],
        "unauthorized"
    );
    client.cookie = cookie;
    let browser = client
        .app
        .clone()
        .oneshot(
            Request::post(CREDENTIAL_EXPORT)
                .header(header::COOKIE, &client.cookie)
                .header(header::ORIGIN, "https://example.invalid")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(all.to_string()))?,
        )
        .await?;
    assert_eq!(browser.status(), StatusCode::FORBIDDEN);
    let get = client
        .app
        .clone()
        .oneshot(
            Request::get(CREDENTIAL_EXPORT)
                .header(header::COOKIE, &client.cookie)
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(get.status(), StatusCode::METHOD_NOT_ALLOWED);
    for invalid in [
        json!({}),
        json!({"credential_ids":null}),
        json!({"credential_ids":[" "]}),
        json!({"credential_ids":[],"unknown":"redact-body"}),
        json!({"credential_ids":[],"expected_credential_catalog_revision":-1}),
        json!({"credential_ids":(0..201).map(|index|index.to_string()).collect::<Vec<_>>()}),
    ] {
        assert_eq!(
            export(&client, invalid, StatusCode::BAD_REQUEST).await["code"],
            "invalid_query"
        );
    }
    sqlx::query("WITH RECURSIVE numbers(value) AS (VALUES(1) UNION ALL SELECT value+1 FROM numbers WHERE value<201)
        INSERT INTO device_credentials(id,name,username,password_ref,auth_type,created_at_ms,updated_at_ms)
        SELECT 'id-'||value,'name-'||value,'user','','agent',1,1 FROM numbers").execute(db::pool()).await?;
    assert_eq!(
        export(&client, all.clone(), StatusCode::BAD_REQUEST).await["code"],
        "invalid_query"
    );
    let some = json!({"credential_ids":["id-1","redact-missing"]});
    assert_eq!(
        export(&client, some, StatusCode::NOT_FOUND).await["code"],
        "credential_not_found"
    );
    auth.restrict_inventory(client.session_value());
    assert_eq!(
        client.get(EXTENDED_CAPS).await["capabilities"],
        json!(["inventory.read"])
    );
    assert_eq!(
        export(&client, all, StatusCode::FORBIDDEN).await["code"],
        "forbidden"
    );
    db::close_test_db(&path).await;
    Ok(())
}

#[tokio::test]
async fn keyring_failure_or_corruption_never_returns_a_partial_batch() -> anyhow::Result<()> {
    use db::keyring_store::{mock_entry, mock_locked_keyring, with_test_keyring};
    let Some(mut logs) = super::super::isolated_audit_log()? else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let path = root.path().join("rauto.db");
    let _guard = db::override_test_db_path(path.clone());
    db::init().await?;
    let (client, _) = enabled().await;
    let entry = mock_entry();
    let input = DeviceCredentialInput {
        name: "fixture".into(),
        username: "ops".into(),
        password: Some("redact-password".into()),
        ..Default::default()
    };
    with_test_keyring(entry.clone(), credentials::create(&input)).await?;
    let all = json!({"credential_ids":[]});
    entry
        .as_any()
        .downcast_ref::<keyring_core::mock::Cred>()
        .unwrap()
        .set_error(mock_locked_keyring());
    let failed = with_test_keyring(
        entry.clone(),
        export(&client, all.clone(), StatusCode::INTERNAL_SERVER_ERROR),
    )
    .await;
    assert_eq!(failed["code"], "credential_secret_read_failed");
    let recovered =
        with_test_keyring(entry.clone(), export(&client, all.clone(), StatusCode::OK)).await;
    assert_eq!(recovered["items"][0]["password"], "redact-password");
    sqlx::query("INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms) VALUES ('zzz','bad','ops','redact-corrupt',1,1)").execute(db::pool()).await?;
    let failed_batch = with_test_keyring(
        entry.clone(),
        export(&client, all.clone(), StatusCode::INTERNAL_SERVER_ERROR),
    )
    .await;
    assert_eq!(failed_batch["code"], "credential_secret_read_failed");
    assert!(failed_batch.get("items").is_none());
    sqlx::query("UPDATE device_credentials SET auth_type='agent',password_ref='',enable_enabled=1,enable_password_ref='enc:v1:redact-invalid' WHERE id='zzz'")
        .execute(db::pool()).await?;
    let failed_enable = with_test_keyring(
        entry,
        export(&client, all, StatusCode::INTERNAL_SERVER_ERROR),
    )
    .await;
    assert!(failed_enable.get("items").is_none());
    logs.rewind()?;
    let mut audit = String::new();
    logs.read_to_string(&mut audit)?;
    assert!(
        audit
            .lines()
            .any(|line| line.contains(failed["trace_id"].as_str().unwrap())
                && line.contains("master_key")
                && line.contains("field=login_secret")
                && line.contains("backend=")
                && line.contains("retryable="))
    );
    for (response, field, kind) in [
        (
            &failed_batch,
            "login_secret",
            "unsupported_ciphertext_format",
        ),
        (&failed_enable, "enable_secret", "ciphertext_unreadable"),
    ] {
        assert!(
            audit
                .lines()
                .any(|line| line.contains(response["trace_id"].as_str().unwrap())
                    && line.contains("credential_id=zzz")
                    && line.contains(field)
                    && line.contains(kind))
        );
    }
    assert!(!audit.contains("redact-") && !audit.contains("private-system-error"));
    db::close_test_db(&path).await;
    Ok(())
}

#[tokio::test]
async fn export_limits_stored_and_serialized_bytes_before_sending_any_items() -> anyhow::Result<()>
{
    use crate::application::inventory_sync::export::MAX_EXPORT_BYTES;
    let _guard = db::isolated_test_db();
    db::init().await?;
    let (client, _) = enabled().await;
    sqlx::query(
        "INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
        VALUES ('oversize','large','ops',zeroblob(?),1,1)",
    )
    .bind(i64::try_from(MAX_EXPORT_BYTES)?)
    .execute(db::pool())
    .await?;
    let valid = credentials::create(&DeviceCredentialInput {
        name: "normal".into(),
        username: "ops".into(),
        auth_type: DeviceAuthType::Agent,
        ..Default::default()
    })
    .await?;
    let all = json!({"credential_ids":[]});
    let error = export(&client, all.clone(), StatusCode::BAD_REQUEST).await;
    assert_eq!(error["code"], "invalid_query");
    let subset = export(
        &client,
        json!({"credential_ids":[valid.meta.id]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(subset["items"].as_array().unwrap().len(), 1);
    sqlx::query("UPDATE device_credentials SET auth_type='agent',password_ref='',username=? WHERE id='oversize'")
        .bind("\u{1}".repeat(MAX_EXPORT_BYTES / 6 + 1)).execute(db::pool()).await?;
    let error = export(&client, all, StatusCode::BAD_REQUEST).await;
    assert_eq!(error["code"], "invalid_query");
    db::close_test_db(&db::db_path()).await;
    Ok(())
}

#[tokio::test]
async fn export_quota_is_held_until_the_response_is_released() -> anyhow::Result<()> {
    use crate::application::inventory_sync::export::MAX_CONCURRENT_EXPORTS;
    let _guard = db::isolated_test_db();
    db::init().await?;
    let (client, _) = enabled().await;
    let all = json!({"credential_ids":[]});
    let mut held = Vec::new();
    for _ in 0..MAX_CONCURRENT_EXPORTS {
        let response = client
            .app
            .clone()
            .oneshot(
                Request::post(CREDENTIAL_EXPORT)
                    .header(header::COOKIE, &client.cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(all.to_string()))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        held.push(response);
    }
    let error = export(&client, all.clone(), StatusCode::TOO_MANY_REQUESTS).await;
    assert_eq!(error["code"], "too_many_exports");
    drop(held.pop());
    export(&client, all, StatusCode::OK).await;
    db::close_test_db(&db::db_path()).await;
    Ok(())
}

#[tokio::test]
async fn incomplete_private_keys_reject_the_whole_export() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let (client, _) = enabled().await;
    let all = json!({"credential_ids":[]});
    sqlx::query("INSERT INTO device_credentials(id,name,username,password_ref,auth_type,auth_metadata_json,created_at_ms,updated_at_ms)
        VALUES ('a','agent','ops','','agent','{}',1,1),('z','file','ops','','private_key_file',?,1,1)")
        .bind(json!({"private_key_path":"/fixture/key","has_passphrase":false}).to_string())
        .execute(db::pool()).await?;
    let valid = export(&client, all.clone(), StatusCode::OK).await;
    assert_eq!(valid["items"].as_array().unwrap().len(), 2);
    assert!(valid["items"][1]["passphrase"].is_null());
    for (kind, has_passphrase, data) in [
        ("private_key_file", true, None),
        (
            "private_key_file",
            true,
            Some(json!({"type":"private_key_file","passphrase":null})),
        ),
        (
            "private_key",
            true,
            Some(json!({"type":"private_key","key_data":"fixture","passphrase":null})),
        ),
        (
            "private_key",
            false,
            Some(json!({"type":"private_key","key_data":"  ","passphrase":null})),
        ),
    ] {
        let encoded = data.map(|value| value.to_string());
        let stored = db::keyring_store::store_secret(encoded.as_deref())
            .await?
            .unwrap_or_default();
        sqlx::query("UPDATE device_credentials SET auth_type=?,auth_metadata_json=?,password_ref=? WHERE id='z'")
            .bind(kind).bind(json!({"private_key_path":"/fixture/key","has_passphrase":has_passphrase}).to_string())
            .bind(stored).execute(db::pool()).await?;
        let error = export(&client, all.clone(), StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(error["code"], "credential_secret_read_failed");
        assert!(error.get("items").is_none());
    }
    db::close_test_db(&db::db_path()).await;
    Ok(())
}
