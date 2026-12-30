use crate::domain::template::redaction::Redactor;
use anyhow::{Context, Result};
use rneter::session::{
    AuthenticationRedactor, SessionEvent, SessionRecordLevel, SessionRecorder, SshAuthMethod,
};

pub fn redacting_recorder(
    level: SessionRecordLevel,
    auth: &SshAuthMethod,
    enable_password: Option<&str>,
) -> SessionRecorder {
    SessionRecorder::for_authentication(level, auth, enable_password)
}

fn redact_event(event: &mut serde_json::Value, redactor: &Redactor) {
    if let Some(fields) = event.as_object_mut() {
        for (name, value) in fields {
            if name != "kind" {
                redactor.redact_data(value);
            }
        }
    }
}

pub(crate) fn with_template_redaction(
    recorder: SessionRecorder,
    redactor: &Redactor,
) -> SessionRecorder {
    if redactor.is_empty() {
        return recorder;
    }
    let redactor = redactor.clone();
    recorder.with_redactor(move |event| {
        let masked = serde_json::to_value(event).and_then(|mut value| {
            redact_event(&mut value, &redactor);
            serde_json::from_value(value)
        });
        masked.unwrap_or_else(|_| SessionEvent::RawChunk {
            data: "******".into(),
        })
    })
}

pub(crate) fn redact_recording(jsonl: String, redactor: &Redactor) -> Result<String> {
    if redactor.is_empty() {
        return Ok(jsonl);
    }
    let mut masked = String::new();
    for line in jsonl.lines().filter(|line| !line.trim().is_empty()) {
        let mut value: serde_json::Value = serde_json::from_str(line)?;
        let event = value.get_mut("event").context("missing recording event")?;
        redact_event(event, redactor);
        masked.push_str(&serde_json::to_string(&value)?);
        masked.push('\n');
    }
    Ok(masked)
}

pub(crate) fn redact_authentication_json(
    value: &mut serde_json::Value,
    auth: &SshAuthMethod,
    enable_password: Option<&str>,
) {
    let redactor = AuthenticationRedactor::new(auth, enable_password);
    crate::domain::template::redaction::redact_preview_strings(value, &|text| {
        redactor.redact(text)
    });
}

pub(crate) fn redacted_tx_result(
    result: &impl serde::Serialize,
    redactor: &Redactor,
    auth: &SshAuthMethod,
    enable_password: Option<&str>,
) -> serde_json::Result<serde_json::Value> {
    let mut value = serde_json::to_value(result)?;
    let authentication = AuthenticationRedactor::new(auth, enable_password);
    crate::domain::template::redaction::redact_result_strings(&mut value, &|text| {
        redactor.redact(text);
        authentication.redact(text);
    });
    Ok(value)
}

pub fn command_output_only_jsonl(jsonl: &str) -> Result<String> {
    Ok(
        SessionRecorder::from_jsonl(jsonl)?.export_jsonl(0, |event| {
            matches!(event, SessionEvent::CommandOutput { .. })
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_redaction_preserves_recording_tags_and_escaped_values() -> Result<()> {
        let mut redactor = Redactor::default();
        redactor.include(&serde_json::json!({"password":["command_output", "a\"b\nc"]}));
        for live in [true, false] {
            let recorder = redacting_recorder(
                SessionRecordLevel::Full,
                &SshAuthMethod::password("login-secret"),
                None,
            );
            let recorder = if live {
                with_template_redaction(recorder, &redactor)
            } else {
                recorder
            };
            recorder.record_event(SessionEvent::CommandOutput {
                command: "show command_output".into(),
                mode: "User".into(),
                prompt_before: None,
                prompt_after: None,
                fsm_prompt_before: None,
                fsm_prompt_after: None,
                success: true,
                exit_code: None,
                content: "a\"b\nc".into(),
                all: "login-secret".into(),
            })?;
            let jsonl = recorder.to_jsonl()?;
            let jsonl = if live {
                jsonl
            } else {
                redact_recording(jsonl, &redactor)?
            };
            let entries = SessionRecorder::from_jsonl(&jsonl)?.entries()?;
            let SessionEvent::CommandOutput {
                command,
                content,
                all,
                ..
            } = &entries[0].event
            else {
                panic!("unexpected recording event")
            };
            assert_eq!(command, "show ******");
            assert_eq!(content, "******");
            assert_eq!(all, "***");
        }
        Ok(())
    }

    #[test]
    fn redacting_recorder_scrubs_authentication_material_before_storage() {
        let recorder = redacting_recorder(
            SessionRecordLevel::Full,
            &SshAuthMethod::password("login-secret"),
            Some("enable-secret"),
        );
        recorder
            .record_event(SessionEvent::CommandOutput {
                command: "username admin password login-secret".to_string(),
                mode: "config".to_string(),
                prompt_before: None,
                prompt_after: None,
                fsm_prompt_before: None,
                fsm_prompt_after: None,
                success: true,
                exit_code: None,
                content: "enable-secret accepted".to_string(),
                all: "login-secret enable-secret".to_string(),
            })
            .expect("record event");

        let jsonl = recorder.to_jsonl().expect("serialize recording");
        assert!(!jsonl.contains("login-secret"));
        assert!(!jsonl.contains("enable-secret"));
        assert!(jsonl.contains("***"));
    }

    #[test]
    fn redacting_recorder_scrubs_every_secret_bearing_auth_method() {
        let methods = [
            SshAuthMethod::private_key(
                "private-key-material",
                Some("private-key-passphrase".to_string()),
            ),
            SshAuthMethod::private_key_file(
                "/run/secrets/id_ed25519",
                Some("file-key-passphrase".to_string()),
            ),
        ];
        let secrets = [
            ["private-key-material", "private-key-passphrase"].as_slice(),
            ["file-key-passphrase"].as_slice(),
        ];

        for (auth, auth_secrets) in methods.iter().zip(secrets) {
            let recorder = redacting_recorder(SessionRecordLevel::Full, auth, None);
            recorder
                .record_event(SessionEvent::CommandOutput {
                    command: auth_secrets.join(" "),
                    mode: "exec".to_string(),
                    prompt_before: None,
                    prompt_after: None,
                    fsm_prompt_before: None,
                    fsm_prompt_after: None,
                    success: true,
                    exit_code: None,
                    content: auth_secrets.join(" "),
                    all: auth_secrets.join(" "),
                })
                .expect("record event");
            let jsonl = recorder.to_jsonl().expect("serialize recording");
            for secret in auth_secrets {
                assert!(!jsonl.contains(secret));
            }
        }
    }
}
