use super::{build_web_app, tests::web_test_defaults};
use crate::infrastructure::db::{self, connection_store, inventory_store};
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

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/inventory-v1.json")).unwrap()
}

struct Client {
    app: Router,
    cookie: String,
}

impl Client {
    async fn login() -> Self {
        let app = build_web_app(AppState::new(web_test_defaults()), "test-password");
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

    async fn call(&self, method: &str, path: &str, body: Value, expected: StatusCode) -> Value {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::COOKIE, &self.cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        self.call("GET", path, Value::Null, StatusCode::OK).await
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
