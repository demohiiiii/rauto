use super::inventory_tests::Client;
use crate::domain::template::workflow_publication::Publication;
use crate::infrastructure::db::{self, content_store::Content, workflow_catalog};
use axum::http::StatusCode;
use serde_json::{Value, json};

const LIST: &str = "/api/integrations/v1/workflows";
const PLAN: &str = "/api/integrations/v1/workflow-plans";
const RUN: &str = "/api/integrations/v1/workflow-runs";
const TASKS: &str = "/api/integrations/v1/tasks";
const PUBLICATION: &str = include_str!("../../../tests/fixtures/workflow-publication-v1.json");

fn source() -> Value {
    json!({"name":"internal-title", "fail_fast":true, "blocks":[{
        "name":"internal-block-{{ vars.section }}", "fail_fast":true, "rollback_policy":"none",
        "steps":[{"run":{"kind":"command", "mode":"User", "command":"internal-command {{ connection.host }} {{ count }}"}},
            {"kind":"choice", "condition":"vars.include_model", "then":[
                {"run":{"kind":"command", "mode":"User", "command":"internal-model"}}
            ]}]
    }]})
}

async fn executable() -> anyhow::Result<(Client, Value)> {
    let (client, mut request) = setup().await?;
    let mut publication: Publication = serde_json::from_str(PUBLICATION)?;
    publication.allow_submit = true;
    let (_, revision) = workflow_catalog::set_publication("report", Some(&publication)).await?;
    request["workflow_revision"] = json!(revision);
    let blocked = client
        .call("POST", PLAN, request.clone(), StatusCode::OK)
        .await;
    assert_eq!(blocked["blockers"], json!(["unsupported_profile"]));
    sqlx::query("UPDATE connections SET device_profile = 'cisco_ios'")
        .execute(db::pool())
        .await?;
    let actual: i64 = sqlx::query_scalar("SELECT revision FROM connections")
        .fetch_one(db::pool())
        .await?;
    request["targets"][0]["revision"] = json!(actual);
    Ok((client, request))
}

