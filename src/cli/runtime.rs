use crate::application::connection::{EffectiveConnection, manager_retry_policy};
use crate::cli::GlobalOpts;
use crate::config::connection_store::{SavedConnection, load_connection, save_connection};
use crate::config::template_loader::AUTODETECT_DEVICE_PROFILE;
use anyhow::Result;
use std::fs;
use std::path::PathBuf;

pub(crate) fn resolve_effective_connection(opts: &GlobalOpts) -> Result<EffectiveConnection> {
    let saved = if let Some(name) = &opts.connection {
        Some(load_connection(name)?)
    } else {
        None
    };

    let direct_credential = opts
        .credential
        .as_deref()
        .map(|selector| {
            crate::config::device_credential_store::find_credential_by_name(selector)
                .or_else(|_| crate::config::device_credential_store::get_credential(selector))
        })
        .transpose()?;
    let resolved_credential = if let Some(meta) = direct_credential.as_ref() {
        Some(crate::config::device_credential_store::resolve_credential(
            &meta.id,
        )?)
    } else {
        None
    };
    let credential_id = resolved_credential
        .as_ref()
        .map(|credential| credential.id.clone())
        .or_else(|| saved.as_ref().and_then(|s| s.credential_id.clone()));
    let host = opts
        .host
        .clone()
        .or_else(|| saved.as_ref().and_then(|s| s.host.clone()))
        .ok_or_else(|| anyhow::anyhow!("host is required"))?;
    let username = resolved_credential
        .as_ref()
        .map(|c| c.username.clone())
        .or_else(|| saved.as_ref().and_then(|s| s.username.clone()))
        .ok_or_else(|| anyhow::anyhow!("device credential is required"))?;
    let password = resolved_credential
        .as_ref()
        .map(|c| c.password.clone())
        .or_else(|| saved.as_ref().and_then(|s| s.password.clone()))
        .unwrap_or_default();
    let auth = resolved_credential
        .as_ref()
        .map(|credential| credential.auth.clone())
        .or_else(|| {
            saved
                .as_ref()
                .and_then(|connection| connection.auth.clone())
        })
        .ok_or_else(|| anyhow::anyhow!("device credential is required"))?;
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
    let enable_password = resolved_credential
        .as_ref()
        .and_then(|c| c.runtime_enable_password())
        .or_else(|| saved.as_ref().and_then(|s| s.enable_password.clone()));

    Ok(EffectiveConnection {
        engine: crate::Engine::default(),
        connection_name: opts
            .connection
            .clone()
            .or_else(|| opts.save_connection.clone()),
        credential_id,
        host,
        username,
        auth,
        password,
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

pub(crate) fn maybe_save_connection_profile(
    opts: &GlobalOpts,
    conn: &EffectiveConnection,
) -> Result<()> {
    let Some(name) = &opts.save_connection else {
        return Ok(());
    };

    let path = save_named_connection(name, conn)?;
    println!("Saved device '{}' to '{}'", name, path.to_string_lossy());
    Ok(())
}

pub(crate) fn save_named_connection(name: &str, conn: &EffectiveConnection) -> Result<PathBuf> {
    let data = SavedConnection {
        credential_id: conn.credential_id.clone(),
        host: Some(conn.host.clone()),
        port: Some(conn.port),
        connect_timeout_secs: conn.connect_timeout_secs,
        device_model: None,
        software_version: None,
        ssh_security: Some(conn.ssh_security),
        linux_shell_flavor: conn.linux_shell_flavor,
        output_encoding: conn.output_encoding,
        device_profile: Some(conn.device_profile.clone()),
        enabled: true,
        labels: vec![],
        vars: conn.vars.clone(),
        groups: vec![],
    };

    save_connection(name, &data)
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
