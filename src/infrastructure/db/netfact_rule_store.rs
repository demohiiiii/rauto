//! Persisted selectors evaluated against a consistent SQLite inventory snapshot.
use super::{netfact_store::PreparedDelivery, pool};
use crate::domain::netfact::{
    Binding,
    rules::{
        BindingDevice, BindingRule, BindingRulePreview, BindingRuleView, analyze, analyze_compiled,
    },
};
use anyhow::{Result, bail};
use sqlx::{Row, Sqlite, Transaction};

async fn rules(tx: &mut Transaction<'_, Sqlite>) -> Result<Vec<BindingRule>> {
    let rows =
        sqlx::query("SELECT config_json,enabled FROM netfact_binding_rules ORDER BY sink_id,id")
            .fetch_all(&mut **tx)
            .await?;
    rows.into_iter()
        .map(|row| {
            let mut rule: BindingRule = serde_json::from_str(&row.get::<String, _>("config_json"))?;
            rule.enabled = row.get("enabled");
            Ok(rule)
        })
        .collect()
}

async fn explicit_bindings(tx: &mut Transaction<'_, Sqlite>) -> Result<Vec<Binding>> {
    let rows = sqlx::query("SELECT config_json,enabled FROM netfact_bindings")
        .fetch_all(&mut **tx)
        .await?;
    rows.into_iter()
        .map(|row| {
            let mut binding: Binding = serde_json::from_str(&row.get::<String, _>("config_json"))?;
            binding.enabled = row.get("enabled");
            Ok(binding)
        })
        .collect()
}

async fn devices(
    tx: &mut Transaction<'_, Sqlite>,
    name: Option<&str>,
) -> Result<Vec<BindingDevice>> {
    let rows = sqlx::query(
        "SELECT c.name,c.host,c.device_profile,c.device_model,c.software_version,c.serial_number,c.enabled,c.labels_json,c.vars_json,(SELECT json_group_array(group_name) FROM (SELECT group_name FROM inventory_group_members WHERE connection_name=c.name ORDER BY group_name)) AS groups_json FROM connections c WHERE (? IS NULL OR c.name=?) ORDER BY c.name",
    ).bind(name).bind(name).fetch_all(&mut **tx).await?;
    rows.into_iter()
        .map(|row| {
            let profile: Option<String> = row.get("device_profile");
            let vars: serde_json::Value = serde_json::from_str(&row.get::<String, _>("vars_json"))?;
            let vendor = vars
                .get("vendor")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|vendor| !vendor.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    let name =
                        crate::domain::device::canonical_builtin_profile_name(profile.as_deref()?)?;
                    rneter::templates::template_metadata(name)
                        .ok()
                        .map(|metadata| metadata.vendor)
                });
            Ok(BindingDevice {
                connection_name: row.get("name"),
                profile,
                vendor,
                device_model: row.get("device_model"),
                software_version: row.get("software_version"),
                serial_number: row.get("serial_number"),
                groups: serde_json::from_str(&row.get::<String, _>("groups_json"))?,
                labels: serde_json::from_str(&row.get::<String, _>("labels_json"))?,
                enabled: row.get("enabled"),
                host: row.get("host"),
            })
        })
        .collect()
}

pub async fn list(sink_id: Option<&str>) -> Result<Vec<BindingRuleView>> {
    let mut tx = pool().begin().await?;
    let rules = rules(&mut tx).await?;
    let devices = devices(&mut tx, None).await?;
    let bindings = explicit_bindings(&mut tx).await?;
    // Compile once per snapshot; listing many rules must not recompile every pair.
    let compiled = rules
        .iter()
        .map(|rule| Ok((rule, rule.selector.compile()?)))
        .collect::<Result<Vec<_>>>()?;
    compiled
        .iter()
        .filter(|(rule, _)| sink_id.is_none_or(|id| rule.sink_id == id))
        .map(|(rule, selector)| {
            let preview = analyze_compiled(rule, selector, &devices, &compiled, &bindings);
            Ok(BindingRuleView {
                rule: (*rule).clone(),
                matched_count: preview.matched_count,
                effective_count: preview.effective_count,
                conflict_count: preview.conflict_count,
            })
        })
        .collect()
}

