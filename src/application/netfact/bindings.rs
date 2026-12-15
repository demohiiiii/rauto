//! Binding management shared by the CLI and HTTP adapters.
use crate::config::{config_catalog, connection_store};
use crate::domain::netfact::{
    Binding, Sink,
    rules::{BindingRule, BindingRulePreview, BindingRuleView},
};
use crate::infrastructure::db::{netfact_rule_store, netfact_store};
use crate::interfaces::api::models::{NetfactBindingView, UpsertNetfactBindingRequest};
use anyhow::{Result, bail};

pub async fn list_rules(sink_id: Option<&str>) -> Result<Vec<BindingRuleView>> {
    netfact_rule_store::list(sink_id).await
}

pub async fn disable_rule(sink_id: &str, id: &str) -> Result<bool> {
    netfact_rule_store::disable(sink_id, id).await
}

pub async fn inherit(sink_id: &str, connection: &str, kind: &str) -> Result<bool> {
    netfact_rule_store::inherit(sink_id, connection, kind).await
}

#[cfg(feature = "cli")]
pub async fn configured_sink(id: &str) -> Result<Sink> {
    netfact_store::list_sinks()
        .await?
        .into_iter()
        .find(|sink| sink.id == id)
        .ok_or_else(|| anyhow::anyhow!(
            "netfact sink '{id}' is not active; start rauto web, serve or agent with --netfact-endpoint and --netfact-space first (use the same RAUTO_HOME)"
        ))
}

pub async fn list(sink_id: Option<&str>) -> Result<Vec<NetfactBindingView>> {
    let mut entries = Vec::new();
    for binding in netfact_store::list_bindings(sink_id).await? {
        entries.push(view(binding).await?);
    }
    Ok(entries)
}

pub async fn upsert(
    sink: &Sink,
    request: UpsertNetfactBindingRequest,
) -> Result<NetfactBindingView> {
    if request.sink_id != sink.id {
        bail!("binding must use the netfact sink selected at startup");
    }
    let binding = Binding {
        timer_id: request.timer_id,
        sink_id: request.sink_id,
        device_id: Binding::resolve_device_id(
            &request.connection_name,
            request.device_id.as_deref(),
        ),
        connection_id: request
            .connection_id
            .unwrap_or_else(|| request.connection_name.clone()),
        connection_name: request.connection_name,
        format: request.format,
        kind: request.kind,
        enabled: request.enabled,
    };
    view(netfact_store::upsert_binding(binding).await?).await
}

pub async fn disable(sink_id: &str, connection_name: &str, kind: &str) -> Result<bool> {
    netfact_store::disable_binding(sink_id, connection_name, kind).await
}

pub async fn upsert_rule(sink: &Sink, rule: BindingRule) -> Result<BindingRuleView> {
    if rule.sink_id != sink.id {
        bail!("binding rule must use the netfact sink selected at startup");
    }
    netfact_rule_store::upsert(rule).await
}

pub async fn preview_rule(sink: &Sink, rule: &BindingRule) -> Result<BindingRulePreview> {
    if rule.sink_id != sink.id {
        bail!("binding rule must use the netfact sink selected at startup");
    }
    netfact_rule_store::preview(rule).await
}

async fn view(binding: Binding) -> Result<NetfactBindingView> {
    let profile = connection_store::load_connection_raw(&binding.connection_name)
        .ok()
        .and_then(|connection| connection.device_profile);
    let resolved = profile
        .as_deref()
        .filter(|profile| *profile != "autodetect")
        .and_then(|profile| {
            if binding.is_dataset() {
                let platform = crate::config::show_catalog::platform_for_show(profile);
                crate::config::show_catalog::resolve_show_command(
                    &binding.kind,
                    platform.as_deref(),
                    profile,
                )
                .ok()
                .map(|command| (command.command, command.mode))
            } else {
                config_catalog::resolve_config_command(profile, &binding.kind)
                    .ok()
                    .map(|command| (command.command, command.mode))
            }
        });
    let dataset_id = if let Some(profile) = &profile {
        let mut tx = crate::infrastructure::db::pool().begin().await?;
        let result = crate::infrastructure::db::netfact_normalizer_store::resolve(
            &mut tx,
            profile,
            &binding.format,
        )
        .await
        .ok()
        .and_then(|n| n.dataset_id);
        tx.rollback().await?;
        result
    } else {
        None
    };
    Ok(NetfactBindingView {
        dataset_id,
        binding,
        profile,
        command: resolved.as_ref().map(|value| value.0.clone()),
        mode: resolved.and_then(|value| value.1),
    })
}
