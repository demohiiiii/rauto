use crate::application::state::ResolvedConnection;
use crate::domain::connection::ConnectionKeepAlive;
use anyhow::{Result, anyhow};
use rneter::device::DeviceHandler;
use rneter::session::{
    Command, CommandFlow as ExecutionSequence, CommandFlowOutput as ExecutionSequenceOutput,
    ConnectionRequest, ExecutionContext, Output, SessionRecordLevel,
};

pub(crate) fn configure_keep_alive(
    context: ExecutionContext,
    options: Option<ConnectionKeepAlive>,
) -> ExecutionContext {
    match options {
        Some(options) => context
            .with_keep_alive(options.enabled)
            .with_keep_alive_interval_secs(options.interval_secs),
        None => context,
    }
}

pub struct DeviceClient {
    session: crate::Session,
    default_mode: String,
    redactor: crate::domain::template::redaction::Redactor,
}

impl DeviceClient {
    pub(crate) async fn connect(
        conn: &ResolvedConnection,
        handler: DeviceHandler,
        default_mode: String,
        recording_level: Option<SessionRecordLevel>,
    ) -> Result<Self> {
        if let Some(options) = conn.keep_alive {
            options.validate().map_err(|error| anyhow!(error))?;
        }
        let request = crate::manager_connection_request(
            conn.username.clone(),
            conn.host.clone(),
            conn.port,
            conn.auth.clone(),
            conn.enable_password.clone(),
            handler,
            conn.output_encoding,
        );
        let context = conn
            .execution_context()
            .with_retry_policy(conn.retry_policy);
        Self::connect_with_context(
            &conn.engine,
            request,
            context,
            default_mode,
            recording_level,
        )
        .await
    }

    pub(crate) async fn connect_with_context(
        engine: &crate::Engine,
        request: ConnectionRequest,
        context: ExecutionContext,
        default_mode: String,
        recording_level: Option<SessionRecordLevel>,
    ) -> Result<Self> {
        context.retry_policy.validate()?;
        let session = engine
            .connect(request, context, recording_level)
            .await
            .map_err(|error| anyhow!("Failed to connect: {error}"))?;
        Ok(Self {
            session,
            default_mode,
            redactor: Default::default(),
        })
    }

    pub(crate) fn with_redactor(
        mut self,
        redactor: &crate::domain::template::redaction::Redactor,
    ) -> Self {
        self.redactor = redactor.clone();
        self
    }

    pub async fn execute_output(
        &self,
        command_str: &str,
        target_mode: Option<&str>,
    ) -> Result<Output> {
        let mode = target_mode.unwrap_or(&self.default_mode);
        self.execute_command_structured(crate::tx_operation::command(mode, command_str, Some(60)))
            .await
    }

    pub async fn execute_command_structured(&self, command: Command) -> Result<Output> {
        self.session.execute(command).await.map_err(|error| {
            anyhow!(
                "Command execution failed: {}",
                self.redactor.masked(error.to_string())
            )
        })
    }

    pub async fn execute_multiline_command_structured(
        &self,
        command: Command,
    ) -> Result<ExecutionSequenceOutput> {
        self.execute_sequence(command.into_flow()?).await
    }

    pub async fn execute_sequence(
        &self,
        sequence: ExecutionSequence,
    ) -> Result<ExecutionSequenceOutput> {
        self.session.execute_flow(sequence).await.map_err(|error| {
            anyhow!(
                "Command sequence execution failed: {}",
                self.redactor.masked(error.to_string())
            )
        })
    }

