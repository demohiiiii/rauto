use crate::application::connection::{EffectiveConnection, manager_retry_policy};
use crate::cli::GlobalOpts;
use crate::config::connection_store::{SavedConnection, require_connection, store_connection};
use crate::config::template_loader::AUTODETECT_DEVICE_PROFILE;
use anyhow::Result;
use std::fs;
use std::path::PathBuf;

pub(crate) async fn resolve_effective_connection(opts: &GlobalOpts) -> Result<EffectiveConnection> {
    let saved = if let Some(name) = &opts.connection {
        Some(require_connection(name).await?)
    } else {
        None
    };

    let credential = crate::config::connection_resolver::resolve_authentication(
        None,
        opts.credential.as_deref(),
        saved.as_ref(),
    )
    .await?;
    let host = opts
        .host
        .clone()
        .or_else(|| saved.as_ref().and_then(|s| s.host.clone()))
        .ok_or_else(|| anyhow::anyhow!("host is required"))?;
    let port = opts
        .port
        .or_else(|| saved.as_ref().and_then(|s| s.port))
        .unwrap_or(22);
    let connect_timeout_secs = saved
        .as_ref()
        .and_then(|connection| connection.connect_timeout_secs);
    let ssh_security = opts
        .ssh_security
        .or_else(|| saved.as_ref().and_then(|s| s.ssh_security))
        .unwrap_or_default();
    let linux_shell_flavor = opts
        .linux_shell_flavor
        .or_else(|| saved.as_ref().and_then(|s| s.linux_shell_flavor));
    let output_encoding = saved
        .as_ref()
        .map(|connection| connection.output_encoding)
        .unwrap_or_default();
    let device_profile = opts
        .device_profile
        .clone()
        .or_else(|| saved.as_ref().and_then(|s| s.device_profile.clone()))
        .unwrap_or_else(|| AUTODETECT_DEVICE_PROFILE.to_string());
    let vars = saved
        .as_ref()
        .map(|s| s.vars.clone())
        .unwrap_or_else(|| serde_json::json!({}));
    let enable_password = credential.runtime_enable_password();

    Ok(EffectiveConnection {
        engine: crate::Engine::default(),
        saved: saved.map(Box::new),
        keep_alive: None,
        connection_name: opts
            .connection
            .clone()
            .or_else(|| opts.save_connection.clone()),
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
        retry_policy: manager_retry_policy(&opts.clone().into()),
    })
}

pub(crate) async fn maybe_save_connection_profile(
    opts: &GlobalOpts,
    conn: &EffectiveConnection,
) -> Result<()> {
    let Some(name) = &opts.save_connection else {
        return Ok(());
    };

    let path = save_named_connection(name, conn).await?;
    println!("Saved device '{}' to '{}'", name, path.to_string_lossy());
    Ok(())
}

pub(crate) async fn save_named_connection(
    name: &str,
    conn: &EffectiveConnection,
) -> Result<PathBuf> {
    let data = SavedConnection {
        credential_id: conn.credential_id.clone(),
        host: Some(conn.host.clone()),
        port: Some(conn.port),
        connect_timeout_secs: conn.connect_timeout_secs,
        device_model: None,
        software_version: None,
        serial_number: None,
        ssh_security: Some(conn.ssh_security),
        linux_shell_flavor: conn.linux_shell_flavor,
        output_encoding: conn.output_encoding,
        device_profile: Some(conn.device_profile.clone()),
        enabled: true,
        labels: vec![],
        vars: conn.vars.clone(),
        groups: vec![],
    };

    store_connection(name, data).await
}

pub(crate) fn read_required_text_input(
    file: Option<&PathBuf>,
    content: Option<&str>,
) -> Result<String> {
    match (
        file.map(|path| path.as_path()),
        content.map(str::trim).filter(|value| !value.is_empty()),
    ) {
        (Some(path), None) => Ok(fs::read_to_string(path)?),
        (None, Some(inline)) => Ok(inline.to_string()),
        (Some(_), Some(_)) => Err(anyhow::anyhow!(
            "choose either --file or --content, not both"
        )),
        (None, None) => Err(anyhow::anyhow!("one of --file or --content is required")),
    }
}
