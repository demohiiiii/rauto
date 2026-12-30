use super::*;

pub(super) fn api_error_to_status(err: ApiError) -> Status {
    use crate::application::error::ErrorKind;
    match err.kind {
        ErrorKind::InvalidRequest => Status::invalid_argument(err.message),
        ErrorKind::Unauthorized => Status::unauthenticated(err.message),
        ErrorKind::PreconditionFailed => Status::failed_precondition(err.message),
        ErrorKind::NotFound => Status::not_found(err.message),
        ErrorKind::Conflict => Status::already_exists(err.message),
        ErrorKind::Shared(_) => Status::failed_precondition(err.message),
        ErrorKind::Unavailable => Status::unavailable(err.message),
        ErrorKind::Internal => Status::internal(err.message),
    }
}

pub(super) fn optional_string(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn parse_json_value(
    raw: &str,
    field_name: &str,
    default: Value,
) -> Result<Value, Status> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(default);
    }
    serde_json::from_str(trimmed)
        .map_err(|err| Status::invalid_argument(format!("invalid {} JSON: {}", field_name, err)))
}

pub(super) fn parse_record_level(raw: &str) -> Result<Option<RecordLevel>, Status> {
    match raw.trim() {
        "" => Ok(None),
        "key-events-only" => Ok(Some(RecordLevel::KeyEventsOnly)),
        "full" => Ok(Some(RecordLevel::Full)),
        value => Err(Status::invalid_argument(format!(
            "unsupported record_level '{}'",
            value
        ))),
    }
}

pub(super) fn parse_multiline_mode(raw: &str) -> Result<MultilineMode, Status> {
    match raw.trim() {
        "" | "split_lines" => Ok(MultilineMode::SplitLines),
        "whole" => Ok(MultilineMode::Whole),
        value => Err(Status::invalid_argument(format!(
            "unsupported multiline_mode '{}'",
            value
        ))),
    }
}

pub(super) fn map_execution_target_options(
    connection: Option<ConnectionRef>,
    record_level: &str,
) -> Result<ExecutionTargetOptions, Status> {
    Ok(ExecutionTargetOptions {
        connection: map_connection_ref(connection)?,
        record_level: parse_record_level(record_level)?,
    })
}

pub(super) fn map_managed_task_options(task_id: String) -> ManagedTaskOptions {
    ManagedTaskOptions {
        task_id: optional_string(task_id),
    }
}

fn parse_ssh_security(raw: &str) -> Result<Option<SshSecurityProfile>, Status> {
    match raw.trim() {
        "" => Ok(None),
        "secure" => Ok(Some(SshSecurityProfile::Secure)),
        "balanced" => Ok(Some(SshSecurityProfile::Balanced)),
        "legacy-compatible" => Ok(Some(SshSecurityProfile::LegacyCompatible)),
        value => Err(Status::invalid_argument(format!(
            "unsupported ssh_security '{}'",
            value
        ))),
    }
}

fn parse_linux_shell_flavor(raw: &str) -> Result<Option<LinuxShellFlavor>, Status> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed.parse::<LinuxShellFlavor>().map(Some).map_err(|_| {
        Status::invalid_argument(format!("unsupported linux_shell_flavor '{}'", trimmed))
    })
}

fn parse_output_encoding(
    raw: &str,
) -> Result<Option<crate::domain::device::DeviceEncoding>, Status> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse()
        .map(Some)
        .map_err(|_| Status::invalid_argument(format!("unsupported output_encoding '{}'", trimmed)))
}

fn map_connection_ref(
    connection: Option<ConnectionRef>,
) -> Result<Option<ConnectionRequest>, Status> {
    connection.map(connection_ref_to_request).transpose()
}

pub(super) fn map_async_response(
    response: models::AsyncTaskAcceptedResponse,
) -> AcceptedTaskResponse {
    AcceptedTaskResponse {
        accepted: response.accepted,
        task_id: response.task_id,
        operation: response.operation.to_string(),
        status: response.status.to_string(),
    }
}