async fn confirm(client: &Client, request: &Value) -> Value {
    let plan = client
        .call("POST", PLAN, request.clone(), StatusCode::OK)
        .await;
    assert_eq!(plan["can_submit"], true, "{plan}");
    assert_eq!(plan["warnings"], json!([]));
    json!({"plan_id":plan["plan_id"]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_plan_recovers_key_access_without_losing_snapshots() -> anyhow::Result<()> {
    use crate::application::{state::AppState, workflow_runs};
    use db::keyring_store::{mock_entry, mock_locked_keyring, with_test_keyring};
    use keyring_core::mock::Cred;
    use std::io::{Read, Seek};

    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let entry = mock_entry();
    let original = with_test_keyring(entry.clone(), confirm(&client, &request)).await;
    let key = entry.get_password()?;
    let history = || {
        sqlx::query_scalar::<_, String>("SELECT snapshot FROM workflow_plans").fetch_all(db::pool())
    };
    let before = history().await?;
    let deny = || {
        entry
            .as_any()
            .downcast_ref::<Cred>()
            .unwrap()
            .set_error(mock_locked_keyring());
    };
    let mut logs = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.try_clone()?)
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    deny();
    let receipt = with_test_keyring(entry.clone(), async {
        let error = client
            .call(
                "POST",
                PLAN,
                request.clone(),
                StatusCode::INTERNAL_SERVER_ERROR,
            )
            .await;
        assert_eq!(error["code"], "workflow_read_failed");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("restore access")
        );
        assert!(error.get("plan_id").is_none());
        assert!(
            !db::db_path()
                .with_file_name("keys")
                .join("master.key")
                .exists()
        );
        assert_eq!(history().await?, before);
        let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs")
            .fetch_one(db::pool())
            .await?;
        assert_eq!(tasks, 0);
        logs.rewind()?;
        let mut output = String::new();
        logs.read_to_string(&mut output)?;
        for field in [
            error["trace_id"].as_str().unwrap(),
            "master_key",
            "keyring",
            "access_denied",
            "retryable=false",
        ] {
            assert!(output.contains(field), "missing {field}");
        }
        #[cfg(target_os = "macos")]
        {
            assert!(output.contains("os_status=-25308"));
            assert!(!error.to_string().contains("-25308"));
        }
        for marker in [
            "private-",
            "internal-",
            "enc:v1:",
            key.as_str(),
            client.session_value(),
        ] {
            assert!(!output.contains(marker) && !error.to_string().contains(marker));
        }
        let next = confirm(&client, &request).await;
        assert_ne!(original, next);
        assert_eq!(entry.get_password()?, key);
        Ok::<_, anyhow::Error>(
            client
                .submit("retry_old", original, StatusCode::ACCEPTED)
                .await,
        )
    })
    .await?;
    let state = AppState::new(super::tests::web_test_defaults());
    deny();
    let error = Box::pin(with_test_keyring(
        entry.clone(),
        workflow_runs::process_next(&state),
    ))
    .await
    .unwrap_err();
    assert!(error.is::<db::keyring_store::MasterKeyError>());
    assert!(history().await?.contains(&before[0]));
    let path = format!("{TASKS}/{}", receipt["task_id"].as_str().unwrap());
    assert_eq!(client.get(&path).await["status"], "queued");
    workflow_catalog::set_publication("report", None).await?;
    assert!(
        Box::pin(with_test_keyring(
            entry,
            workflow_runs::process_next(&state)
        ))
        .await?
    );
    assert_eq!(
        client.get(&path).await["targets"][0]["reason"],
        "plan_stale"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_plan_database_failure_is_atomic_and_redacted() -> anyhow::Result<()> {
    use std::io::{Read, Seek};
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    sqlx::query("CREATE TRIGGER reject_preview BEFORE INSERT ON workflow_plans BEGIN SELECT RAISE(ABORT, 'private-db-error'); END")
        .execute(db::pool()).await?;
    let mut logs = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.try_clone()?)
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let error = client
        .call("POST", PLAN, request, StatusCode::INTERNAL_SERVER_ERROR)
        .await;
    assert_eq!(error["code"], "workflow_read_failed");
    logs.rewind()?;
    let mut output = String::new();
    logs.read_to_string(&mut output)?;
    assert!(output.contains(error["trace_id"].as_str().unwrap()));
    assert!(output.contains("database_write") && output.contains("sqlite"));
    assert!(output.contains("constraint_violation") && output.contains("retryable=false"));
    assert!(
        !output.contains("private-db-error") && !error.to_string().contains("private-db-error")
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workflow_plans")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_run_is_session_bound_then_idempotent_across_web_logins() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let body = confirm(&client, &request).await;
    let other = Client::login().await;
    let path = format!("{RUN}/by-request/request_1");
    other
        .call("GET", &path, Value::Null, StatusCode::NOT_FOUND)
        .await;
    client
        .call("POST", RUN, body.clone(), StatusCode::BAD_REQUEST)
        .await;
    client
        .submit("invalid key", body.clone(), StatusCode::BAD_REQUEST)
        .await;
    client
        .submit(
            "request_1",
            json!({"plan_id":body["plan_id"],"parameters":{}}),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    let stale = other
        .submit("request_1", body.clone(), StatusCode::CONFLICT)
        .await;
    assert_eq!(stale["code"], "plan_stale");
    let encrypted: String = sqlx::query_scalar("SELECT snapshot FROM workflow_plans")
        .fetch_one(db::pool())
        .await?;
    assert!(encrypted.starts_with("enc:v1:"));
    let (first, second) = tokio::join!(
        client.submit("request_1", body.clone(), StatusCode::ACCEPTED),
        client.submit("request_1", body.clone(), StatusCode::ACCEPTED),
    );
    assert_eq!(first, second);
    assert_eq!(
        first,
        json!({"accepted":true,"operation":"tx_workflow","status":"queued","task_id":first["task_id"]})
    );
    assert!(first["task_id"].as_str().unwrap().starts_with("task_"));
    let other_plan = confirm(&client, &request).await;
    let conflict = client
        .submit("request_1", other_plan, StatusCode::CONFLICT)
        .await;
    assert_eq!(conflict["code"], "idempotency_conflict");
    client
        .submit("request_2", body.clone(), StatusCode::CONFLICT)
        .await;
    sqlx::query("UPDATE workflow_plans SET expires_at = 0")
        .execute(db::pool())
        .await?;
    workflow_catalog::set_publication("report", None).await?;
    assert_eq!(other.get(&path).await, first);
    assert_eq!(
        other.submit("request_1", body, StatusCode::ACCEPTED).await,
        first
    );
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(tasks, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_run_rolls_back_receipt_and_task_when_event_write_fails() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let body = confirm(&client, &request).await;
    sqlx::query("CREATE TRIGGER reject_event BEFORE INSERT ON task_events BEGIN SELECT RAISE(ABORT, 'private-error'); END")
        .execute(db::pool()).await?;
    let error = client
        .submit("retry", body.clone(), StatusCode::SERVICE_UNAVAILABLE)
        .await;
    assert!(!error.to_string().contains("private-error"));
    client
        .call(
            "GET",
            &format!("{RUN}/by-request/retry"),
            Value::Null,
            StatusCode::NOT_FOUND,
        )
        .await;
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(tasks, 0);
    sqlx::query("DROP TRIGGER reject_event")
        .execute(db::pool())
        .await?;
    client.submit("retry", body, StatusCode::ACCEPTED).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_run_rechecks_expiry_credentials_target_and_policy() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    for change in [
        "UPDATE workflow_plans SET expires_at = 0",
        "UPDATE device_credentials SET password_ref = 'rotated'",
        "UPDATE connections SET connect_timeout_secs = 19",
        "INSERT INTO blacklist_patterns VALUES ('unrelated', 'unrelated', 1)",
        "UPDATE connections SET enabled = 0",
    ] {
        let body = confirm(&client, &request).await;
        sqlx::query(change).execute(db::pool()).await?;
        let error = client.submit("same", body, StatusCode::CONFLICT).await;
        assert_eq!(error["code"], "plan_stale");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_run_recovers_running_as_interrupted_and_rechecks_queued() -> anyhow::Result<()> {
    use crate::application::{state::AppState, workflow_runs};
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let running = client
        .submit(
            "first",
            confirm(&client, &request).await,
            StatusCode::ACCEPTED,
        )
        .await;
    let queued = client
        .submit(
            "second",
            confirm(&client, &request).await,
            StatusCode::ACCEPTED,
        )
        .await;
    let task = running["task_id"].as_str().unwrap();
    let mut transaction = db::pool().begin().await?;
    assert!(db::task_store::workflow_runs::claim(&mut transaction, task).await?);
    transaction.commit().await?;
    workflow_catalog::set_publication("report", None).await?;
    workflow_runs::recover().await?;
    workflow_runs::recover().await?;
    let interrupted = client.get(&format!("/api/tasks/{task}")).await;
    assert_eq!(interrupted["status"], "failed");
    assert_eq!(
        interrupted["result_summary"]["details"]["reason"],
        "interrupted"
    );
    assert_eq!(interrupted["events"].as_array().unwrap().len(), 3);
    let view = client.get(&format!("{TASKS}/{task}?after_seq=2")).await;
    assert_eq!(view["status"], "interrupted");
    assert_eq!(view["events"][0]["stage"], "interrupted");
    assert_eq!(view["targets"][0]["counts"]["unknown"], 1);
    assert_eq!(view["targets"][0]["counts"]["skipped"], 0);
    let state = AppState::new(super::tests::web_test_defaults());
    assert!(workflow_runs::process_next(&state).await?);
    assert!(!workflow_runs::process_next(&state).await?);
    let stale = client
        .get(&format!(
            "/api/tasks/{}",
            queued["task_id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(stale["result_summary"]["details"]["reason"], "plan_stale");
    assert_eq!(stale["events"].as_array().unwrap().len(), 2);
    let view = client
        .get(&format!("{TASKS}/{}", queued["task_id"].as_str().unwrap()))
        .await;
    assert_eq!(view["targets"][0]["reason"], "plan_stale");
    assert_eq!(view["targets"][0]["counts"]["skipped"], 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_cancellation_during_connect_finishes_before_handshake() -> anyhow::Result<()> {
    use crate::application::{state::AppState, workflow_runs};
    use std::time::Duration;

    let _guard = db::isolated_test_db();
    let (_, mut request) = executable().await?;
    let state = AppState::new(super::tests::web_test_defaults());
    let client = Client::login_to(super::build_web_app(state.clone(), "test-password", None)).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let secret = db::keyring_store::store_secret(Some("isolated-test-only")).await?;
    sqlx::query("UPDATE device_credentials SET auth_type = 'password', auth_metadata_json = '{}', password_ref = ?")
        .bind(secret)
        .execute(db::pool())
        .await?;
    sqlx::query("UPDATE connections SET host = '127.0.0.1', port = ?")
        .bind(listener.local_addr()?.port())
        .execute(db::pool())
        .await?;
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM connections")
        .fetch_one(db::pool())
        .await?;
    request["targets"][0]["revision"] = json!(revision);
    let receipt = client
        .submit(
            "connecting",
            confirm(&client, &request).await,
            StatusCode::ACCEPTED,
        )
        .await;
    let path = format!("{TASKS}/{}", receipt["task_id"].as_str().unwrap());
    let worker = workflow_runs::process_next(&state);
    tokio::pin!(worker);
    let (_peer, _) = tokio::select! {
        accepted = tokio::time::timeout(Duration::from_secs(5), listener.accept()) => accepted??,
        result = &mut worker => panic!("worker finished before handshake: {result:?}"),
    };
    let cancelling = client
        .call(
            "POST",
            &format!("{path}/cancel"),
            Value::Null,
            StatusCode::ACCEPTED,
        )
        .await;
    assert_eq!(cancelling["status"], "cancelling");
    assert!(tokio::time::timeout(Duration::from_secs(5), worker).await??);
    let task = client.get(&path).await;
    assert_eq!(task["status"], "cancelled");
    assert_eq!(task["targets"][0]["counts"]["skipped"], 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_task_cancels_queued_once_and_preserves_receipt() -> anyhow::Result<()> {
    use crate::application::{state::AppState, workflow_runs};
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let body = confirm(&client, &request).await;
    let receipt = client
        .submit("once", body.clone(), StatusCode::ACCEPTED)
        .await;
    let path = format!("{TASKS}/{}", receipt["task_id"].as_str().unwrap());
    let cancel = format!("{path}/cancel");
    let queued = client.get(&path).await;
    assert_eq!(queued["status"], "queued");
    assert_eq!(
        queued["targets"][0]["connection_id"],
        request["targets"][0]["connection_id"]
    );
    assert_eq!(queued["targets"][0]["counts"]["pending"], 1);
    assert_eq!(queued["next_seq"], 1);
    let (first, second) = tokio::join!(
        client.call("POST", &cancel, Value::Null, StatusCode::OK),
        client.call("POST", &cancel, Value::Null, StatusCode::OK),
    );
    assert_eq!(first, second);
    assert_eq!(first["status"], "cancelled");
    let view = client.get(&format!("{path}?after_seq=1")).await;
    assert_eq!(view["events"].as_array().unwrap().len(), 1);
    assert_eq!(view["events"][0]["stage"], "cancelled");
    assert_eq!(view["targets"][0]["counts"]["skipped"], 1);
    assert_eq!(view["targets"][0]["reason"], "cancelled");
    assert_eq!(view["next_seq"], 2);
    let empty = client.get(&format!("{path}?after_seq=2")).await;
    assert_eq!(empty["events"], json!([]));
    assert_eq!(empty["next_seq"], 2);
    assert_eq!(empty["has_more"], false);
    let state = AppState::new(super::tests::web_test_defaults());
    assert!(!workflow_runs::process_next(&state).await?);
    assert_eq!(
        client.submit("once", body, StatusCode::ACCEPTED).await,
        receipt
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_task_requires_login_and_current_instance_ownership() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (mut client, request) = executable().await?;
    let receipt = client
        .submit(
            "scope",
            confirm(&client, &request).await,
            StatusCode::ACCEPTED,
        )
        .await;
    let path = format!("{TASKS}/{}", receipt["task_id"].as_str().unwrap());
    let cancel = format!("{path}/cancel");
    let cookie = std::mem::take(&mut client.cookie);
    for (method, route) in [("GET", &path), ("POST", &cancel)] {
        let error = client
            .call(method, route, Value::Null, StatusCode::UNAUTHORIZED)
            .await;
        assert_eq!(error["code"], "unauthorized");
    }
    client.cookie = cookie;
    for query in [
        "after_seq=-1",
        "after_seq=9223372036854775808",
        "after_seq=1&after_seq=2",
        "raw=1",
    ] {
        let error = client
            .call(
                "GET",
                &format!("{path}?{query}"),
                Value::Null,
                StatusCode::BAD_REQUEST,
            )
            .await;
        assert_eq!(error["code"], "invalid_query");
    }
    db::task_store::save_task_accepted(
        "agent_task",
        crate::domain::task::TaskOperation::TxWorkflow,
    )
    .await?;
    sqlx::query("UPDATE inventory_catalog SET instance_id = 'inst_other'")
        .execute(db::pool())
        .await?;
    for other in [
        path,
        format!("{TASKS}/agent_task"),
        format!("{TASKS}/missing"),
    ] {
        for (method, route) in [("GET", other.clone()), ("POST", format!("{other}/cancel"))] {
            let error = client
                .call(method, &route, Value::Null, StatusCode::NOT_FOUND)
                .await;
            assert_eq!(error["code"], "task_not_found");
            assert!(error["trace_id"].is_string());
        }
    }
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs WHERE status = 'queued'")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(queued, 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_task_pages_only_whitelisted_event_fields() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = executable().await?;
    let receipt = client
        .submit(
            "pages",
            confirm(&client, &request).await,
            StatusCode::ACCEPTED,
        )
        .await;
    let path = format!("{TASKS}/{}", receipt["task_id"].as_str().unwrap());
    sqlx::raw_sql(
        "UPDATE task_runs SET summary = 'private-message', target_label = 'private-target',
          result_json = '{\"command\":\"private-command\"}', error_json = '{\"path\":\"private-path\"}';
         WITH RECURSIVE numbers(seq) AS (SELECT 2 UNION ALL SELECT seq + 1 FROM numbers WHERE seq < 101)
         INSERT INTO task_events(task_id, seq, operation, event_type, level, stage, message, details_json, occurred_at)
         SELECT task_id, seq, operation, 'progress', 'info', status, 'private-message', '{\"output\":\"private-output\"}', created_at
         FROM task_runs CROSS JOIN numbers;",
    ).execute(db::pool()).await?;
    let first = client.get(&path).await;
    assert_eq!(first["events"].as_array().unwrap().len(), 100);
    assert_eq!(first["has_more"], true);
    assert_eq!(first["next_seq"], 100);
    let last = client.get(&format!("{path}?after_seq=100")).await;
    assert_eq!(last["events"][0]["seq"], 101);
    assert_eq!(last["has_more"], false);
    for view in [first, last] {
        assert!(!view.to_string().contains("private-"));
        assert!(view.get("result").is_none());
        assert!(view.get("artifacts").is_none());
    }
    Ok(())
}

async fn setup() -> anyhow::Result<(Client, Value)> {
    db::init().await?;
    let client = Client::login().await;
    sqlx::raw_sql(
        "INSERT INTO device_credentials(id,name,username,auth_type,auth_metadata_json,password_ref,created_at_ms,updated_at_ms)
        VALUES ('private-credential','lab','private-user','private_key_file','{\"private_key_path\":\"private-test-path\"}','',1,1);
        INSERT INTO connections(name,host,port,credential_id,created_at_ms,updated_at_ms,vars_json)
        VALUES ('edge','192.0.2.20',22,'private-credential',1,1,'{\"secret\":\"private-var\"}');",
    )
    .execute(db::pool())
    .await?;
    Content::TxWorkflow
        .create("report", &source().to_string())
        .await?;
    assert_eq!(client.get(LIST).await, json!([]));
    let publication: Publication = serde_json::from_str(PUBLICATION)?;
    let (id, revision) = workflow_catalog::set_publication("report", Some(&publication)).await?;
    assert_eq!(revision, 2);
    let connection = client.get("/api/integrations/v1/connections").await;
    let request = json!({"workflow_id":id, "workflow_revision":revision,
        "targets":[{"connection_id":connection["items"][0]["connection_id"],"revision":1}],
        "parameters":{"section":"system"}});
    Ok((client, request))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_invalid_publication_is_atomic_and_private_variables_stay_unresolved()
-> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, mut request) = setup().await?;
    let mut schema: Value = serde_json::from_str(PUBLICATION)?;
    for invalid in [
        json!({"type":"integer", "minimum":10,"maximum":1}),
        json!({"type":"string", "enum":["model"],"default":"other"}),
        json!({"type":"string", "max_length":2,"default":"long"}),
        json!({"type":"boolean", "enum":[true,true]}),
        json!({"type":"string", "enum":[]}),
        json!({"type":"integer", "default":null}),
    ] {
        schema["parameters"]["count"] = invalid;
        let publication = serde_json::from_value(schema.clone())?;
        assert!(
            workflow_catalog::set_publication("report", Some(&publication))
                .await
                .is_err()
        );
    }
    for invalid in [
        json!({"type":"string", "enum":null}),
        json!({"type":"integer", "minimum":null}),
    ] {
        schema["parameters"]["count"] = invalid;
        assert!(serde_json::from_value::<Publication>(schema.clone()).is_err());
    }
    assert_eq!(client.get(LIST).await[0]["workflow_revision"], 2);
    let publication = serde_json::from_str(PUBLICATION)?;
    let mut template = source();
    template["blocks"][0]["steps"][0]["run"]["command"] = json!("{{ connection.vars.secret }}");
    Content::TxWorkflow
        .update("report", &template.to_string())
        .await?;
    let (_, revision) = workflow_catalog::set_publication("report", Some(&publication)).await?;
    request["workflow_revision"] = json!(revision);
    let result = client.call("POST", PLAN, request, StatusCode::OK).await;
    assert_eq!(result["blockers"], json!(["missing_variable"]));
    assert!(result["trace_id"].as_str().unwrap().starts_with("trace_"));
    assert!(result["plan_id"].is_null());
    assert!(!result.to_string().contains("secret"));
    template["blocks"][0] = json!({"tx_block_template_name":"other"});
    Content::TxWorkflow
        .update("report", &template.to_string())
        .await?;
    assert!(
        workflow_catalog::set_publication("report", Some(&publication))
            .await
            .is_err()
    );
    assert_eq!(client.get(LIST).await, json!([]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_plan_is_authenticated_read_only_and_redacted() -> anyhow::Result<()> {
    use db::keyring_store::{mock_entry, with_test_keyring};
    use keyring_core::{Error, mock::Cred};

    let _guard = db::isolated_test_db();
    let (mut client, mut request) = setup().await?;
    let path = format!("{LIST}/{}", request["workflow_id"].as_str().unwrap());
    let cookie = std::mem::take(&mut client.cookie);
    for (method, route) in [("GET", LIST), ("GET", path.as_str()), ("POST", PLAN)] {
        let error = client
            .call(method, route, request.clone(), StatusCode::UNAUTHORIZED)
            .await;
        assert_eq!(error["code"], "unauthorized");
    }
    client.cookie = cookie;
    let list = client.get(LIST).await;
    let detail = client.get(&path).await;
    assert_eq!(list[0]["workflow_id"], request["workflow_id"]);
    assert!(list[0].get("parameters").is_none());
    assert_eq!(detail["parameters"]["count"]["maximum"], 5);
    assert_eq!(detail["max_targets"], 1);
    let entry = mock_entry();
    entry
        .as_any()
        .downcast_ref::<Cred>()
        .unwrap()
        .set_error(Error::NoStorageAccess("locked".into()));
    let plan = with_test_keyring(
        std::sync::Arc::clone(&entry),
        client.call("POST", PLAN, request.clone(), StatusCode::OK),
    )
    .await;
    assert!(matches!(
        entry.get_password(),
        Err(Error::NoStorageAccess(_))
    ));
    assert_eq!(plan["blockers"], json!([]), "{plan}");
    assert!(plan.get("trace_id").is_none());
    assert_eq!(
        plan["steps"],
        json!([{"block":1,"step_count":2,"fail_fast":true,"rollback_policy":"none"}])
    );
    assert_eq!(plan["can_submit"], false);
    client
        .submit(
            "preview",
            json!({"plan_id":plan["plan_id"]}),
            StatusCode::CONFLICT,
        )
        .await;
    assert!(plan["plan_id"].as_str().unwrap().starts_with("plan_"));
    let expiry = chrono::DateTime::parse_from_rfc3339(plan["expires_at"].as_str().unwrap())?;
    assert!((285..=300).contains(&(expiry.to_utc() - chrono::Utc::now()).num_seconds()));
    for response in [&list, &detail, &plan] {
        for marker in ["internal-", "private-", "opaque", "{{", "password_ref"] {
            assert!(!response.to_string().contains(marker));
        }
    }
    let other = Client::login()
        .await
        .call("POST", PLAN, request.clone(), StatusCode::OK)
        .await;
    assert_ne!(other["plan_id"], plan["plan_id"]);
    request["parameters"]["include_model"] = json!(false);
    let changed = client.call("POST", PLAN, request, StatusCode::OK).await;
    assert_eq!(changed["steps"][0]["step_count"], 1);
    assert_ne!(changed["plan_id"], plan["plan_id"]);
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM task_runs")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(tasks, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_publication_withdraws_edits_and_rejects_stale_versions() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = setup().await?;
    let publication = serde_json::from_str(PUBLICATION)?;
    let (id, revision) = workflow_catalog::set_publication("report", Some(&publication)).await?;
    assert_eq!(revision, 2);
    Content::TxWorkflow
        .update("report", &source().to_string())
        .await?;
    assert_eq!(client.get(LIST).await[0]["workflow_revision"], 2);
    let mut edited = source();
    edited["name"] = json!("changed");
    client
        .call(
            "PUT",
            "/api/tx-workflow-templates/report",
            json!({"content":edited.to_string()}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(client.get(LIST).await, json!([]));
    client
        .call(
            "GET",
            &format!("{LIST}/{id}"),
            Value::Null,
            StatusCode::NOT_FOUND,
        )
        .await;
    client
        .call("POST", PLAN, request.clone(), StatusCode::NOT_FOUND)
        .await;
    assert_eq!(
        workflow_catalog::set_publication("report", Some(&publication)).await?,
        (id.clone(), 4)
    );
    let stale = client
        .call("POST", PLAN, request, StatusCode::CONFLICT)
        .await;
    assert_eq!(stale["code"], "plan_stale");
    assert_eq!(
        workflow_catalog::set_publication("report", None).await?,
        (id, 5)
    );
    assert_eq!(client.get(LIST).await, json!([]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_plan_rejects_invalid_inputs_and_blocks_unavailable_targets() -> anyhow::Result<()>
{
    let _guard = db::isolated_test_db();
    let (client, request) = setup().await?;
    for params in [
        json!({}),
        json!({"section":"private-value"}),
        json!({"section":"model","count":6}),
        json!({"section":"model","include_model":"false"}),
        json!({"private-value":true}),
    ] {
        let mut invalid = request.clone();
        invalid["parameters"] = params;
        let error = client
            .call("POST", PLAN, invalid, StatusCode::UNPROCESSABLE_ENTITY)
            .await;
        assert_eq!(error["code"], "invalid_parameters");
        assert!(!error.to_string().contains("private-value"));
        assert!(error["trace_id"].is_string());
    }
    let mut invalid = request.clone();
    invalid["targets"] = json!([]);
    client
        .call("POST", PLAN, invalid, StatusCode::UNPROCESSABLE_ENTITY)
        .await;
    let mut invalid = request.clone();
    invalid["targets"][0]["revision"] = json!(2);
    client
        .call("POST", PLAN, invalid, StatusCode::CONFLICT)
        .await;
    let mut invalid = request.clone();
    invalid["targets"][0]["connection_id"] = json!("unknown");
    client
        .call("POST", PLAN, invalid, StatusCode::NOT_FOUND)
        .await;
    let mut invalid = request.clone();
    invalid["workflow"] = source();
    client
        .call("POST", PLAN, invalid, StatusCode::UNPROCESSABLE_ENTITY)
        .await;
    db::command_blacklist::add_pattern("internal-model").await?;
    let blocked = client
        .call("POST", PLAN, request.clone(), StatusCode::OK)
        .await;
    assert_eq!(blocked["blockers"], json!(["execution_policy_denied"]));
    assert!(blocked["trace_id"].as_str().unwrap().starts_with("trace_"));
    assert!(!blocked.to_string().contains("internal-model"));
    sqlx::query("UPDATE connections SET enabled=0, credential_id=NULL, port=NULL")
        .execute(db::pool())
        .await?;
    let plan = client.call("POST", PLAN, request, StatusCode::OK).await;
    assert_eq!(
        plan["blockers"],
        json!([
            "target_disabled",
            "incomplete_endpoint",
            "credential_unavailable"
        ])
    );
    assert!(plan["plan_id"].is_null() && plan["expires_at"].is_null());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_preview_reports_only_safe_failure_categories() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, mut request) = setup().await?;
    let publication = serde_json::from_str(PUBLICATION)?;
    let mut traces = std::collections::HashSet::new();
    for (condition, command, code) in [
        ("vars.private_flag", "internal-command", "missing_variable"),
        ("vars.section", "internal-command", "invalid_control"),
        (
            "true",
            "{{ vars.section | unknown_filter }}",
            "invalid_template",
        ),
        ("true", "{{ '' }}", "invalid_workflow"),
    ] {
        let mut template = source();
        let choice = &mut template["blocks"][0]["steps"][1];
        choice["condition"] = json!(condition);
        choice["then"][0]["run"]["command"] = json!(command);
        Content::TxWorkflow
            .update("report", &template.to_string())
            .await?;
        let (_, revision) = workflow_catalog::set_publication("report", Some(&publication)).await?;
        request["workflow_revision"] = json!(revision);
        let response = client
            .call("POST", PLAN, request.clone(), StatusCode::OK)
            .await;
        assert_eq!(response["blockers"], json!([code]));
        assert!(response["plan_id"].is_null());
        assert!(traces.insert(response["trace_id"].as_str().unwrap().to_owned()));
        for marker in [
            "private_flag",
            "internal-",
            "unknown_filter",
            "vars.section",
        ] {
            assert!(!response.to_string().contains(marker));
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_metadata_does_not_depend_on_reading_the_body() -> anyhow::Result<()> {
    let _guard = db::isolated_test_db();
    let (client, request) = setup().await?;
    sqlx::raw_sql(
        "DROP TRIGGER withdraw_edited_workflow;
        UPDATE tx_workflow_templates SET content = X'FF';",
    )
    .execute(db::pool())
    .await?;
    let path = format!("{LIST}/{}", request["workflow_id"].as_str().unwrap());
    assert_eq!(client.get(&path).await["name"], "report");
    assert_eq!(client.get(LIST).await[0]["name"], "report");
    let error = client
        .call("POST", PLAN, request, StatusCode::INTERNAL_SERVER_ERROR)
        .await;
    assert_eq!(error["code"], "workflow_read_failed");
    Ok(())
}
