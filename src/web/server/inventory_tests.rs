use super::{build_web_app, tests::web_test_defaults};
use crate::infrastructure::db::{
    self, connection_store, device_credential_store as credentials, inventory_store,
};
use crate::web::state::AppState;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

const CONNECTIONS: &str = "/api/integrations/v1/connections";
const CAPABILITIES: &str = "/api/integrations/v1/capabilities";
const EXTENDED_CAPS: &str = "/api/integrations/v1/capabilities?include=credentials";
const BINDINGS: &str = "/api/integrations/v1/connections?include=credentials";
const CREDENTIALS: &str = "/api/integrations/v1/credentials";
const CREDENTIAL_EXPORT: &str = "/api/integrations/v1/credentials/export";

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/inventory-v1.json")).unwrap()
}

pub(super) struct Client {
    app: Router,
    pub(super) cookie: String,
}

impl Client {
    pub(super) async fn login() -> Self {
        let app = build_web_app(AppState::new(web_test_defaults()), "test-password", None);
        Self::login_to(app).await
    }

    pub(super) async fn login_to(app: Router) -> Self {
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"test-password"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self { app, cookie }
    }

    pub(super) fn session_value(&self) -> &str {
        self.cookie.split_once('=').expect("test session cookie").1
    }

    pub(super) async fn call(
        &self,
        method: &str,
        path: &str,
        body: Value,
        expected: StatusCode,
    ) -> Value {
        self.request(method, path, body, expected, None).await
    }

    pub(super) async fn submit(&self, key: &str, body: Value, expected: StatusCode) -> Value {
        self.request(
            "POST",
            "/api/integrations/v1/workflow-runs",
            body,
            expected,
            Some(key),
        )
        .await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        expected: StatusCode,
        key: Option<&str>,
    ) -> Value {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        if path.starts_with("/api/integrations/v1/") {
            assert_eq!(response.headers()[header::PRAGMA], "no-cache");
            assert!(
                response.headers()[header::CACHE_CONTROL]
                    .to_str()
                    .unwrap()
                    .contains("no-store")
            );
        }
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
    }

    pub(super) async fn get(&self, path: &str) -> Value {
        self.call("GET", path, Value::Null, StatusCode::OK).await
    }