pub(super) fn map_execute_command_request(
    req: ExecuteCommandRequest,
) -> Result<ExecRequest, Status> {
    Ok(ExecRequest {
        command: req.command,
        mode: optional_string(req.mode),
        multiline_mode: parse_multiline_mode(&req.multiline_mode)?,
        textfsm_template: optional_string(req.textfsm_template),
        parse_textfsm: req.parse_textfsm,
        textfsm_vendor: optional_string(req.textfsm_vendor),
        textfsm_strict_errors: req.textfsm_strict_errors,
        retry: None,
        target: map_execution_target_options(req.connection, &req.record_level)?,
        task: map_managed_task_options(req.task_id),
    })
}

pub(super) fn map_execute_template_request(
    req: GrpcExecuteTemplateRequest,
) -> Result<WebExecuteTemplateRequest, Status> {
    Ok(WebExecuteTemplateRequest {
        template: Some(req.template),
        template_content: None,
        vars: parse_json_value(&req.vars_json, "vars_json", Value::Null)?,
        mode: optional_string(req.mode),
        multiline_mode: parse_multiline_mode(&req.multiline_mode)?,
        textfsm_template: optional_string(req.textfsm_template),
        parse_textfsm: req.parse_textfsm,
        textfsm_vendor: optional_string(req.textfsm_vendor),
        textfsm_strict_errors: req.textfsm_strict_errors,
        retry: None,
        run: DryRunOptions {
            dry_run: Some(req.dry_run),
        },
        target: map_execution_target_options(req.connection, &req.record_level)?,
        task: map_managed_task_options(req.task_id),
    })
}

pub(super) fn map_execute_tx_workflow_request(
    req: GrpcExecuteTxWorkflowRequest,
) -> Result<WebExecuteTxWorkflowRequest, Status> {
    Ok(WebExecuteTxWorkflowRequest {
        preview_commands: req.preview_commands,
        workflow_template_name: optional_string(req.workflow_template_name),
        workflow_template_content: optional_string(req.workflow_template_content),
        workflow_vars: parse_json_value(
            &req.workflow_vars_json,
            "workflow_vars_json",
            Value::Null,
        )?,
        workflow: parse_json_value(&req.workflow_json, "workflow_json", Value::Null)?,
        run: DryRunOptions {
            dry_run: Some(req.dry_run),
        },
        target: map_execution_target_options(req.connection, &req.record_level)?,
        task: map_managed_task_options(req.task_id),
    })
}

pub(super) fn map_execute_orchestration_request(
    req: GrpcExecuteOrchestrationRequest,
) -> Result<WebExecuteOrchestrationRequest, Status> {
    Ok(WebExecuteOrchestrationRequest {
        preview_commands: req.preview_commands,
        plan_template_name: optional_string(req.plan_template_name),
        plan_template_content: optional_string(req.plan_template_content),
        plan_vars: parse_json_value(&req.plan_vars_json, "plan_vars_json", Value::Null)?,
        plan: parse_json_value(&req.plan_json, "plan_json", Value::Null)?,
        base_dir: optional_string(req.base_dir),
        run: DryRunOptions {
            dry_run: Some(req.dry_run),
        },
        target: map_execution_target_options(req.connection, &req.record_level)?,
        task: map_managed_task_options(req.task_id),
    })
}

pub(super) fn map_command_result(result: CommandResult) -> CommandExecutionResult {
    CommandExecutionResult {
        command: result.command,
        success: result.success,
        exit_code: result.exit_code,
        output: result.output,
        error: result.error,
        parsed_output_json: serialize_json_option(result.parsed_output, "parsed_output")
            .ok()
            .flatten(),
        parse_error: result.parse_error,
    }
}

pub(super) fn json_response<T: serde::Serialize>(value: T) -> Result<JsonResponse, Status> {
    Ok(JsonResponse {
        json: serde_json::to_string(&value)
            .map_err(|err| Status::internal(format!("failed to serialize JSON response: {err}")))?,
    })
}

