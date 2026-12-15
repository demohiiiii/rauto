use rauto::session::{
    RetryPolicy, RollbackPolicy, SessionRecordLevel, TxBlock, TxStep, TxWorkflow,
};
use rauto::tx_operation::command;
use rauto::{ConnectError, Engine, InvalidConcurrency, Renderer};
use rneter::testkit::{DevicePersona, FakeSshDevice};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

#[test]
fn rejects_invalid_concurrency_without_a_runtime() {
    for limit in [0, usize::MAX] {
        assert_eq!(
            Engine::builder().max_concurrency(limit).build().err(),
            Some(InvalidConcurrency(limit))
        );
    }
}

#[tokio::test]
async fn clones_share_limits_and_new_engines_are_independent() -> anyhow::Result<()> {
    let engine = Engine::builder().max_concurrency(1).build()?;
    let clone = engine.clone();
    let first = engine.acquire("router", 22).await;
    assert!(
        timeout(Duration::from_millis(30), clone.acquire("other", 22))
            .await
            .is_err()
    );
    let other = timeout(
        Duration::from_secs(1),
        Engine::default().acquire("router", 22),
    )
    .await?;
    drop(first);
    let next = timeout(Duration::from_secs(1), clone.acquire("other", 22)).await?;
    drop((next, other));
    Ok(())
}

#[tokio::test]
async fn render_then_execute_and_record_without_application_state() -> anyhow::Result<()> {
    let device = FakeSshDevice::spawn(DevicePersona::builtin("linux")?).await?;
    let engine = Engine::default();
    let renderer = Renderer::new();
    let template = command("User", "uname {{ flags }}\nhostname", Some(10));
    assert!(matches!(
        renderer.render_flow(template.clone(), json!({})),
        Err(rauto::RenderError::Inline(_))
    ));
    assert!(device.received_commands().is_empty());
    let flow = renderer.render_flow(template, json!({"flags":"-a"}))?;
    let session = engine
        .connect(
            device.connection_request()?,
            device.execution_context(),
            Some(SessionRecordLevel::KeyEventsOnly),
        )
        .await?;
    let failure = session
        .execute_flow_detailed(flow.clone().with_max_steps(1))
        .await
        .unwrap_err();
    assert_eq!(failure.partial_output().steps.len(), 1);
    let result = session.execute_flow(flow).await?;
    assert!(result.success);
    assert_eq!(result.outputs.len(), 2);
    assert!(result.outputs[0].content.contains("Linux debian"));
    assert!(session.recording_jsonl()?.unwrap().contains("hostname"));
    assert!(
        timeout(
            Duration::from_millis(30),
            engine.clone().acquire("127.0.0.1", device.port())
        )
        .await
        .is_err()
    );
    drop(session);
    assert_eq!(Engine::default().close_all().await?, 0);
    assert_eq!(engine.clone().close_all().await?, 1);
    assert_eq!(engine.close_all().await?, 0);
    Ok(())
}

#[tokio::test]
async fn invalid_inputs_fail_before_waiting_for_the_device() -> anyhow::Result<()> {
    let device = FakeSshDevice::spawn(DevicePersona::builtin("linux")?).await?;
    let engine = Engine::default();
    let request = device.connection_request()?;
    let _lease = engine.acquire(&request.addr, request.port).await;
    let policy = RetryPolicy::new(1).with_backoff(Duration::from_secs(1), Duration::ZERO);
    let connect = engine.connect(
        request.clone(),
        device.execution_context().with_retry_policy(policy),
        None,
    );
    assert!(matches!(
        timeout(Duration::from_secs(1), connect).await?,
        Err(ConnectError::InvalidRetryPolicy(_))
    ));
    let workflow = TxWorkflow {
        name: "empty".into(),
        blocks: Vec::new(),
        fail_fast: true,
    };
    assert!(
        timeout(
            Duration::from_secs(1),
            engine.execute_workflow(request, device.execution_context(), workflow)
        )
        .await?
        .is_err()
    );
    assert!(device.received_commands().is_empty());
    Ok(())
}

#[tokio::test]
async fn command_and_transaction_use_one_engine() -> anyhow::Result<()> {
    let device = FakeSshDevice::spawn(DevicePersona::builtin("linux")?).await?;
    let engine = Engine::default();
    let output = engine
        .execute(
            device.connection_request()?,
            device.execution_context(),
            command("User", "uname -a", None),
        )
        .await?;
    assert!(output.success);
    let step = TxStep::new(command("User", "hostname", None));
    let block = TxBlock::from_steps("inspect", [step], RollbackPolicy::None)?;
    let workflow = TxWorkflow {
        name: "inventory".into(),
        blocks: vec![block],
        fail_fast: true,
    };
    let result = engine
        .execute_workflow(
            device.connection_request()?,
            device.execution_context(),
            workflow,
        )
        .await?;
    assert!(result.committed);
    assert_eq!(device.received_commands(), ["uname -a", "hostname"]);
    engine.close_all().await?;
    Ok(())
}
