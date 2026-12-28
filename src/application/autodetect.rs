use crate::application::connection::EffectiveConnection;
use crate::config::autodetect_cache;
use crate::config::linux_shell::LinuxShellFlavor;
use crate::config::template_loader;
use anyhow::Result;
use rneter::session::{ConnectionMode, DetectRequest, ExecutionContext};
use rneter::templates::DetectConnectPolicy;
use tracing::{info, warn};

pub(super) enum ProfileResolution {
    Known,
    Connected,
}

pub(super) async fn resolve_connection_profile(
    conn: &mut EffectiveConnection,
    context: ExecutionContext,
) -> Result<ProfileResolution> {
    if !template_loader::is_autodetect_profile_name(&conn.device_profile) {
        return Ok(ProfileResolution::Known);
    }

    let host = conn.host.as_str();
    let port = conn.port;
    if conn.force_autodetect {
        info!("Bypassing autodetect cache and reprobe requested for {host}:{port}");
    } else {
        match autodetect_cache::load_cached_profile(host, port).await {
            Ok(Some(profile)) => {
                info!("Reusing cached autodetected device profile '{profile}' for {host}:{port}");
                // Older cache entries only contain the profile. Reprobe Linux
                // targets without an explicit shell so fish is handled correctly.
                if !profile.eq_ignore_ascii_case("linux") || conn.linux_shell_flavor.is_some() {
                    conn.device_profile = profile;
                    return Ok(ProfileResolution::Known);
                }
                info!(
                    "Cached Linux profile for {host}:{port} has no shell flavor; reprobing shell"
                );
            }
            Ok(None) => {}
            Err(err) => warn!("failed to load autodetect cache for {host}:{port}: {err}"),
        }
    }

    let request = DetectRequest::new_with_auth(
        conn.username.clone(),
        conn.host.clone(),
        port,
        conn.auth.clone(),
    )
    .with_output_encoding(conn.output_encoding.to_text_encoding());
    let mut templates = template_loader::autodetect_template_definitions().await?;
    let enable_password = match context.connection_mode {
        ConnectionMode::Pooled => conn.enable_password.clone(),
        ConnectionMode::OneShot => {
            for template in &mut templates {
                template.handler_config.hooks = Default::default();
            }
            None
        }
    };
    let _lease = conn.engine.acquire(host, port).await;
    let connected = conn
        .engine
        .manager
        .autodetect_and_connect_with_templates_and_context(
            request,
            enable_password,
            context,
            DetectConnectPolicy::default(),
            templates,
        )
        .await?;
    let best = connected
        .report
        .best_match
        .as_ref()
        .expect("rneter connected autodetect result must contain a best match");
    info!(
        "Device profile autodetected as '{}' (confidence={:?}, score={})",
        best.template_name, best.confidence, best.score
    );
    if let Err(err) = autodetect_cache::save_cached_profile(host, port, &best.template_name).await {
        warn!(
            "failed to save autodetect cache for {host}:{port} -> {}: {err}",
            best.template_name
        );
    }
    conn.device_profile = best.template_name.clone();
    if conn.device_profile.eq_ignore_ascii_case("linux") && conn.linux_shell_flavor.is_none() {
        conn.linux_shell_flavor = connected
            .report
            .linux_shell_flavor
            .map(LinuxShellFlavor::from_device_shell_flavor);
        info!(
            "Detected Linux shell flavor '{}' for {host}:{port}",
            conn.linux_shell_flavor
                .map(|flavor| flavor.to_string())
                .unwrap_or_else(|| "posix".to_string())
        );
    }
    Ok(ProfileResolution::Connected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ssh_security::SshSecurityProfile;
    use crate::infrastructure::db;
    use rneter::testkit::{DevicePersona, FakeSshDevice};
    use std::time::Duration;

    #[tokio::test]
    async fn orchestration_autodetect_waits_for_device_lease_and_reuses_cache() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "rauto-autodetect-{}",
            crate::infrastructure::runtime::new_id()
        ));
        std::fs::create_dir_all(&root)?;
        let path = root.join("test.db");
        let _db_guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let persona = DevicePersona::builtin("huawei")?;
        let username = persona.username.clone();
        let password = persona.password.clone();
        let device = FakeSshDevice::spawn(persona).await?;
        let conn = EffectiveConnection {
            engine: crate::Engine::default(),
            saved: None,
            connection_name: None,
            keep_alive: None,
            credential_id: None,
            host: "127.0.0.1".into(),
            username,
            auth: rneter::session::SshAuthMethod::Password(password.clone()),
            password,
            port: device.port(),
            connect_timeout_secs: Some(5),
            enable_password: None,
            ssh_security: SshSecurityProfile::TestNoCheck,
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: "autodetect".into(),
            vars: serde_json::json!({}),
            force_autodetect: true,
            retry_policy: Default::default(),
        };
        let lease = conn.engine.acquire(&conn.host, conn.port).await;
        // Exercise the same entry point used by orchestration and compensation.
        let mut detect = Box::pin(crate::resolve_autodetect_connection(conn));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut detect)
                .await
                .is_err()
        );
        assert!(device.received_commands().is_empty());
        drop(lease);
        let mut resolved = tokio::time::timeout(Duration::from_secs(15), detect).await??;
        assert_eq!(resolved.device_profile, "huawei");
        let commands = device.received_commands();
        assert!(!commands.is_empty());

        let _lease = resolved.engine.acquire(&resolved.host, resolved.port).await;
        resolved.device_profile = "autodetect".into();
        resolved.force_autodetect = false;
        let cached = tokio::time::timeout(
            Duration::from_secs(2),
            crate::resolve_autodetect_connection(resolved),
        )
        .await??;
        assert_eq!(cached.device_profile, "huawei");
        assert_eq!(device.received_commands(), commands);

        db::close_test_db(&path).await;
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
