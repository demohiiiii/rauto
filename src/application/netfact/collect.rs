//! Execute saved collection bindings through the existing execution services.
use crate::{
    application::{error::ApiError, execution, state::AppState},
    domain::netfact::{CaptureInput, QueuedDelivery},
    infrastructure::db::{
        self, netfact_normalizer_store,
        netfact_store::{self, PreparedDelivery},
    },
    interfaces::api::models::{
        ConfigFetchRequest, ConnectionRequest, ExecutionTargetOptions, ShowExecuteRequest,
    },
};
use anyhow::{Result, bail};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct CollectionPlan {
    pub run_id: Option<String>,
    prepared: Vec<PreparedDelivery>,
}

impl CollectionPlan {
    pub fn verify(&self, current: &[PreparedDelivery]) -> Result<()> {
        if self.prepared != current {
            bail!("collection binding changed while waiting for the device");
        }
        Ok(())
    }
}

pub async fn run(
    state: Arc<AppState>,
    sink_id: &str,
    connection: &str,
    kind: &str,
) -> Result<Vec<QueuedDelivery>, ApiError> {
    if state.netfact_sink().is_none_or(|sink| sink.id != sink_id) {
        return Err(ApiError::bad_request(
            "collection must use the sink selected at startup",
        ));
    }
    let prepared = netfact_store::prepare_capture(connection, kind)
        .await
        .map_err(super::request_error)?;
    if !prepared
        .iter()
        .any(|delivery| delivery.binding.sink_id == sink_id)
    {
        return Err(ApiError::bad_request("enabled collection binding required"));
    }
    execute(
        state,
        connection,
        kind,
        CollectionPlan {
            run_id: None,
            prepared,
        },
    )
    .await
}

async fn execute(
    state: Arc<AppState>,
    connection: &str,
    kind: &str,
    plan: CollectionPlan,
) -> Result<Vec<QueuedDelivery>, ApiError> {
    let target = ExecutionTargetOptions {
        connection: Some(ConnectionRequest {
            connection_name: Some(connection.to_owned()),
            ..Default::default()
        }),
        record_level: None,
    };
    if kind == "running" {
        let request = ConfigFetchRequest {
            kind: kind.to_owned(),
            include_normalized: false,
            retry: None,
            target,
            task: Default::default(),
        };
        let response = Box::pin(execution::execute_config_fetch_request(
            state,
            request,
            Some(plan),
        ))
        .await?;
        let data = response
            .data
            .ok_or_else(|| ApiError::internal("configuration collection failed"))?;
        if let Some(error) = data.target.error {
            return Err(ApiError::bad_request(error));
        }
        return Ok(data.target.netfact_deliveries);
    }
    let request = ShowExecuteRequest {
        object: kind.to_owned(),
        mode: None,
        no_parse: true,
        textfsm_strict_errors: false,
        retry: None,
        target,
        task: Default::default(),
    };
    let response = Box::pin(execution::execute_show_with_plan(
        state,
        request,
        Some(plan),
    ))
    .await?;
    let data = response
        .data
        .ok_or_else(|| ApiError::internal("show collection failed"))?;
    if !data.success {
        return Err(ApiError::bad_request(
            "show command failed; no dataset report was queued",
        ));
    }
    Ok(data.netfact_deliveries)
}

/// Automatic collections retain binding ownership and use the same durable outbox as manual work.
#[cfg(feature = "server")]
pub async fn run_scheduled(
    state: Arc<AppState>,
    sink_id: &str,
    target: &crate::domain::scheduling::NetfactCollectionTarget,
    timer_id: Option<&str>,
    run_id: &str,
) -> Result<Vec<QueuedDelivery>> {
    use crate::domain::scheduling::NetfactCollectionTarget;
    if state.netfact_sink().is_none_or(|sink| sink.id != sink_id) {
        bail!("collection must use the sink selected at startup");
    }
    let targets = match target {
        NetfactCollectionTarget::Device {
            connection_name,
            kind,
        } => vec![(connection_name.clone(), kind.clone())],
        NetfactCollectionTarget::Rule { id } => {
            crate::infrastructure::db::netfact_rule_store::scheduled_connections(
                sink_id, id, timer_id,
            )
            .await?
        }
    };
    let mut queued = Vec::new();
    let mut failures = Vec::new();
    for (connection, kind) in targets {
        if let Some(delivery) =
            netfact_store::scheduled_delivery(run_id, &connection, &kind, sink_id).await?
        {
            queued.push(delivery);
            continue;
        }
        let prepared = match netfact_store::prepare_capture(&connection, &kind).await {
            Ok(prepared) => prepared,
            Err(error) => {
                failures.push(format!("{connection}: {error}"));
                continue;
            }
        };
        let owns_binding = prepared.iter().any(|delivery| {
            delivery.binding.sink_id == sink_id
                && delivery.binding.timer_id.as_deref() == timer_id
                && match target {
                    NetfactCollectionTarget::Device { .. } => delivery.rule.is_none(),
                    NetfactCollectionTarget::Rule { id } => {
                        delivery.rule.as_ref().is_some_and(|rule| &rule.id == id)
                    }
                }
        });
        if !owns_binding {
            continue;
        }
        let plan = CollectionPlan {
            run_id: Some(run_id.to_owned()),
            prepared,
        };
        match execute(state.clone(), &connection, &kind, plan).await {
            Ok(deliveries)
                if deliveries
                    .iter()
                    .any(|delivery| delivery.sink_id == sink_id) =>
            {
                queued.extend(deliveries)
            }
            Ok(_) => failures.push(format!(
                "{connection}: collection completed without queueing its bound report"
            )),
            Err(error) => failures.push(format!("{connection}: {}", error.message)),
        }
    }
    if !failures.is_empty() {
        bail!(
            "{} collection(s) failed: {}",
            failures.len(),
            failures.into_iter().take(5).collect::<Vec<_>>().join("; ")
        );
    }
    Ok(queued)
}

pub async fn finish(
    input: &CaptureInput<'_>,
    prepared: &[PreparedDelivery],
) -> Result<Vec<QueuedDelivery>> {
    if prepared.is_empty() {
        return Ok(Vec::new());
    }
    let mut normalized = Vec::new();
    for delivery in prepared {
        if !delivery.binding.is_dataset() {
            bail!("show execution requires dataset delivery");
        }
        normalized.push(
            netfact_normalizer_store::convert(
                delivery.normalizer.clone(),
                input.profile.into(),
                delivery.binding.format.clone(),
                input.content.into(),
            )
            .await?,
        );
    }
    let capture_id = format!("collect-{:032x}", rand::random::<u128>());
    let mut tx = db::pool().begin_with("BEGIN IMMEDIATE").await?;
    let queued = netfact_store::enqueue_capture_in_transaction(
        &mut tx,
        input,
        &capture_id,
        prepared,
        &normalized,
    )
    .await?;
    tx.commit().await?;
    Ok(queued)
}
