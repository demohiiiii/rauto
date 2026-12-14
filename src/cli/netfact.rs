use crate::application::netfact::{bindings, delivery, normalizers};
use crate::cli::{
    NetfactCommands, NetfactDeliveryCommands, NetfactNormalizerCommands, NetfactRuleCommands,
};
use crate::domain::netfact::rules::{BindingRule, BindingSelector};
use crate::interfaces::api::models::UpsertNetfactBindingRequest;
use anyhow::{Result, bail};

async fn run_normalizer(command: NetfactNormalizerCommands) -> Result<()> {
    match command {
        NetfactNormalizerCommands::List => println!(
            "{}",
            serde_json::to_string_pretty(&normalizers::catalog().await?)?
        ),
        NetfactNormalizerCommands::Show { id, version } => {
            let definition = normalizers::get(&id, &version)
                .await?
                .ok_or_else(|| anyhow::anyhow!("normalizer version not found"))?;
            println!("{}", serde_json::to_string_pretty(&definition)?);
        }
        NetfactNormalizerCommands::Register { file } => {
            if std::fs::metadata(&file)?.len() > 1024 * 1024 {
                bail!("normalizer package exceeds 1 MiB");
            }
            let definition = serde_json::from_slice(&std::fs::read(file)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&normalizers::register(definition).await?)?
            );
        }
        NetfactNormalizerCommands::Bind {
            profile,
            format,
            normalizer_id,
            version,
        } => {
            let binding = crate::domain::netfact::normalization::NormalizerBinding {
                profile,
                format,
                normalizer_id,
                version,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&normalizers::bind(binding).await?)?
            );
        }
    }
    Ok(())
}

pub(crate) async fn run(command: NetfactCommands) -> Result<()> {
    match command {
        NetfactCommands::Collect { .. } => bail!("collection requires the execution runtime"),
        NetfactCommands::Normalizer(command) => run_normalizer(command).await?,
        NetfactCommands::Rule(command) => run_rule(command).await?,
        NetfactCommands::Inherit {
            connection_name,
            sink_id,
        } => {
            if !bindings::inherit(&sink_id, &connection_name, "running").await? {
                bail!("netfact binding not found");
            }
            println!("Connection '{connection_name}' now inherits matching rules");
        }
        NetfactCommands::Bindings { sink_id, json } => {
            let entries = bindings::list(sink_id.as_deref()).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else {
                println!(
                    "SINK\tCONNECTION\tDEVICE\tKIND\tDATASET\tENABLED\tFORMAT\tPROFILE\tCOMMAND\tMODE"
                );
                for entry in entries {
                    let binding = entry.binding;
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        binding.sink_id,
                        binding.connection_name,
                        binding.device_id,
                        binding.kind,
                        entry.dataset_id.as_deref().unwrap_or("-"),
                        binding.enabled,
                        binding.format,
                        entry.profile.as_deref().unwrap_or("-"),
                        entry.command.as_deref().unwrap_or("-"),
                        entry.mode.as_deref().unwrap_or("-")
                    );
                }
            }
        }
        NetfactCommands::Bind {
            connection_name,
            sink_id,
            device_id,
            connection_id,
            format,
            kind,
            timer_id,
            json,
        } => {
            let sink = bindings::configured_sink(&sink_id).await?;
            let entry = bindings::upsert(
                &sink,
                UpsertNetfactBindingRequest {
                    timer_id,
                    sink_id,
                    connection_name,
                    device_id,
                    connection_id,
                    format,
                    kind,
                    enabled: true,
                },
            )
            .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entry)?);
            } else {
                println!(
                    "Bound '{}' to device '{}' in sink '{}'",
                    entry.binding.connection_name, entry.binding.device_id, entry.binding.sink_id
                );
            }
        }
        NetfactCommands::Unbind {
            connection_name,
            kind,
            sink_id,
        } => {
            if !bindings::disable(&sink_id, &connection_name, &kind).await? {
                bail!("netfact binding not found");
            }
            println!("Disabled binding for '{connection_name}' in sink '{sink_id}'");
        }
        NetfactCommands::Status { json } => show_status(json).await?,
        NetfactCommands::Deliveries(command) => run_delivery(command).await?,
    }
    Ok(())
}