pub(super) fn serialize_json_option(
    value: Option<Value>,
    field_name: &str,
) -> Result<Option<String>, Status> {
    value
        .map(|item| {
            serde_json::to_string(&item)
                .map_err(|err| Status::internal(format!("failed to serialize {field_name}: {err}")))
        })
        .transpose()
}

pub(super) fn serialize_json(value: &Value, field_name: &str) -> Result<String, Status> {
    serde_json::to_string(value)
        .map_err(|err| Status::internal(format!("failed to serialize {field_name}: {err}")))
}

pub(super) fn map_show_object_entry(entry: models::ShowObjectEntry) -> ShowObjectEntry {
    ShowObjectEntry {
        object: entry.object,
        command: entry.command,
        mode: entry.mode,
        textfsm_mapping_command: entry.textfsm_mapping_command,
        source: entry.source,
        textfsm_template_name: entry.textfsm_template_name,
    }
}

pub(super) fn map_execute_show_response(
    response: models::ShowExecuteResponse,
) -> Result<ExecuteShowResponse, Status> {
    Ok(ExecuteShowResponse {
        object: response.object,
        platform: response.platform,
        command: response.command,
        mode: response.mode,
        source: response.source,
        textfsm_mapping_command: response.textfsm_mapping_command,
        textfsm_template_name: response.textfsm_template_name,
        output: response.output,
        exit_code: response.exit_code,
        parsed_output_json: serialize_json_option(response.parsed_output, "parsed_output")?,
        parse_error: response.parse_error,
        recording_jsonl: response.recording_jsonl,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_execute_show_batch_response(
    response: models::ShowBatchExecuteResponse,
) -> Result<ExecuteShowBatchResponse, Status> {
    Ok(ExecuteShowBatchResponse {
        object: response.object,
        targets: response.targets,
        results_json: serde_json::to_string(&response.results)
            .map_err(|err| Status::internal(format!("failed to serialize show results: {err}")))?,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_execute_exec_batch_response(
    response: models::ExecBatchExecuteResponse,
) -> Result<ExecuteExecBatchResponse, Status> {
    Ok(ExecuteExecBatchResponse {
        command: response.command,
        targets: response.targets,
        results_json: serde_json::to_string(&response.results)
            .map_err(|err| Status::internal(format!("failed to serialize exec results: {err}")))?,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_fetch_config_batch_response(
    response: models::ConfigBatchFetchResponse,
) -> Result<FetchConfigBatchResponse, Status> {
    Ok(FetchConfigBatchResponse {
        kind: response.kind,
        targets: response.targets,
        results_json: serde_json::to_string(&response.results).map_err(|err| {
            Status::internal(format!("failed to serialize config fetch results: {err}"))
        })?,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_execute_interactive_batch_response(
    response: models::InteractiveBatchExecuteResponse,
) -> Result<ExecuteInteractiveBatchResponse, Status> {
    Ok(ExecuteInteractiveBatchResponse {
        template_name: response.template_name,
        targets: response.targets,
        results_json: serde_json::to_string(&response.results).map_err(|err| {
            Status::internal(format!("failed to serialize interactive results: {err}"))
        })?,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_execute_tx_workflow_response(
    response: models::ExecuteTxWorkflowResponse,
) -> Result<ExecuteTxWorkflowResponse, Status> {
    Ok(ExecuteTxWorkflowResponse {
        workflow_json: serialize_json(&response.workflow, "workflow")?,
        tx_workflow_result_json: serialize_json_option(
            response.tx_workflow_result,
            "tx_workflow_result",
        )?,
        recording_jsonl: response.recording_jsonl,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

pub(super) fn map_execute_orchestration_response(
    response: models::ExecuteOrchestrationResponse,
) -> Result<ExecuteOrchestrationResponse, Status> {
    Ok(ExecuteOrchestrationResponse {
        rendered_workflows_json: response
            .rendered_workflows
            .map(|workflows| serde_json::to_string(&workflows))
            .transpose()
            .map_err(|error| {
                Status::internal(format!("failed to serialize rendered_workflows: {error}"))
            })?,
        plan_json: serialize_json(&response.plan, "plan")?,
        orchestration_result_json: serialize_json_option(
            response.orchestration_result,
            "orchestration_result",
        )?,
        result_summary_json: Some(serde_json::to_string(&response.result_summary).map_err(
            |err| Status::internal(format!("failed to serialize result_summary: {}", err)),
        )?),
    })
}

fn encode_json_value(value: Option<Value>) -> Result<Option<String>, Status> {
    value
        .map(|item| {
            serde_json::to_string(&item).map_err(|err| {
                Status::internal(format!(
                    "failed to serialize interactive command template value: {}",
                    err
                ))
            })
        })
        .transpose()
}

pub(super) fn map_interactive_template_meta(
    meta: WebInteractiveTemplateMeta,
) -> GrpcInteractiveTemplateMeta {
    GrpcInteractiveTemplateMeta {
        name: meta.name,
        kind: meta.kind,
        source: meta.source,
        content_type: meta.content_type,
        size_bytes: meta.size_bytes,
        created_at_ms: meta.created_at_ms,
        updated_at_ms: meta.updated_at_ms,
    }
}

pub(super) fn map_template_meta(meta: WebTemplateMeta) -> TemplateMeta {
    TemplateMeta {
        name: meta.name,
        kind: meta.kind,
        source: meta.source,
        content_type: meta.content_type,
        size_bytes: meta.size_bytes,
        created_at_ms: meta.created_at_ms,
        updated_at_ms: meta.updated_at_ms,
    }
}

pub(super) fn map_template_detail(detail: WebTemplateDetail) -> TemplateDetail {
    TemplateDetail {
        name: detail.name,
        content: detail.content,
    }
}

pub(super) fn map_interactive_template_detail(
    detail: WebInteractiveTemplateDetail,
) -> Result<GrpcInteractiveTemplateDetail, Status> {
    Ok(GrpcInteractiveTemplateDetail {
        name: detail.name,
        content: detail.content,
        vars_schema: detail
            .vars_schema
            .into_iter()
            .map(|field| {
                Ok(GrpcInteractiveTemplateVarField {
                    name: field.name,
                    label: field.label,
                    description: field.description,
                    kind: field.kind,
                    required: field.required,
                    allow_empty: field.allow_empty,
                    placeholder: field.placeholder,
                    options: field.options,
                    default_json: encode_json_value(field.default_value)?,
                })
            })
            .collect::<Result<Vec<_>, Status>>()?,
    })
}

pub(super) fn connection_ref_to_request(
    connection: ConnectionRef,
) -> Result<ConnectionRequest, Status> {
    let port = connection
        .port
        .map(u16::try_from)
        .transpose()
        .map_err(|_| {
            Status::invalid_argument(
                crate::domain::connection::ConnectionRuleError::InvalidPort.to_string(),
            )
        })?;
    crate::domain::connection::validate_persisted_port(port)
        .map_err(|error| Status::invalid_argument(error.to_string()))?;
    Ok(ConnectionRequest {
        keep_alive: None,
        connection_name: optional_string(connection.connection_name),
        host: optional_string(connection.host),
        credential_id: optional_string(connection.credential_id),
        port,
        connect_timeout_secs: None,
        device_model: optional_string(connection.device_model),
        software_version: optional_string(connection.software_version),
        serial_number: None,
        ssh_security: parse_ssh_security(&connection.ssh_security)?,
        linux_shell_flavor: parse_linux_shell_flavor(&connection.linux_shell_flavor)?,
        output_encoding: parse_output_encoding(&connection.output_encoding)?,
        device_profile: optional_string(connection.device_profile),
        enabled: connection.enabled.unwrap_or(true),
        labels: connection.labels,
        groups: connection.groups,
        vars: parse_json_value(
            &connection.vars_json,
            "connection.vars_json",
            serde_json::json!({}),
        )?,
    })
}

pub(super) fn sanitize_connection_ref(
    name: String,
    connection: ConnectionRequest,
) -> ConnectionRef {
    ConnectionRef {
        connection_name: name,
        host: connection.host.unwrap_or_default(),
        port: connection.port.map(u32::from),
        ssh_security: connection
            .ssh_security
            .map(|value| value.to_string())
            .unwrap_or_default(),
        linux_shell_flavor: connection
            .linux_shell_flavor
            .map(|value| value.to_string())
            .unwrap_or_default(),
        output_encoding: connection
            .output_encoding
            .map(|value| value.to_string())
            .unwrap_or_default(),
        device_profile: connection
            .device_profile
            .unwrap_or_else(|| template_loader::DEFAULT_DEVICE_PROFILE.to_string()),
        device_model: connection.device_model.unwrap_or_default(),
        software_version: connection.software_version.unwrap_or_default(),
        credential_id: connection.credential_id.unwrap_or_default(),
        enabled: Some(connection.enabled),
        labels: connection.labels,
        groups: connection.groups,
        vars_json: serde_json::to_string(&connection.vars).unwrap_or_else(|_| "{}".to_string()),
    }
}

pub(super) fn map_device_credential(
    response: models::DeviceCredentialResponse,
) -> DeviceCredential {
    DeviceCredential {
        id: response.id,
        name: response.name,
        username: response.username,
        auth_type: response.auth_type.as_str().to_string(),
        has_auth_secret: response.has_auth_secret,
        has_password: response.has_password,
        private_key_path: response.private_key_path.unwrap_or_default(),
        has_passphrase: response.has_passphrase,
        has_enable_password: response.has_enable_password,
        enable_enabled: response.enable_enabled,
        connection_count: response.connection_count,
        referencing_connections: response.referencing_connections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orchestration_preview_flag_and_rendered_workflows_survive_grpc_mapping() {
        let request = map_execute_orchestration_request(GrpcExecuteOrchestrationRequest {
            dry_run: true,
            preview_commands: true,
            plan_json: "{}".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(request.preview_commands);
        assert_eq!(request.run.dry_run, Some(true));
        let response = map_execute_orchestration_response(models::ExecuteOrchestrationResponse {
            plan: serde_json::json!({"name":"preview"}),
            rendered_workflows: Some(Vec::new()),
            orchestration_result: None,
            result_summary: crate::domain::task::build_result_summary(
                crate::domain::task::TaskOperation::Orchestrate,
                crate::domain::task::TaskResultOutcome::DryRun,
                "Preview",
            ),
        })
        .unwrap();
        assert_eq!(response.rendered_workflows_json.as_deref(), Some("[]"));
        assert!(response.orchestration_result_json.is_none());
    }

    #[test]
    fn credential_response_mapping_exposes_metadata_without_secrets() {
        let response = models::DeviceCredentialResponse {
            id: "credential-1".to_string(),
            name: "network-admin".to_string(),
            username: "operator".to_string(),
            auth_type: crate::config::device_credential_store::DeviceAuthType::Password,
            has_auth_secret: true,
            has_password: true,
            private_key_path: None,
            has_passphrase: false,
            has_enable_password: false,
            enable_enabled: true,
            connection_count: 2,
            referencing_connections: vec!["core-1".to_string(), "core-2".to_string()],
        };

        let mapped = map_device_credential(response);
        assert_eq!(mapped.id, "credential-1");
        assert_eq!(mapped.username, "operator");
        assert!(mapped.has_password);
        assert!(!mapped.has_enable_password);
        assert!(mapped.enable_enabled);
        assert_eq!(mapped.connection_count, 2);
        assert_eq!(mapped.referencing_connections, ["core-1", "core-2"]);
    }
}
