use anyhow::Result;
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