pub async fn preview(rule: &BindingRule) -> Result<BindingRulePreview> {
    rule.validate()?;
    let mut tx = pool().begin().await?;
    analyze(
        rule,
        &devices(&mut tx, None).await?,
        &rules(&mut tx).await?,
        &explicit_bindings(&mut tx).await?,
    )
}

pub async fn upsert(rule: BindingRule) -> Result<BindingRuleView> {
    rule.validate()?;
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("SELECT id FROM netfact_sinks WHERE id=? AND enabled=1")
        .bind(&rule.sink_id)
        .fetch_one(&mut *tx)
        .await?;
    let rules = rules(&mut tx).await?;
    if rules
        .iter()
        .filter(|other| other.sink_id == rule.sink_id)
        .count()
        >= 256
        && !rules
            .iter()
            .any(|other| other.sink_id == rule.sink_id && other.id == rule.id)
    {
        bail!("a netfact sink supports at most 256 binding rules");
    }
    let preview = analyze(
        &rule,
        &devices(&mut tx, None).await?,
        &rules,
        &explicit_bindings(&mut tx).await?,
    )?;
    if preview.conflict_count > 0 {
        bail!(
            "binding rule conflicts on {} device(s); preview matches and remove overlapping rules or device IDs",
            preview.conflict_count
        );
    }
    sqlx::query("INSERT INTO netfact_binding_rules(sink_id,id,kind,config_json,enabled) VALUES(?,?,?,?,?) ON CONFLICT(sink_id,id) DO UPDATE SET kind=excluded.kind,config_json=excluded.config_json,enabled=excluded.enabled")
        .bind(&rule.sink_id).bind(&rule.id).bind(&rule.kind).bind(serde_json::to_string(&rule)?).bind(rule.enabled)
        .execute(&mut *tx).await?;
    super::schedule_store::sync_collection_plan(
        &mut tx,
        &super::schedule_store::rule_owner(&rule.sink_id, &rule.id),
        rule.timer_id.as_deref(),
        rule.enabled,
        crate::domain::scheduling::ScheduledAction::NetfactCollect {
            sink_id: rule.sink_id.clone(),
            target: crate::domain::scheduling::NetfactCollectionTarget::Rule {
                id: rule.id.clone(),
            },
        },
    )
    .await?;
    tx.commit().await?;
    Ok(BindingRuleView {
        rule,
        matched_count: preview.matched_count,
        effective_count: preview.effective_count,
        conflict_count: preview.conflict_count,
    })
}

pub async fn disable(sink_id: &str, id: &str) -> Result<bool> {
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query("UPDATE netfact_binding_rules SET enabled=0,config_json=json_set(config_json,'$.enabled',json('false')) WHERE sink_id=? AND id=?")
        .bind(sink_id).bind(id).execute(&mut *tx).await?.rows_affected()==1;
    let owner = super::schedule_store::rule_owner(sink_id, id);
    sqlx::query("UPDATE schedules SET enabled=0,next_run_at_ms=NULL WHERE owner_key=?")
        .bind(&owner)
        .execute(&mut *tx)
        .await?;
    if let Some(id) = sqlx::query_scalar::<_, String>("SELECT id FROM schedules WHERE owner_key=?")
        .bind(owner)
        .fetch_optional(&mut *tx)
        .await?
    {
        super::schedule_store::cancel_queued(&mut tx, &id).await?;
    }
    tx.commit().await?;
    Ok(changed)
}

/// Resolve current effective members. Explicit overrides and conflicting rules never execute.
#[cfg(any(feature = "server", test))]
pub async fn scheduled_connections(
    sink_id: &str,
    rule_id: &str,
    timer_id: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let mut tx = pool().begin().await?;
    let rules = rules(&mut tx).await?;
    let Some(rule) = rules.iter().find(|rule| {
        rule.sink_id == sink_id
            && rule.id == rule_id
            && rule.enabled
            && rule.timer_id.as_deref() == timer_id
    }) else {
        bail!("enabled binding rule required");
    };
    let bindings = explicit_bindings(&mut tx).await?;
    let compiled = rules
        .iter()
        .map(|other| Ok((other, other.selector.compile()?)))
        .collect::<Result<Vec<_>>>()?;
    let selector = rule.selector.compile()?;
    let mut targets = Vec::new();
    for device in devices(&mut tx, None).await? {
        let preview = analyze_compiled(
            rule,
            &selector,
            std::slice::from_ref(&device),
            &compiled,
            &bindings,
        );
        if preview.conflict_count > 0 {
            bail!(
                "binding rule has conflicting devices; resolve conflicts before scheduled collection"
            );
        }
        if preview.effective_count > 0 {
            targets.push((device.connection_name, rule.kind.clone()));
        }
    }
    Ok(targets)
}

