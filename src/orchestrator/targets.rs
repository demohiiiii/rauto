use super::{OrchestrationJob, OrchestrationTarget};
use crate::EffectiveConnection;
use crate::application::options::ConnectionDefaults;
use crate::config::connection_store::{list_connections_by_labels_any, require_connection};
use crate::config::inventory_store;
use crate::config::template_loader::DEFAULT_DEVICE_PROFILE;
use anyhow::{Result, anyhow};
use std::collections::{BTreeSet, HashSet};

pub(crate) async fn resolve_job_targets(
    stage_name: &str,
    job: &OrchestrationJob,
) -> Result<Vec<String>> {
    let mut targets = Vec::new();
    let mut seen_connections = HashSet::new();
    let job_label = job
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unnamed-job");
    let mut group_names = Vec::with_capacity(job.target_groups.len());
    for group_name in &job.target_groups {
        let normalized = group_name.trim();
        if normalized.is_empty() {
            return Err(anyhow!(
                "stage '{}' job '{}' has empty target_groups entry",
                stage_name,
                job_label
            ));
        }
        group_names.push(crate::domain::connection::normalize_simple_name(
            normalized,
        )?);
    }
    let groups = inventory_store::read_groups(Some(&group_names))
        .await
        .map_err(|_| anyhow!("Unable to resolve inventory groups"))?;
    for normalized in &group_names {
        if groups
            .binary_search_by(|group| group.name.cmp(normalized))
            .is_err()
        {
            return Err(anyhow!(
                "stage '{}' job '{}' references unknown device group '{}'",
                stage_name,
                job_label,
                normalized
            ));
        }
    }
    let members: BTreeSet<_> = groups.into_iter().flat_map(|group| group.hosts).collect();
    targets.extend(members);
    let tag_filters = job
        .target_tags
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| item.to_string())
        .collect::<Vec<_>>();
    if tag_filters.len() != job.target_tags.len() {
        return Err(anyhow!(
            "stage '{}' job '{}' has empty target_tags entry",
            stage_name,
            job_label
        ));
    }
    if !tag_filters.is_empty() {
        let by_tags = list_connections_by_labels_any(&tag_filters)
            .await
            .map_err(|_| {
                anyhow!(
                    "stage '{}' job '{}' failed to resolve target_tags",
                    stage_name,
                    job_label
                )
            })?;
        targets.extend(by_tags);
    }
    for connection_name in &job.targets {
        let normalized = connection_name.trim();
        if normalized.is_empty() {
            return Err(anyhow!(
                "stage '{}' job '{}' has empty targets entry",
                stage_name,
                job_label
            ));
        }
        targets.push(normalized.to_string());
    }
    targets.retain(|name| seen_connections.insert(name.clone()));
    Ok(targets)
}

pub(super) fn job_targets(job: &OrchestrationJob) -> Vec<OrchestrationTarget> {
    job.targets
        .iter()
        .map(|name| OrchestrationTarget {
            connection: Some(name.clone()),
            ..OrchestrationTarget::default()
        })
        .collect()
}

pub(crate) async fn resolve_target_connection(
    opts: &ConnectionDefaults,
    target: &OrchestrationTarget,
) -> Result<EffectiveConnection> {
    let saved = if let Some(name) = target.connection.as_ref().or(opts.connection.as_ref()) {
        Some(require_connection(name).await?)
    } else {
        None
    };

    let host = target
        .host
        .clone()
        .or_else(|| saved.as_ref().and_then(|s| s.host.clone()))
        .or_else(|| opts.host.clone())
        .ok_or_else(|| anyhow!("host is required (target.connection or target.host)"))?;
    let selected_id = target.credential_id.as_deref().or_else(|| {
        saved
            .as_ref()
            .and_then(|item| item.credential_id.as_deref())
    });
    let credential = crate::config::connection_resolver::resolve_authentication(
        selected_id,
        opts.credential.as_deref(),
        None,
    )
    .await?;
    let port = target
        .port
        .or_else(|| saved.as_ref().and_then(|s| s.port))
        .or(opts.port)
        .unwrap_or(22);
    let connect_timeout_secs = saved
        .as_ref()
        .and_then(|connection| connection.connect_timeout_secs);
    let device_profile = target
        .device_profile
        .clone()
        .or_else(|| saved.as_ref().and_then(|s| s.device_profile.clone()))
        .or_else(|| opts.device_profile.clone())
        .unwrap_or_else(|| DEFAULT_DEVICE_PROFILE.to_string());
    let ssh_security = target
        .ssh_security
        .or_else(|| saved.as_ref().and_then(|s| s.ssh_security))
        .or(opts.ssh_security)
        .unwrap_or_default();
    let linux_shell_flavor = target
        .linux_shell_flavor
        .or_else(|| saved.as_ref().and_then(|s| s.linux_shell_flavor))
        .or(opts.linux_shell_flavor);
    let output_encoding = saved
        .as_ref()
        .map(|connection| connection.output_encoding)
        .unwrap_or_default();
    let vars = saved
        .as_ref()
        .map(|s| s.vars.clone())
        .unwrap_or_else(|| serde_json::json!({}));
    let enable_password = credential.runtime_enable_password();

    Ok(EffectiveConnection {
        engine: opts.engine.clone(),
        saved: saved.map(Box::new),
        connection_name: target
            .connection
            .clone()
            .or_else(|| opts.connection.clone()),
        keep_alive: None,
        credential_id: Some(credential.id),
        host,
        username: credential.username,
        auth: credential.auth,
        password: credential.password,
        port,
        connect_timeout_secs,
        enable_password,
        ssh_security,
        linux_shell_flavor,
        output_encoding,
        device_profile,
        vars,
        force_autodetect: opts.force_autodetect,
        retry_policy: crate::manager_retry_policy(opts),
    })
}