    pub fn recording_jsonl(&self) -> Result<Option<String>> {
        self.session
            .recording_jsonl()
            .map_err(|error| anyhow!("record export failed: {error}"))?
            .map(|jsonl| crate::config::session_recording::redact_recording(jsonl, &self.redactor))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rneter::session::RetryPolicy;
    use rneter::testkit::{DevicePersona, FakeSshDevice, FaultInjection};
    use std::time::Duration;

    #[tokio::test]
    async fn device_client_executes_against_rneter_virtual_device() -> Result<()> {
        let persona = DevicePersona::builtin("linux")?;
        let device = FakeSshDevice::spawn(persona).await?;

        let client = DeviceClient::connect_with_context(
            &crate::Engine::default(),
            device.connection_request()?,
            device.execution_context(),
            "User".to_string(),
            None,
        )
        .await?;
        let output = client.execute_output("uname -a", Some("User")).await?;

        assert!(output.success);
        assert!(output.content.contains("Linux debian"));
        assert!(
            device
                .received_commands()
                .iter()
                .any(|command| command == "uname -a")
        );
        Ok(())
    }

    #[tokio::test]
    async fn device_client_retries_a_transient_disconnect() -> Result<()> {
        let persona = DevicePersona::builtin("linux")?
            .with_faults(FaultInjection::new().with_disconnect_command("uname -a", 1));
        let device = FakeSshDevice::spawn(persona).await?;
        let retry_policy = RetryPolicy::new(1).with_backoff(Duration::ZERO, Duration::ZERO);

        let client = DeviceClient::connect_with_context(
            &crate::Engine::default(),
            device.connection_request()?,
            device.execution_context().with_retry_policy(retry_policy),
            "User".to_string(),
            None,
        )
        .await?;
        let output = client.execute_output("uname -a", Some("User")).await?;

        assert!(output.success);
        assert_eq!(device.received_commands(), ["uname -a", "uname -a"]);
        Ok(())
    }

    #[tokio::test]
    async fn recorded_client_restores_recorder_after_retry_reconnect() -> Result<()> {
        let persona = DevicePersona::builtin("linux")?
            .with_faults(FaultInjection::new().with_disconnect_command("uname -a", 1));
        let device = FakeSshDevice::spawn(persona).await?;
        let retry_policy = RetryPolicy::new(1).with_backoff(Duration::ZERO, Duration::ZERO);

        let client = DeviceClient::connect_with_context(
            &crate::Engine::default(),
            device.connection_request()?,
            device.execution_context().with_retry_policy(retry_policy),
            "User".to_string(),
            Some(SessionRecordLevel::Full),
        )
        .await?;
        client.execute_output("uname -a", Some("User")).await?;
        client.execute_output("hostname", Some("User")).await?;

        let recording = client
            .recording_jsonl()?
            .expect("recording should be available");
        assert!(recording.contains("hostname"));
        Ok(())
    }

    #[tokio::test]
    async fn recorded_clients_reuse_connection_without_reexporting_prior_commands() -> Result<()> {
        let persona = DevicePersona::builtin("h3c_comware")?;
        let device = FakeSshDevice::spawn(persona).await?;

        let engine = crate::Engine::default();
        let first = DeviceClient::connect_with_context(
            &engine,
            device.connection_request()?,
            device.execution_context(),
            "Enable".to_string(),
            Some(SessionRecordLevel::KeyEventsOnly),
        )
        .await?;
        first
            .execute_output("display version", Some("Enable"))
            .await?;

        drop(first);
        let second = DeviceClient::connect_with_context(
            &engine,
            device.connection_request()?,
            device.execution_context(),
            "Enable".to_string(),
            Some(SessionRecordLevel::KeyEventsOnly),
        )
        .await?;
        second
            .execute_output("display current-configuration", Some("Enable"))
            .await?;

        assert_eq!(
            device
                .received_commands()
                .iter()
                .filter(|command| command.as_str() == "screen-length disable")
                .count(),
            1,
            "recorded clients should reuse one physical SSH session"
        );
        let second_recording = second
            .recording_jsonl()?
            .expect("recording should be available");
        assert!(second_recording.contains("display current-configuration"));
        assert!(!second_recording.contains("display version"));
        Ok(())
    }

    #[tokio::test]
    async fn device_client_collects_paged_output_from_virtual_device() -> Result<()> {
        let persona = DevicePersona::builtin("cisco_ios")?.with_paged_reply(
            "show inventory",
            "<--- More --->",
            ["NAME: first", "NAME: second", "NAME: third"],
        );
        let device = FakeSshDevice::spawn(persona).await?;

        let client = DeviceClient::connect_with_context(
            &crate::Engine::default(),
            device.connection_request()?,
            device.execution_context(),
            "User".to_string(),
            None,
        )
        .await?;
        let output = client
            .execute_output("show inventory", Some("Enable"))
            .await?;

        assert!(output.content.contains("NAME: first"));
        assert!(output.content.contains("NAME: second"));
        assert!(output.content.contains("NAME: third"));
        assert!(!output.content.contains("<--- More --->"));
        Ok(())
    }

    #[test]
    fn invalid_retry_backoff_is_rejected_before_connecting() {
        let policy =
            RetryPolicy::new(1).with_backoff(Duration::from_millis(20), Duration::from_millis(10));
        assert!(matches!(
            policy.validate(),
            Err(rneter::error::ConnectError::InvalidRetryPolicy(_))
        ));
    }
}