/// Remove an explicit mapping or opt-out without touching immutable delivery evidence.
pub async fn inherit(sink_id: &str, connection: &str, kind: &str) -> Result<bool> {
    let mut tx = pool().begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(
        "DELETE FROM netfact_bindings WHERE sink_id=? AND connection_name=? AND kind=?",
    )
    .bind(sink_id)
    .bind(connection)
    .bind(kind)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        super::schedule_store::detach_collection_plan(
            &mut tx,
            &super::schedule_store::binding_owner(sink_id, connection, kind),
        )
        .await?;
        let devices = devices(&mut tx, Some(connection)).await?;
        let rules = rules(&mut tx).await?;
        let bindings = explicit_bindings(&mut tx).await?;
        for rule in rules
            .iter()
            .filter(|rule| rule.enabled && rule.sink_id == sink_id && rule.kind == kind)
        {
            if analyze(rule, &devices, &rules, &bindings)?.conflict_count > 0 {
                bail!("cannot inherit rules while this device has conflicting rules or device IDs");
            }
        }
    }
    tx.commit().await?;
    Ok(changed)
}

/// Protect the device writer invariant when an explicit mapping shadows an inherited ID.
pub(crate) async fn check_explicit_writer(
    tx: &mut Transaction<'_, Sqlite>,
    binding: &Binding,
) -> Result<()> {
    if !binding.enabled {
        return Ok(());
    }
    let peers = identity_peers(tx, binding).await?;
    if peers.iter().any(|other| {
        (other.connection_name != binding.connection_name || other.kind != binding.kind)
            && binding.identity_conflicts_with(other)
    }) {
        bail!("collection items must share one connection identity");
    }
    let mut names = Vec::new();
    if binding.is_dataset()
        && (binding.connection_id != binding.connection_name
            || binding.device_id != binding.connection_name)
    {
        names.push(binding.connection_name.as_str());
    }
    if binding.device_id != binding.connection_name {
        names.push(binding.device_id.as_str());
    }
    for name in names {
        if peers
            .iter()
            .any(|peer| peer.connection_name == name && !peer.is_dataset())
        {
            continue;
        }
        let Some(device) = devices(tx, Some(name)).await?.pop() else {
            continue;
        };
        let selectors = sqlx::query_scalar::<_, String>(
            "SELECT config_json FROM netfact_binding_rules WHERE sink_id=? AND enabled=1",
        )
        .bind(&binding.sink_id)
        .fetch_all(&mut **tx)
        .await?;
        for json in selectors {
            let rule: BindingRule = serde_json::from_str(&json)?;
            if binding.identity_conflicts_with(&rule.binding_for(name))
                && rule.selector.compile()?.matches(&device)
            {
                bail!(
                    "collection identity conflicts with inherited rule '{}' on '{name}'",
                    rule.id
                );
            }
        }
    }
    Ok(())
}

async fn identity_peers(
    tx: &mut Transaction<'_, Sqlite>,
    binding: &Binding,
) -> Result<Vec<Binding>> {
    let rows = sqlx::query("SELECT config_json,enabled FROM netfact_bindings WHERE sink_id=? AND (connection_name IN (?,?) OR json_extract(config_json,'$.device_id')=?)")
        .bind(&binding.sink_id).bind(&binding.connection_name).bind(&binding.device_id).bind(&binding.device_id)
        .fetch_all(&mut **tx).await?;
    rows.into_iter()
        .map(|row| {
            let mut peer: Binding = serde_json::from_str(row.try_get("config_json")?)?;
            peer.enabled = row.try_get("enabled")?;
            Ok(peer)
        })
        .collect()
}