async fn show_status(json: bool) -> Result<()> {
    let entries = delivery::statuses()
        .await
        .map_err(|_| anyhow::anyhow!("failed to read delivery status"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
    } else {
        println!(
            "SINK\tSESSION\tPENDING REPORTS\tPENDING BYTES\tREASON\tLAST ACK (UTC)\tLAST PUBLISHED (UTC)"
        );
        for entry in entries {
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                entry.sink_id,
                entry.session_id.as_deref().unwrap_or("-"),
                entry.pending_reports,
                entry.pending_bytes,
                entry.reason.as_deref().unwrap_or("-"),
                format_status_time(entry.last_ack_at_ms),
                format_status_time(entry.last_published_at_ms)
            );
        }
    }
    Ok(())
}

async fn run_delivery(command: NetfactDeliveryCommands) -> Result<()> {
    match command {
        NetfactDeliveryCommands::List {
            sink_id,
            limit,
            blocked_only,
            json,
        } => {
            let entries = delivery::list(sink_id.as_deref(), limit, blocked_only)
                .await
                .map_err(|_| anyhow::anyhow!("failed to list netfact deliveries"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else {
                println!("ID\tSINK\tDEVICE\tSTATE\tREPORT\tREASON\tUPDATED (UTC)");
                for entry in entries {
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        entry.id,
                        entry.sink_id,
                        entry.device_id,
                        entry.state.as_str(),
                        entry.report_id.as_deref().unwrap_or("-"),
                        entry.reason.as_deref().unwrap_or("-"),
                        format_status_time(Some(entry.updated_at_ms)),
                    );
                }
            }
        }
        NetfactDeliveryCommands::Retry { id, sink_id } => {
            let delivery = delivery::retry(&sink_id, id)
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
            println!(
                "Retried delivery {} (state: {})",
                delivery.id,
                delivery.state.as_str()
            );
        }
        NetfactDeliveryCommands::Discard {
            id,
            sink_id,
            reason,
        } => {
            let delivery = delivery::discard(&sink_id, id, &reason)
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
            println!(
                "Discarded delivery {} (state: {})",
                delivery.id,
                delivery.state.as_str()
            );
        }
    }
    Ok(())
}

fn format_status_time(timestamp_ms: Option<i64>) -> String {
    timestamp_ms
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || "-".to_owned(),
            |time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
}

async fn run_rule(command: NetfactRuleCommands) -> Result<()> {
    match command {
        NetfactRuleCommands::List { sink_id, json } => {
            let rules = bindings::list_rules(sink_id.as_deref()).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rules)?);
            } else {
                println!("SINK\tRULE\tENABLED\tMATCHED\tEFFECTIVE\tCONFLICTS\tFORMAT");
                for entry in rules {
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        entry.rule.sink_id,
                        entry.rule.id,
                        entry.rule.enabled,
                        entry.matched_count,
                        entry.effective_count,
                        entry.conflict_count,
                        entry.rule.format
                    );
                }
            }
        }
        NetfactRuleCommands::Set {
            id,
            timer_id,
            sink_id,
            groups,
            labels,
            vendor_regex,
            model_regex,
            version_regex,
            format,
            preview,
            json,
        } => {
            let sink = bindings::configured_sink(&sink_id).await?;
            let rule = BindingRule {
                timer_id,
                id,
                sink_id,
                selector: BindingSelector {
                    groups,
                    labels,
                    vendor_regex,
                    model_regex,
                    version_regex,
                },
                format,
                kind: "running".into(),
                enabled: true,
            };
            if preview {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&bindings::preview_rule(&sink, &rule).await?)?
                );
            } else {
                let result = bindings::upsert_rule(&sink, rule).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    println!(
                        "Saved rule '{}': {} matched, {} effective",
                        result.rule.id, result.matched_count, result.effective_count
                    );
                }
            }
        }
        NetfactRuleCommands::Disable { id, sink_id } => {
            if !bindings::disable_rule(&sink_id, &id).await? {
                bail!("netfact binding rule not found");
            }
            println!("Disabled rule '{id}' in sink '{sink_id}'");
        }
    }
    Ok(())
}