    async fn get_error(&self, path: &str, status: StatusCode, code: &str) -> Value {
        let error = self.call("GET", path, Value::Null, status).await;
        assert_eq!(error["code"], code);
        assert!(error["trace_id"].as_str().unwrap().starts_with("trace_"));
        assert!(error["message"].is_string());
        assert_eq!(error.as_object().unwrap().len(), 3);
        error
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_web_contract_matches_shared_examples() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let mut client = Client::login().await;
    let cookie = std::mem::take(&mut client.cookie);
    for path in [CAPABILITIES, CONNECTIONS] {
        let error = client
            .call("GET", path, Value::Null, StatusCode::UNAUTHORIZED)
            .await;
        assert_eq!(error["code"], "unauthorized");
        assert!(error["trace_id"].as_str().unwrap().starts_with("trace_"));
    }
    client.cookie = cookie;
    let mut samples = fixture();
    let caps = client.get(CAPABILITIES).await;
    for key in [
        "capabilities",
        "empty",
        "initial",
        "renamed",
        "group_only",
        "recreated",
    ] {
        samples[key]["instance_id"] = caps["instance_id"].clone();
        samples[key]["catalog_epoch"] = caps["catalog_epoch"].clone();
    }
    assert_eq!(caps, samples["capabilities"]);
    assert_eq!(client.get(CONNECTIONS).await, samples["empty"]);
    sqlx::query(
        "INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
        VALUES ('private-id','lab','private-user','opaque',1,1)",
    )
    .execute(db::pool())
    .await?;
    let mut request = json!({"connection":{
        "connection_name":"edge", "host":"192.0.2.20","port":22,"device_profile":"huawei",
        "credential_id":"private-id","vars":{"private":"never-share"},
        "groups":["east"],"labels":["prod","core","prod"]
    }});
    client
        .call(
            "PUT",
            "/api/connections/edge",
            request.clone(),
            StatusCode::OK,
        )
        .await;
    let initial = client.get(CONNECTIONS).await;
    let first_id = &initial["items"][0]["connection_id"];
    assert!(first_id.as_str().unwrap().starts_with("conn_"));
    for key in ["initial", "renamed", "group_only"] {
        samples[key]["items"][0]["connection_id"] = first_id.clone();
    }
    assert_eq!(initial, samples["initial"]);
    request["connection"]["connection_name"] = json!("edge-new");
    request["connection"]["host"] = json!("192.0.2.21");
    client
        .call(
            "PUT",
            "/api/connections/edge",
            request.clone(),
            StatusCode::OK,
        )
        .await;
    assert_eq!(client.get(CONNECTIONS).await, samples["renamed"]);
    inventory_store::upsert_group(
        "campus",
        &inventory_store::InventoryGroup {
            name: "campus".into(),
            description: None,
            hosts: vec!["edge-new".into()],
        },
    )?;
    assert_eq!(client.get(CONNECTIONS).await, samples["group_only"]);
    connection_store::delete_connection("edge-new")?;
    client
        .call("PUT", "/api/connections/edge-new", request, StatusCode::OK)
        .await;
    let recreated = client.get(CONNECTIONS).await;
    let second_id = &recreated["items"][0]["connection_id"];
    assert_ne!(first_id, second_id);
    samples["recreated"]["items"][0]["connection_id"] = second_id.clone();
    assert_eq!(recreated, samples["recreated"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_rename_distinguishes_conflicts_validation_and_storage_errors()
-> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    sqlx::raw_sql("INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
        VALUES ('credential','lab','user','opaque',1,1);
        INSERT INTO connections(name,created_at_ms,updated_at_ms) VALUES ('edge',1,1),('occupied',1,1);")
        .execute(db::pool()).await?;
    let before = client.get(CONNECTIONS).await;
    for (source, target, labels, status) in [
        ("missing", "new", json!([]), StatusCode::NOT_FOUND),
        ("edge", "occupied", json!([]), StatusCode::CONFLICT),
        (
            "edge",
            "new",
            json!(["invalid label"]),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        client.call("PUT",&format!("/api/connections/{source}"),
            json!({"connection":{"connection_name":target,"credential_id":"credential","labels":labels}}),status).await;
    }
    sqlx::query("CREATE TRIGGER fail_rename BEFORE UPDATE OF name ON connections BEGIN SELECT RAISE(ABORT,'private detail'); END")
        .execute(db::pool()).await?;
    let response = client
        .call(
            "PUT",
            "/api/connections/edge",
            json!({"connection":{"connection_name":"new","credential_id":"credential"}}),
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
    assert!(!response.to_string().contains("private detail"));
    assert_eq!(client.get(CONNECTIONS).await, before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_paging_rejects_stale_invalid_and_incomplete_snapshots() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    sqlx::query(
        "INSERT INTO connections(name,enabled,created_at_ms,updated_at_ms)
        VALUES ('a',0,1,1),('b',0,1,1)",
    )
    .execute(db::pool())
    .await?;
    let first = client.get(&format!("{CONNECTIONS}?limit=1")).await;
    assert_eq!(first["complete"], false);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["enabled"], false);
    assert!(first["items"][0]["protocol"].is_null());
    let cursor = first["next_cursor"].as_str().unwrap();
    let path = format!("{CONNECTIONS}?limit=1&cursor={cursor}");
    let last = client.get(&path).await;
    assert_eq!(last["complete"], true);
    assert!(last["next_cursor"].is_null());
    assert!(
        first["items"][0]["connection_id"].as_str().unwrap()
            < last["items"][0]["connection_id"].as_str().unwrap()
    );
    for query in [
        "limit=0",
        "limit=201",
        "limit=bad",
        "cursor=bad",
        &format!("cursor={cursor}x"),
    ] {
        let error = client
            .call(
                "GET",
                &format!("{CONNECTIONS}?{query}"),
                Value::Null,
                StatusCode::BAD_REQUEST,
            )
            .await;
        assert!(error["trace_id"].is_string());
    }
    let mut data = connection_store::load_connection_raw("a")?;
    data.device_model = Some("updated".into());
    connection_store::save_connection("a", &data)?;
    let mut conflict = client
        .call("GET", &path, Value::Null, StatusCode::CONFLICT)
        .await;
    assert!(conflict["trace_id"].is_string());
    conflict["trace_id"] = json!("trace_demo");
    assert_eq!(conflict, fixture()["pagination_conflict"]);
    sqlx::query("UPDATE connections SET labels_json='not-json' WHERE name='a'")
        .execute(db::pool())
        .await?;
    let error = client
        .call(
            "GET",
            CONNECTIONS,
            Value::Null,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
    assert_eq!(error["code"], "inventory_read_failed");
    assert!(error.get("complete").is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_paired_pages_match_contract_and_preserve_legacy_shape()
-> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    let mut samples: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/credential-sync-v1.json"
    ))?;
    let caps = client.get(EXTENDED_CAPS).await;
    for sample in samples.as_object_mut().unwrap().values_mut() {
        sample["instance_id"] = caps["instance_id"].clone();
        sample["catalog_epoch"] = caps["catalog_epoch"].clone();
    }
    assert_eq!(caps, samples["capabilities"]);
    assert_eq!(client.get(BINDINGS).await, samples["empty_connections"]);
    assert_eq!(client.get(CREDENTIALS).await, samples["empty_credentials"]);
    assert_eq!(
        client.get(CAPABILITIES).await["capabilities"],
        json!(["inventory.read"])
    );
    assert_eq!(
        client
            .get(&format!("{CAPABILITIES}?include=workflows"))
            .await["capabilities"],
        json!([
            "inventory.read",
            "workflow.plan",
            "workflow.submit",
            "tasks.read",
            "tasks.cancel"
        ])
    );
    sqlx::raw_sql(r#"
        INSERT INTO device_credentials(id,name,username,password_ref,revision,created_at_ms,updated_at_ms)
        VALUES ('cred-demo-1','east-ops','ops','unreadable',4,1,1),('unused','unused','private','unused',1,1,1);
        INSERT INTO connections(connection_id,name,revision,host,port,device_profile,labels_json,credential_id,created_at_ms,updated_at_ms)
        VALUES ('conn_00000000000000000000000000000002','core-02',2,'192.0.2.11',22,NULL,'[]','cred-demo-1',1,1),
               ('conn_00000000000000000000000000000001','core-01',7,'192.0.2.10',22,'huawei','["core"]','cred-demo-1',1,1),
               ('conn_00000000000000000000000000000003','lab-01',1,'192.0.2.12',22,NULL,'[]',NULL,1,1);
        INSERT INTO inventory_groups VALUES ('east',NULL,1,1);
        INSERT INTO inventory_group_members VALUES ('east','core-01',1),('east','core-02',1);
        UPDATE inventory_catalog SET catalog_revision = 105, credential_catalog_revision = 18;
    "#).execute(db::pool()).await?;
    for (index, item) in samples["connections"]["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        item["connection_id"] = json!(format!("conn_{:032}", index + 1));
    }
    assert_eq!(client.get(BINDINGS).await, samples["connections"]);
    assert_eq!(client.get(CREDENTIALS).await, samples["credentials"]);
    let mut legacy = samples["connections"].clone();
    legacy["scope_id"] = json!("web_inventory_v1");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("credential_catalog_revision");
    for item in legacy["items"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("credential_id");
    }
    assert_eq!(client.get(CONNECTIONS).await, legacy);
    Ok(())
}

async fn seed_bindings() -> anyhow::Result<()> {
    sqlx::raw_sql(
        "INSERT INTO device_credentials(id,name,username,password_ref,auth_type,created_at_ms,updated_at_ms)
         VALUES ('second','other','other','','agent',1,1),('first','ops','ops','','agent',1,1);
         INSERT INTO connections(name,credential_id,enabled,created_at_ms,updated_at_ms)
         VALUES ('a','first',1,1,1),('b','second',0,1,1);",
    ).execute(db::pool()).await?;
    Ok(())
}

async fn first_page(client: &Client, resource: &str) -> (Value, String) {
    let separator = if resource.contains('?') { '&' } else { '?' };
    let path = format!("{resource}{separator}limit=1");
    let page = client.get(&path).await;
    assert_eq!(page["complete"], false);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let cursor = page["next_cursor"].as_str().unwrap();
    assert!(!cursor.is_empty());
    let next = format!("{path}&cursor={cursor}");
    (page, next)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_access_is_checked_again_on_every_page() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    seed_bindings().await?;
    let auth = std::sync::Arc::new(super::WebAuth::new("test-password"));
    let app = super::web_routes(AppState::new(web_test_defaults()), auth.clone());
    let mut client = Client::login_to(app).await;
    let (_, next_connection) = first_page(&client, BINDINGS).await;
    let (_, next_credential) = first_page(&client, CREDENTIALS).await;
    let cookie = std::mem::take(&mut client.cookie);
    for path in [
        EXTENDED_CAPS,
        BINDINGS,
        CREDENTIALS,
        &next_connection,
        &next_credential,
    ] {
        client
            .get_error(path, StatusCode::UNAUTHORIZED, "unauthorized")
            .await;
    }
    auth.restrict_inventory(cookie.split_once('=').unwrap().1);
    client.cookie = cookie;
    assert_eq!(
        client.get(EXTENDED_CAPS).await,
        client.get(CAPABILITIES).await
    );
    assert_eq!(
        client.get(CONNECTIONS).await["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for path in [BINDINGS, CREDENTIALS, &next_connection, &next_credential] {
        client
            .get_error(path, StatusCode::FORBIDDEN, "forbidden")
            .await;
    }
    client
        .call("POST", "/api/auth/logout", Value::Null, StatusCode::OK)
        .await;
    client
        .get_error(&next_credential, StatusCode::UNAUTHORIZED, "unauthorized")
        .await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credential_export_denies_requests_without_reading_credentials() -> anyhow::Result<()> {
    use std::io::{Read, Seek};

    let _guard = db::isolated_test_db();
    let mut client = Client::login().await;
    let mut logs = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.try_clone()?)
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let request = json!({"expected_credential_catalog_revision":1,"credential_ids":["redact-id"]});
    let cookie = std::mem::take(&mut client.cookie);
    let anonymous = client
        .call(
            "POST",
            CREDENTIAL_EXPORT,
            request.clone(),
            StatusCode::UNAUTHORIZED,
        )
        .await;
    assert_eq!(anonymous["code"], "unauthorized");
    client.cookie = cookie;
    let denied = client
        .call("POST", CREDENTIAL_EXPORT, request, StatusCode::FORBIDDEN)
        .await;
    assert_eq!(denied["code"], "forbidden");
    let invalid = client
        .call(
            "POST",
            CREDENTIAL_EXPORT,
            json!({"unexpected":"redact-body"}),
            StatusCode::FORBIDDEN,
        )
        .await;
    assert_eq!(invalid["code"], "forbidden");
    assert!(!db::pool_initialized());
    logs.rewind()?;
    let mut output = String::new();
    logs.read_to_string(&mut output)?;
    for response in [anonymous, denied, invalid] {
        assert_eq!(response.as_object().unwrap().len(), 3);
        assert!(response["message"].is_string());
        let trace = response["trace_id"].as_str().unwrap();
        assert!(trace.starts_with("trace_"));
        assert!(
            output
                .lines()
                .any(|line| line.contains(trace) && line.contains("credential_export"))
        );
        let body = response.to_string();
        assert!(!body.contains("redact-") && !body.contains(client.session_value()));
    }
    assert!(!output.contains("redact-") && !output.contains(client.session_value()));
    Ok(())
}

#[cfg(feature = "agent")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_routes_are_absent_from_agent() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let app = super::build_managed_app(AppState::new(web_test_defaults()));
    for path in [EXTENDED_CAPS, BINDINGS, CREDENTIALS] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let response = app
        .oneshot(Request::post(CREDENTIAL_EXPORT).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_metadata_is_allowlisted_and_errors_are_redacted() -> anyhow::Result<()>
{
    use std::io::{Read, Seek};
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    sqlx::raw_sql(r#"
        INSERT INTO device_credentials(id,name,username,password_ref,auth_type,enable_enabled,enable_password_ref,auth_metadata_json,created_at_ms,updated_at_ms)
        VALUES ('a','Alpha',' Admin ','redact-ref','password',1,'redact-enable','{}',1,1),
               ('b','Bravo','Ops','redact-inline','private_key',0,NULL,'redact-invalid-json',1,1),
               ('c','Charlie','Ops','','private_key_file',0,NULL,'{"private_key_path":"/redact-path"}',1,1),
               ('d','Delta','Ops','','agent',0,NULL,'{}',1,1);
        INSERT INTO connections(name,credential_id,enabled,vars_json,created_at_ms,updated_at_ms)
        SELECT name,id,0,'{"secret":"redact-vars"}',1,1 FROM device_credentials;
    "#).execute(db::pool()).await?;
    let mut logs = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.try_clone()?)
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let bindings = client.get(BINDINGS).await;
    assert!(
        bindings["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["enabled"] == false)
    );
    let page = client.get(CREDENTIALS).await;
    assert_eq!(
        page["items"],
        json!([
            {"credential_id":"a","name":"Alpha","username":"Admin","auth_type":"password","has_auth_secret":true,"revision":1},
            {"credential_id":"b","name":"Bravo","username":"Ops","auth_type":"private_key","has_auth_secret":true,"revision":1},
            {"credential_id":"c","name":"Charlie","username":"Ops","auth_type":"private_key_file","has_auth_secret":false,"revision":1},
            {"credential_id":"d","name":"Delta","username":"Ops","auth_type":"agent","has_auth_secret":false,"revision":1}
        ])
    );
    sqlx::query("UPDATE device_credentials SET auth_type = 'redact-invalid' WHERE id='b'")
        .execute(db::pool())
        .await?;
    let error = client
        .get_error(
            &format!("{CREDENTIALS}?limit=1"),
            StatusCode::INTERNAL_SERVER_ERROR,
            "credential_read_failed",
        )
        .await;
    let invalid = client
        .get_error(
            &format!("{CREDENTIALS}?cursor=redact-cursor"),
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        )
        .await;
    logs.rewind()?;
    let mut output = String::new();
    logs.read_to_string(&mut output)?;
    assert!(output.contains(error["trace_id"].as_str().unwrap()));
    assert!(output.contains("credential_metadata") && output.contains("credentials"));
    for text in [
        bindings.to_string(),
        page.to_string(),
        error.to_string(),
        invalid.to_string(),
        output,
    ] {
        assert!(!text.contains("redact-"));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_dangling_binding_fails_both_lists() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    sqlx::raw_sql("PRAGMA foreign_keys=OFF;
        INSERT INTO connections(name,credential_id,created_at_ms,updated_at_ms) VALUES ('broken','missing-secret',1,1);
        PRAGMA foreign_keys=ON;").execute(db::pool()).await?;
    for (path, code) in [
        (BINDINGS, "inventory_read_failed"),
        (CREDENTIALS, "credential_read_failed"),
    ] {
        let error = client
            .get_error(path, StatusCode::INTERNAL_SERVER_ERROR, code)
            .await;
        assert!(!error.to_string().contains("missing-secret"));
    }
    assert_eq!(client.get(CONNECTIONS).await["complete"], true);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_pagination_is_isolated_by_resource_mode_and_snapshot()
-> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    seed_bindings().await?;
    let client = Client::login().await;
    let (legacy, next_legacy) = first_page(&client, CONNECTIONS).await;
    let (connections, next_connection) = first_page(&client, BINDINGS).await;
    let (metadata, next_credential) = first_page(&client, CREDENTIALS).await;
    assert_eq!(metadata["items"][0]["credential_id"], "first");
    assert_eq!(
        client.get(&next_credential).await["items"][0]["credential_id"],
        "second"
    );
    for path in [&next_legacy, &next_connection, &next_credential] {
        let last = client.get(path).await;
        assert_eq!(last["complete"], true);
        assert!(last["next_cursor"].is_null());
        assert_eq!(last["items"].as_array().unwrap().len(), 1);
    }
    let pages = [
        (&legacy, format!("{CONNECTIONS}?cursor=")),
        (&connections, format!("{BINDINGS}&cursor=")),
        (&metadata, format!("{CREDENTIALS}?cursor=")),
    ];
    for (page, source) in &pages {
        let cursor = page["next_cursor"].as_str().unwrap();
        for (_, destination) in &pages {
            if source != destination {
                client
                    .get_error(
                        &format!("{destination}{cursor}"),
                        StatusCode::BAD_REQUEST,
                        "invalid_cursor",
                    )
                    .await;
            }
        }
        client
            .get_error(
                &format!("{source}{cursor}x"),
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
            )
            .await;
    }
    for path in [
        format!("{CREDENTIALS}?include=credentials"),
        format!("{CONNECTIONS}?include=unknown"),
        format!("{CAPABILITIES}?include=secrets"),
        format!("{BINDINGS}&include=credentials"),
        format!("{CREDENTIALS}?unexpected=true"),
    ] {
        client
            .get_error(&path, StatusCode::BAD_REQUEST, "invalid_query")
            .await;
    }
    for path in [
        format!("{BINDINGS}&limit=0"),
        format!("{CREDENTIALS}?limit=201"),
    ] {
        client
            .get_error(&path, StatusCode::BAD_REQUEST, "invalid_limit")
            .await;
    }
    client
        .call(
            "PUT",
            "/api/credentials/first",
            json!({"name":"ops","username":"newUser","auth_type":"agent"}),
            StatusCode::OK,
        )
        .await;
    let updated = client.get(CREDENTIALS).await;
    assert_eq!(updated["catalog_revision"], connections["catalog_revision"]);
    assert_ne!(
        updated["credential_catalog_revision"],
        connections["credential_catalog_revision"]
    );
    assert_eq!(updated["items"][0]["revision"], 2);
    assert_eq!(updated["items"][0]["username"], "newUser");
    for path in [&next_connection, &next_credential] {
        client
            .get_error(path, StatusCode::CONFLICT, "snapshot_changed")
            .await;
    }
    let (_, next_connection) = first_page(&client, BINDINGS).await;
    let (_, next_credential) = first_page(&client, CREDENTIALS).await;
    let mut device = connection_store::load_connection_raw("a")?;
    device.credential_id = Some("second".into());
    connection_store::save_connection("a", &device)?;
    for path in [&next_connection, &next_credential] {
        client
            .get_error(path, StatusCode::CONFLICT, "snapshot_changed")
            .await;
    }
    let changed = client.get(BINDINGS).await;
    assert_eq!(changed["catalog_revision"], connections["catalog_revision"]);
    assert_eq!(changed["credential_catalog_revision"], 2);
    assert!(
        changed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["credential_id"] == "second" && item["revision"] == 1)
    );
    assert_eq!(
        client.get(CREDENTIALS).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(client.get(&next_legacy).await["complete"], true);

    device.credential_id = Some("first".into());
    connection_store::save_connection("a", &device)?;
    let (_, next_credential) = first_page(&client, CREDENTIALS).await;
    device.enabled = false;
    connection_store::save_connection("a", &device)?;
    client
        .get_error(&next_credential, StatusCode::CONFLICT, "snapshot_changed")
        .await;
    let (before, next_credential) = first_page(&client, CREDENTIALS).await;
    let path = db::db_path();
    db::close_test_db(&path).await;
    db::inventory_catalog::prepare_restore(&path)?;
    db::init().await?;
    let after = client.get(CREDENTIALS).await;
    assert_ne!(after["catalog_epoch"], before["catalog_epoch"]);
    for key in [
        "instance_id",
        "catalog_revision",
        "credential_catalog_revision",
    ] {
        assert_eq!(after[key], before[key]);
    }
    client
        .get_error(&next_credential, StatusCode::CONFLICT, "snapshot_changed")
        .await;
    Ok(())
}

async fn revisions() -> anyhow::Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT catalog_revision, credential_catalog_revision FROM inventory_catalog",
    )
    .fetch_one(db::pool())
    .await?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_writes_advance_only_affected_revisions() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let client = Client::login().await;
    let mut input = credentials::DeviceCredentialInput {
        name: "ops".into(),
        username: "user".into(),
        password: Some("test-only".into()),
        ..Default::default()
    };
    let id = credentials::create_credential(&input)?.id;
    assert!(credentials::create_credential(&input).is_err());
    assert!(!credentials::delete_credential("absent")?);
    assert_eq!(revisions().await?, (0, 1));
    let mut device: connection_store::SavedConnection =
        serde_json::from_value(json!({"credential_id":id}))?;
    connection_store::save_connection("edge", &device)?;
    assert_eq!(revisions().await?, (1, 2));
    assert!(credentials::delete_credential(&id).is_err());
    let initial = client.get(CONNECTIONS).await;
    for version in 2..=6 {
        match version {
            2 => input.password = Some("test-replacement".into()),
            3 => input.name = "ops-renamed".into(),
            4 => input.username = "NewUser".into(),
            5 => input.auth_type = credentials::DeviceAuthType::Agent,
            _ => {}
        }
        assert_eq!(credentials::update_credential(&id, &input)?.id, id);
        let page = client.get(CREDENTIALS).await;
        assert_eq!(page["items"][0]["revision"], version);
        assert_eq!(page["items"][0]["credential_id"], id);
        assert_eq!(page["credential_catalog_revision"], version + 1);
        assert_eq!(client.get(CONNECTIONS).await, initial);
    }
    let report = crate::config::device_credential_import::import_credentials_from_web_bytes(
        "credentials.csv",
        b"name,login_username,auth_type\nops-renamed,Ops,agent\nother,user,agent\nbad,,agent\n",
    )?;
    assert_eq!((report.created, report.updated, report.failed), (1, 1, 1));
    assert_eq!(revisions().await?, (1, 9));
    let other = credentials::find_credential_by_name("other")?.id;
    connection_store::save_connection("edge", &device)?;
    assert_eq!(revisions().await?, (1, 9));
    connection_store::rename_connection("edge", "renamed", &device)?;
    assert_eq!(revisions().await?, (2, 9));
    device.groups = vec!["east".into()];
    connection_store::save_connection("renamed", &device)?;
    assert_eq!(revisions().await?, (3, 9));
    device.credential_id = None;
    connection_store::save_connection("renamed", &device)?;
    assert_eq!(revisions().await?, (3, 10));
    device.credential_id = Some(other.clone());
    connection_store::save_connection("renamed", &device)?;
    assert_eq!(revisions().await?, (3, 11));
    device.host = Some("192.0.2.33".into());
    device.credential_id = Some(id.clone());
    connection_store::save_connection("renamed", &device)?;
    assert_eq!(revisions().await?, (4, 12));
    let connection = &client.get(BINDINGS).await["items"][0];
    assert_eq!(
        connection["connection_id"],
        initial["items"][0]["connection_id"]
    );
    assert_eq!(connection["revision"], 4);
    assert_eq!(client.get(CREDENTIALS).await["items"][0]["revision"], 7);
    assert!(connection_store::delete_connection("renamed")?);
    assert!(!connection_store::delete_connection("renamed")?);
    assert_eq!(revisions().await?, (5, 13));
    assert!(credentials::delete_credential(&id)?);
    assert_eq!(revisions().await?, (5, 14));
    let recreated = credentials::create_credential(&input)?;
    assert_ne!(recreated.id, id);
    assert_eq!(revisions().await?, (5, 15));
    device.credential_id = None;
    connection_store::save_connection("unbound", &device)?;
    connection_store::delete_connection("unbound")?;
    assert_eq!(revisions().await?, (7, 15));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_credential_counter_exhaustion_rolls_back_entire_write() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    seed_bindings().await?;
    let client = Client::login().await;
    let input = credentials::DeviceCredentialInput {
        name: "changed".into(),
        username: "NewUser".into(),
        auth_type: credentials::DeviceAuthType::Agent,
        ..Default::default()
    };
    let unused = credentials::create_credential(&credentials::DeviceCredentialInput {
        name: "unused".into(),
        ..input.clone()
    })?;
    sqlx::query("UPDATE device_credentials SET revision = 9007199254740991 WHERE id='second'")
        .execute(db::pool())
        .await?;
    assert!(credentials::update_credential("second", &input).is_err());
    assert_eq!(credentials::get_credential("second")?.username, "other");
    assert_eq!(revisions().await?, (0, 1));
    sqlx::query("UPDATE inventory_catalog SET credential_catalog_revision=9007199254740991")
        .execute(db::pool())
        .await?;
    let bindings = client.get(BINDINGS).await;
    let metadata = client.get(CREDENTIALS).await;
    assert!(credentials::update_credential("first", &input).is_err());
    assert!(credentials::delete_credential(&unused.id).is_err());
    assert!(credentials::create_credential(&input).is_err());
    assert_eq!(credentials::get_credential(&unused.id)?.name, "unused");
    assert!(credentials::find_credential_by_name("changed").is_err());
    let mut device = connection_store::load_connection_raw("a")?;
    device.credential_id = Some("second".into());
    device.host = Some("192.0.2.10".into());
    device.groups = vec!["east".into()];
    assert!(connection_store::rename_connection("a", "changed", &device).is_err());
    assert!(connection_store::save_connection("new", &device).is_err());
    assert!(connection_store::delete_connection("a").is_err());
    assert_eq!(client.get(BINDINGS).await, bindings);
    assert_eq!(client.get(CREDENTIALS).await, metadata);
    assert!(inventory_store::get_group("east")?.is_none());
    Ok(())
}