pub(crate) async fn validate_collection(
    tx: &mut Transaction<'_, Sqlite>,
    binding: &Binding,
    profile: &str,
    normalizer: &crate::domain::netfact::normalization::Normalizer,
) -> Result<()> {
    normalizer.validate_collection(&binding.kind)?;
    if let Some(dataset_id) = &normalizer.dataset_id {
        let peers: Vec<(String,)> = sqlx::query_as("SELECT config_json FROM netfact_bindings WHERE sink_id=? AND connection_name=? AND kind<>? AND enabled=1")
            .bind(&binding.sink_id).bind(&binding.connection_name).bind(&binding.kind)
            .fetch_all(&mut **tx).await?;
        for (json,) in peers {
            let peer: Binding = serde_json::from_str(&json)?;
            let other = super::netfact_normalizer_store::resolve(tx, profile, &peer.format).await?;
            if other.dataset_id.as_ref() == Some(dataset_id) {
                bail!(
                    "collection '{}' already writes dataset '{}' for this device",
                    peer.kind,
                    dataset_id
                );
            }
        }
    }
    Ok(())
}

pub(crate) async fn resolve(
    tx: &mut Transaction<'_, Sqlite>,
    connection: &str,
    kind: &str,
) -> Result<Vec<PreparedDelivery>> {
    let sinks = sqlx::query("SELECT id,session_id FROM netfact_sinks WHERE enabled=1 ORDER BY id")
        .fetch_all(&mut **tx)
        .await?;
    let mut result = Vec::new();
    for sink in sinks {
        let sink_id: String = sink.get("id");
        let explicit = sqlx::query("SELECT config_json,enabled FROM netfact_bindings WHERE sink_id=? AND connection_name=? AND kind=?")
            .bind(&sink_id).bind(connection).bind(kind).fetch_optional(&mut **tx).await?;
        let (binding, rule) = if let Some(row) = explicit {
            if !row.get::<bool, _>("enabled") {
                continue;
            }
            let binding: Binding = serde_json::from_str(row.try_get("config_json")?)?;
            check_explicit_writer(tx, &binding).await?;
            (binding, None)
        } else {
            let rows = sqlx::query("SELECT config_json FROM netfact_binding_rules WHERE sink_id=? AND kind=? AND enabled=1 ORDER BY id")
                .bind(&sink_id).bind(kind).fetch_all(&mut **tx).await?;
            if rows.is_empty() {
                continue;
            }
            let Some(device) = devices(tx, Some(connection)).await?.pop() else {
                continue;
            };
            let mut matches = Vec::new();
            for row in rows {
                let rule: BindingRule = serde_json::from_str(&row.get::<String, _>("config_json"))?;
                if rule.selector.compile()?.matches(&device) {
                    matches.push(rule);
                }
            }
            if matches.len() > 1 {
                bail!(
                    "connection '{connection}' matches overlapping netfact binding rules: {}",
                    matches
                        .iter()
                        .map(|rule| rule.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            let Some(rule) = matches.pop() else {
                continue;
            };
            let binding = rule.binding_for(connection);
            if identity_peers(tx, &binding)
                .await?
                .iter()
                .any(|peer| binding.identity_conflicts_with(peer))
            {
                bail!(
                    "netfact inherited device ID '{}' has another active writer",
                    binding.device_id
                );
            }
            (binding, Some(rule))
        };
        let profile: Option<(Option<String>,)> =
            sqlx::query_as("SELECT device_profile FROM connections WHERE name=?")
                .bind(connection)
                .fetch_optional(&mut **tx)
                .await?;
        let profile = profile.and_then(|(profile,)| profile).ok_or_else(|| {
            anyhow::anyhow!(
                "netfact delivery requires a saved connection with a concrete device profile"
            )
        })?;
        let normalizer =
            super::netfact_normalizer_store::resolve(tx, &profile, &binding.format).await?;
        validate_collection(tx, &binding, &profile, &normalizer).await?;
        result.push(PreparedDelivery {
            normalizer,
            binding,
            rule,
            session_id: sink.get::<Option<String>, _>("session_id").ok_or_else(|| {
                anyhow::anyhow!(
                    "netfact source session is not ready; wait for startup registration"
                )
            })?,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        device::NewDeviceConfigSnapshot,
        netfact::{Authentication, Sink, rules::BindingSelector},
    };
    use crate::infrastructure::db::{self, device_config_store, netfact_store as delivery};

    async fn setup() -> (db::TestDbPathGuard, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "rauto-binding-rules-{:016x}.db",
            rand::random::<u64>()
        ));
        let guard = db::override_test_db_path(path.clone());
        db::init().await.unwrap();
        delivery::initialize_sink(&Sink {
            id: "primary".into(),
            endpoint: "http://127.0.0.1:1".into(),
            space_id: "east".into(),
            auth: Some(Authentication::None {
                agent_id: "agent".into(),
            }),
            ca_file: None,
            server_name: None,
            allow_insecure: true,
            create_space: false,
            enabled: true,
            max_pending_reports: 10000,
            max_pending_bytes: 64 * 1024 * 1024,
        })
        .await
        .unwrap();
        let sink = delivery::sink("primary").await.unwrap();
        delivery::save_session(
            "primary",
            &sink.registration_id,
            "agent",
            "session",
            b"session",
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO connections(name,host,device_profile,device_model,software_version,labels_json,vars_json,created_at_ms,updated_at_ms) VALUES('edge','192.0.2.1','cisco_ios','C9300-48P','17.9.5','[\"prod\"]','{\"secret\":\"never-expose\"}',1,1),('other','192.0.2.2','cisco_ios','C9200','17.9.4','[\"lab\"]','{}',1,1)")
            .execute(pool()).await.unwrap();
        sqlx::query(
            "INSERT INTO inventory_groups(name,created_at_ms,updated_at_ms) VALUES('east',1,1)",
        )
        .execute(pool())
        .await
        .unwrap();
        sqlx::query("INSERT INTO inventory_group_members(group_name,connection_name,created_at_ms) VALUES('east','edge',1)").execute(pool()).await.unwrap();
        (guard, path)
    }

    async fn cleanup(guard: db::TestDbPathGuard, path: std::path::PathBuf) {
        db::close_test_db(&path).await;
        drop(guard);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    fn rule() -> BindingRule {
        BindingRule {
            timer_id: None,
            id: "east-cisco".into(),
            sink_id: "primary".into(),
            selector: BindingSelector {
                groups: vec!["east".into()],
                labels: vec!["prod".into()],
                vendor_regex: Some("(?i)^cisco$".into()),
                model_regex: Some("^C9[23]00".into()),
                version_regex: Some(r"^17\.9\.".into()),
            },
            format: "cisco-ios-running-config".into(),
            kind: "running".into(),
            enabled: true,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rule_timers_resolve_current_members_and_respect_explicit_opt_outs() {
        use super::super::timer_store;
        let (guard, path) = setup().await;
        let timer = timer_store::create(crate::domain::scheduling::TimerDefinition {
            name: "groups".into(),
            cron_expression: "* * * * *".into(),
            timezone: "UTC".into(),
            enabled: true,
        })
        .await
        .unwrap();
        let mut selected = rule();
        selected.timer_id = Some(timer.id.clone());
        upsert(selected).await.unwrap();
        assert_eq!(
            scheduled_connections("primary", "east-cisco", Some(&timer.id))
                .await
                .unwrap(),
            vec![("edge".into(), "running".into())]
        );
        assert!(
            scheduled_connections("primary", "east-cisco", Some("other-timer"))
                .await
                .is_err()
        );
        let mut opt_out = rule().binding_for("edge");
        opt_out.enabled = false;
        delivery::upsert_binding(opt_out).await.unwrap();
        assert!(
            scheduled_connections("primary", "east-cisco", Some(&timer.id))
                .await
                .unwrap()
                .is_empty()
        );
        inherit("primary", "edge", "running").await.unwrap();
        sqlx::query(r#"UPDATE connections SET labels_json='["prod"]' WHERE name='other'"#)
            .execute(pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO inventory_group_members VALUES('east','other',1)")
            .execute(pool())
            .await
            .unwrap();
        assert_eq!(
            scheduled_connections("primary", "east-cisco", Some(&timer.id))
                .await
                .unwrap()
                .len(),
            2
        );
        disable("primary", "east-cisco").await.unwrap();
        assert!(
            scheduled_connections("primary", "east-cisco", Some(&timer.id))
                .await
                .is_err()
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rules_follow_current_groups_labels_facts_and_vendor_without_exposing_variables() {
        let (guard, path) = setup().await;
        let saved = upsert(rule()).await.unwrap();
        assert_eq!((saved.matched_count, saved.effective_count), (1, 1));
        let preview = preview(&rule()).await.unwrap();
        let encoded = serde_json::to_string(&preview).unwrap();
        assert!(!encoded.contains("secret"));
        assert!(!encoded.contains("never-expose"));
        let routes = delivery::prepare_capture("edge", "running").await.unwrap();
        assert_eq!(routes[0].binding.device_id, "edge");
        assert_eq!(routes[0].binding.connection_id, "edge");
        assert_eq!(routes[0].rule.as_ref().unwrap().id, "east-cisco");
        sqlx::query("DELETE FROM inventory_group_members WHERE connection_name='edge'")
            .execute(pool())
            .await
            .unwrap();
        assert!(
            delivery::prepare_capture("edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("UPDATE connections SET labels_json='[\"prod\"]' WHERE name='other'")
            .execute(pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO inventory_group_members VALUES('east','other',1)")
            .execute(pool())
            .await
            .unwrap();
        assert_eq!(
            delivery::prepare_capture("other", "running")
                .await
                .unwrap()
                .len(),
            1
        );
        sqlx::query("UPDATE connections SET software_version=NULL WHERE name='other'")
            .execute(pool())
            .await
            .unwrap();
        assert!(
            delivery::prepare_capture("other", "running")
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("UPDATE connections SET software_version='17.9.4',vars_json='{\"vendor\":\"PrivateVendor\"}' WHERE name='other'").execute(pool()).await.unwrap();
        assert!(
            delivery::prepare_capture("other", "running")
                .await
                .unwrap()
                .is_empty()
        );
        let custom = BindingRule {
            timer_id: None,
            id: "private".into(),
            selector: BindingSelector {
                vendor_regex: Some("^PrivateVendor$".into()),
                ..Default::default()
            },
            ..rule()
        };
        upsert(custom).await.unwrap();
        assert_eq!(
            delivery::prepare_capture("other", "running").await.unwrap()[0]
                .rule
                .as_ref()
                .unwrap()
                .id,
            "private"
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn explicit_overrides_and_opt_outs_take_precedence_and_ids_have_one_writer() {
        let (guard, path) = setup().await;
        upsert(rule()).await.unwrap();
        let mut binding = rule().binding_for("other");
        binding.device_id = "edge".into();
        assert!(delivery::upsert_binding(binding.clone()).await.is_err());
        let explicit = Binding {
            device_id: "stable-device".into(),
            ..rule().binding_for("edge")
        };
        delivery::upsert_binding(explicit).await.unwrap();
        assert!(
            delivery::prepare_capture("edge", "running").await.unwrap()[0]
                .rule
                .is_none()
        );
        assert_eq!(list(None).await.unwrap()[0].effective_count, 0);
        delivery::disable_binding("primary", "edge", "running")
            .await
            .unwrap();
        assert!(
            delivery::prepare_capture("edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        let preview = preview(&rule()).await.unwrap();
        assert!(preview.devices[0].overridden);
        assert!(inherit("primary", "edge", "running").await.unwrap());
        assert!(
            delivery::prepare_capture("edge", "running").await.unwrap()[0]
                .rule
                .is_some()
        );
        let opt_out = Binding {
            enabled: false,
            ..rule().binding_for("edge")
        };
        delivery::upsert_binding(opt_out).await.unwrap();
        // Explicit opt-outs free that device ID for a different mapping.
        delivery::upsert_binding(binding.clone()).await.unwrap();
        assert!(inherit("primary", "edge", "running").await.is_err());
        assert!(
            delivery::prepare_capture("edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("DELETE FROM netfact_bindings WHERE connection_name='edge'")
            .execute(pool())
            .await
            .unwrap();
        assert!(delivery::prepare_capture("edge", "running").await.is_err());
        assert!(upsert(rule()).await.is_err());
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rule_and_dataset_must_share_identity_in_both_save_orders_and_after_relabeling() {
        let (guard, path) = setup().await;
        sqlx::query("UPDATE connections SET device_profile='huawei' WHERE name='edge'")
            .execute(pool())
            .await
            .unwrap();
        let mut running = rule();
        running.format = "huawei-vrp-running-config".into();
        running.selector = BindingSelector {
            labels: vec!["prod".into()],
            ..Default::default()
        };
        let mut route = Binding {
            kind: "route".into(),
            format: "huawei-vrp-ipv4-routes".into(),
            connection_id: "alternate".into(),
            ..running.binding_for("edge")
        };
        upsert(running.clone()).await.unwrap();
        assert!(delivery::upsert_binding(route.clone()).await.is_err());
        disable("primary", &running.id).await.unwrap();
        delivery::upsert_binding(route.clone()).await.unwrap();
        assert_eq!(preview(&running).await.unwrap().conflict_count, 1);
        assert!(upsert(running.clone()).await.is_err());
        running.selector.labels = vec!["new".into()];
        upsert(running.clone()).await.unwrap();
        sqlx::query("UPDATE connections SET labels_json='[\"new\"]' WHERE name='edge'")
            .execute(pool())
            .await
            .unwrap();
        for kind in ["running", "route"] {
            assert!(delivery::prepare_capture("edge", kind).await.is_err());
        }
        route.connection_id = "edge".into();
        route.device_id = "alternate".into();
        assert!(delivery::upsert_binding(route.clone()).await.is_err());
        route.device_id = "edge".into();
        delivery::upsert_binding(route).await.unwrap();
        assert_eq!(preview(&running).await.unwrap().effective_count, 1);
        for kind in ["running", "route"] {
            assert_eq!(
                delivery::prepare_capture("edge", kind).await.unwrap().len(),
                1
            );
        }
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn overlaps_are_rejected_on_save_and_detected_after_inventory_changes() {
        let (guard, path) = setup().await;
        upsert(rule()).await.unwrap();
        let mut other = BindingRule {
            timer_id: None,
            id: "lab".into(),
            selector: BindingSelector {
                labels: vec!["lab".into()],
                ..Default::default()
            },
            ..rule()
        };
        upsert(other.clone()).await.unwrap();
        other.selector.labels = vec!["prod".into()];
        assert_eq!(preview(&other).await.unwrap().conflict_count, 1);
        assert!(upsert(other).await.is_err());
        sqlx::query("UPDATE connections SET labels_json='[\"prod\",\"lab\"]' WHERE name='edge'")
            .execute(pool())
            .await
            .unwrap();
        let error = delivery::prepare_capture("edge", "running")
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("east-cisco") && error.contains("lab"));
        assert_eq!(list(None).await.unwrap()[0].conflict_count, 1);
        disable("primary", "lab").await.unwrap();
        assert_eq!(
            delivery::prepare_capture("edge", "running")
                .await
                .unwrap()
                .len(),
            1
        );
        cleanup(guard, path).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn inherited_delivery_is_atomic_and_rechecks_rule_changes_before_persisting() {
        let (guard, path) = setup().await;
        upsert(rule()).await.unwrap();
        let routes = delivery::prepare_capture("edge", "running").await.unwrap();
        fn capture(content: &str) -> NewDeviceConfigSnapshot<'_> {
            NewDeviceConfigSnapshot {
                schedule_run_id: None,
                connection_name: "edge",
                host: "192.0.2.1",
                profile: "cisco_ios",
                kind: "running",
                command: "show running-config",
                source: "manual",
                task_id: None,
                fetched_at_ms: 1,
                content,
                sha256: "hash",
            }
        }
        let (_, queued) = device_config_store::save_snapshot_with_delivery(
            capture("hostname edge\nend"),
            &routes,
        )
        .await
        .unwrap();
        assert_eq!(queued.len(), 1);
        disable("primary", "east-cisco").await.unwrap();
        assert!(
            device_config_store::save_snapshot_with_delivery(
                capture("hostname changed\nend"),
                &routes
            )
            .await
            .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM netfact_outbox")
            .fetch_one(pool())
            .await
            .unwrap();
        assert_eq!(count, 1);
        // The queued capture retains its resolved mapping after rule removal.
        let pending = delivery::pending("primary").await.unwrap();
        assert_eq!(
            pending[0].capture.as_ref().unwrap().binding.device_id,
            "edge"
        );
        assert!(
            delivery::prepare_capture("edge", "running")
                .await
                .unwrap()
                .is_empty()
        );
        cleanup(guard, path).await;
    }
}
