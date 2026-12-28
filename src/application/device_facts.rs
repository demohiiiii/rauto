use crate::application::error::ApiError;
use crate::application::runtime::{
    WebTextfsmParseOptions, parse_textfsm_output_optional, resolve_effective_mode,
};
use crate::application::state::{
    AppState, merge_connection_options, resolve_autodetect_connection,
};
use crate::config::{
    custom_textfsm_store, show_catalog, template_loader, textfsm::extract_device_facts,
};
use crate::device::DeviceClient;
use crate::domain::device::DeviceFacts;
use crate::interfaces::api::models::{ConnectionFactsDetectResponse, ConnectionTestRequest};
use serde_json::Value;
use std::sync::Arc;

pub(crate) fn connection_facts_response(
    device_profile: &str,
    linux_shell_flavor: Option<crate::domain::device::LinuxShellFlavor>,
    parsed_output: Option<&Value>,
    warning: Option<String>,
) -> ConnectionFactsDetectResponse {
    let facts = parsed_output.map(extract_device_facts).unwrap_or_default();
    connection_facts_response_from_facts(device_profile, linux_shell_flavor, facts, warning)
}

fn connection_facts_response_from_facts(
    device_profile: &str,
    linux_shell_flavor: Option<crate::domain::device::LinuxShellFlavor>,
    facts: DeviceFacts,
    warning: Option<String>,
) -> ConnectionFactsDetectResponse {
    let missing_facts = [
        facts.device_model.is_none().then_some("device model"),
        facts
            .software_version
            .is_none()
            .then_some("software version"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let warning = match (warning, missing_facts.is_empty()) {
        (warning, true) => warning,
        (Some(warning), false) => Some(format!(
            "{}; missing detected {}",
            warning,
            missing_facts.join(" and ")
        )),
        (None, false) => Some(format!(
            "version output did not contain a recognized {}",
            missing_facts.join(" or ")
        )),
    };
    ConnectionFactsDetectResponse {
        ok: true,
        device_profile: device_profile.to_string(),
        device_model: facts.device_model,
        linux_shell_flavor,
        software_version: facts.software_version,
        serial_number: facts.serial_number,
        warning,
    }
}

pub(crate) async fn detect_connection_facts(
    state: Arc<AppState>,
    req: ConnectionTestRequest,
) -> Result<ConnectionFactsDetectResponse, ApiError> {
    let conn = resolve_autodetect_connection(
        merge_connection_options(&state.defaults, req.connection).await?,
    )
    .await?;
    let handler = template_loader::load_device_profile_for_connection(
        &conn.device_profile,
        conn.linux_shell_flavor,
    )?;
    let client = DeviceClient::connect(
        &conn,
        handler,
        template_loader::default_profile_mode_for_connection(&conn.device_profile, &conn.username)?,
        None,
    )
    .await?;

    let platform = show_catalog::platform_for_show(&conn.device_profile);
    let show = match show_catalog::resolve_show_command(
        "version",
        platform.as_deref(),
        &conn.device_profile,
    ) {
        Ok(show) => show,
        Err(error) => {
            return Ok(connection_facts_response(
                &conn.device_profile,
                conn.linux_shell_flavor,
                None,
                Some(error.to_string()),
            ));
        }
    };
    let effective_mode =
        resolve_effective_mode(show.mode.as_deref(), &conn.device_profile, &conn.username)?;
    let output = client
        .execute_output(&show.command, Some(effective_mode.as_str()))
        .await?;
    if output.exit_code.is_some_and(|code| code != 0) {
        return Ok(connection_facts_response(
            &conn.device_profile,
            conn.linux_shell_flavor,
            None,
            Some(format!(
                "version command exited with code {:?}",
                output.exit_code
            )),
        ));
    }

    let textfsm_template_content = load_textfsm_template_content(&show)?;
    let (parsed_output, parse_error) = parse_show_output(
        &output.content,
        &show.command,
        textfsm_template_content.as_deref(),
        &conn.device_profile,
    );
    let mut facts = parsed_output
        .as_ref()
        .map(extract_device_facts)
        .unwrap_or_default();

    if facts.serial_number.is_none()
        && let Some(object) = show_catalog::serial_number_probe_object(platform.as_deref())
        && let Ok(probe) =
            show_catalog::resolve_show_command(object, platform.as_deref(), &conn.device_profile)
        && probe.command != show.command
        && let Ok(mode) =
            resolve_effective_mode(probe.mode.as_deref(), &conn.device_profile, &conn.username)
        && let Ok(probe_output) = client
            .execute_output(&probe.command, Some(mode.as_str()))
            .await
        && probe_output.exit_code.is_none_or(|code| code == 0)
        && let Ok(template_content) = load_textfsm_template_content(&probe)
    {
        let (parsed_probe, _) = parse_show_output(
            &probe_output.content,
            &probe.command,
            template_content.as_deref(),
            &conn.device_profile,
        );
        if let Some(parsed_probe) = parsed_probe {
            let probe_facts = extract_device_facts(&parsed_probe);
            facts.serial_number = probe_facts.serial_number;
            if facts.device_model.is_none() {
                facts.device_model = probe_facts.device_model;
            }
            if facts.software_version.is_none() {
                facts.software_version = probe_facts.software_version;
            }
        }
    }

    Ok(connection_facts_response_from_facts(
        &conn.device_profile,
        conn.linux_shell_flavor,
        facts,
        parse_error,
    ))
}

fn load_textfsm_template_content(
    show: &show_catalog::ShowCommand,
) -> Result<Option<String>, ApiError> {
    show.textfsm_template_name
        .as_deref()
        .map(|name| {
            custom_textfsm_store::load_template(name)
                .map_err(ApiError::from)?
                .map(|template| template.content)
                .ok_or_else(|| {
                    ApiError::bad_request(format!("TextFSM template '{}' not found", name))
                })
        })
        .transpose()
}

fn parse_show_output(
    output: &str,
    command: &str,
    template_content: Option<&str>,
    device_profile: &str,
) -> (Option<Value>, Option<String>) {
    parse_textfsm_output_optional(
        output,
        command,
        WebTextfsmParseOptions {
            template_content,
            enabled: true,
            device_profile: Some(device_profile),
            ..Default::default()
        },
    )
}
