use serde_json::Value;

pub(crate) fn is_sensitive_key_name(key: &str) -> bool {
    let normalized = key.trim().to_ascii_lowercase().replace('-', "_");
    normalized.contains("password")
        || normalized.contains("passwd")
        || normalized.contains("passphrase")
        || normalized == "pass"
        || normalized.ends_with("_pass")
        || normalized.contains("secret")
        || normalized.contains("token")
        || normalized == "enable_password"
        || normalized.contains("private_key")
}

fn collect_sensitive_strings(value: &Value, parent_key: Option<&str>, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                collect_sensitive_strings(item, Some(key), out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_sensitive_strings(item, parent_key, out);
            }
        }
        Value::String(text) => {
            if let Some(key) = parent_key
                && is_sensitive_key_name(key)
                && !text.is_empty()
            {
                out.push(text.clone());
            }
        }
        _ => {}
    }
}

#[derive(Default, Clone)]
pub(crate) struct Redactor(Vec<String>);

impl Redactor {
    pub(crate) fn merge(&mut self, other: Self) {
        self.0.extend(other.0);
        self.normalize();
    }

    pub(crate) fn include(&mut self, value: &Value) {
        collect_sensitive_strings(value, None, &mut self.0);
        self.normalize();
    }

    fn normalize(&mut self) {
        self.0
            .sort_unstable_by(|left, right| right.len().cmp(&left.len()).then(left.cmp(right)));
        self.0.dedup();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn redact(&self, text: &mut String) {
        for secret in &self.0 {
            if text.contains(secret) {
                *text = text.replace(secret, "******");
            }
        }
    }

    pub(crate) fn redact_json(&self, value: &mut Value) {
        if !self.is_empty() {
            redact_preview_strings(value, &|text| self.redact(text));
        }
    }

    pub(crate) fn redact_data(&self, value: &mut Value) {
        if !self.is_empty() {
            visit_strings(value, &|text| self.redact(text), Scope::Data);
        }
    }

    pub(crate) fn redact_result(&self, value: &mut Value) {
        if !self.is_empty() {
            redact_result_strings(value, &|text| self.redact(text));
        }
    }

    pub(crate) fn masked(&self, mut text: String) -> String {
        self.redact(&mut text);
        text
    }
}

pub fn sanitize_rendered_output(rendered: &str, context: &Value) -> String {
    let mut redactor = Redactor::default();
    redactor.include(context);
    redactor.masked(rendered.to_owned())
}

pub fn redact_preview_json(value: &mut Value, context: &Value) {
    let mut redactor = Redactor::default();
    redactor.include(context);
    redactor.include(value);
    redactor.redact_json(value);
}

pub(crate) fn redact_preview_strings(value: &mut Value, redact: &impl Fn(&mut String)) {
    visit_strings(value, redact, Scope::Preview);
}

pub(crate) fn redact_result_strings(value: &mut Value, redact: &impl Fn(&mut String)) {
    visit_strings(value, redact, Scope::ExecutionResult);
}

#[derive(Clone, Copy)]
enum Scope {
    Preview,
    Data,
    ExecutionResult,
}

fn is_preview_structure_field(key: &str, value: &Value) -> bool {
    matches!(
        (key, value.as_str()),
        (
            "kind",
            Some("command" | "flow" | "tx_workflow" | "loop" | "choice")
        ) | ("rollback_policy", Some("none" | "per_step"))
            | ("multiline_mode", Some("split_lines" | "whole"))
            | ("strategy", Some("serial" | "parallel"))
            | ("mode", Some(_))
    )
}

fn visit_strings(value: &mut Value, redact: &impl Fn(&mut String), scope: Scope) {
    match value {
        Value::String(text) => redact(text),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| visit_strings(value, redact, scope)),
        Value::Object(values) => {
            for (key, value) in values {
                let child = match (scope, key.as_str()) {
                    (
                        Scope::Preview,
                        "vars" | "workflow_vars" | "tx_block_template_vars" | "dyn_params",
                    ) => Scope::Data,
                    (Scope::Preview, _) if is_preview_structure_field(key, value) => continue,
                    (
                        Scope::ExecutionResult,
                        "recording_jsonl" | "execution_state" | "rollback_state" | "status"
                        | "strategy" | "action_kind",
                    ) => continue,
                    _ => scope,
                };
                visit_strings(value, redact, child);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn result_redaction_preserves_previously_masked_recordings_and_status() {
        let mut redactor = Redactor::default();
        redactor.include(&json!({"password":"s"}));
        let recording = r#"{"ts_ms":0,"event":{"kind":"raw_chunk","data":"******"}}"#;
        let mut result = json!({"status":"success", "execution_state":"succeeded", "recording_jsonl":recording, "content":"s"});
        redactor.redact_result(&mut result);
        assert_eq!(result["status"], "success");
        assert_eq!(result["execution_state"], "succeeded");
        assert_eq!(result["recording_jsonl"], recording);
        assert_eq!(result["content"], "******");
        redactor.redact_data(&mut result);
        assert_ne!(result["status"], "success");
    }

    #[test]
    fn preview_preserves_structure_when_secrets_match_type_and_mode_values() {
        let context = json!({"vars":{"api_token":[
            "command", "flow", "none", "per_step", "whole", "split_lines",
            "tx_workflow", "serial", "parallel", "User"
        ]}});
        let mut value = json!({"name":"plan", "stages":[{
            "name":"stage", "strategy":"serial", "jobs":[{
                "strategy":"parallel", "action":{"kind":"tx_workflow", "workflow_vars":{
                    "kind":"command", "mode":"User", "strategy":"serial"
                }, "workflow":{"name":"workflow", "fail_fast":true, "blocks":[{
                    "name":"block", "fail_fast":true, "rollback_policy":"per_step", "steps":[{
                        "run":{"kind":"command", "mode":"User", "multiline_mode":"whole",
                            "command":"echo command User", "dyn_params":{"kind":"command", "mode":"User"},
                            "interaction":{"prompts":[{"patterns":["User"],"response":"command"}]}},
                        "rollback":{"kind":"flow", "steps":[{
                            "mode":"User", "multiline_mode":"split_lines", "command":"undo command"
                        }]}
                    }]
                }, {"name":"other", "rollback_policy":"none", "steps":[]}]}}
            }]
        }]});
        redact_preview_json(&mut value, &context);
        let job = &value["stages"][0]["jobs"][0];
        assert_eq!(value["stages"][0]["strategy"], "serial");
        assert_eq!(job["strategy"], "parallel");
        assert_eq!(job["action"]["kind"], "tx_workflow");
        assert_eq!(job["action"]["workflow_vars"]["kind"], "******");
        assert_eq!(job["action"]["workflow_vars"]["mode"], "******");
        assert_eq!(job["action"]["workflow_vars"]["strategy"], "******");
        let blocks = &job["action"]["workflow"]["blocks"];
        assert_eq!(blocks[0]["rollback_policy"], "per_step");
        assert_eq!(blocks[1]["rollback_policy"], "none");
        let run = &blocks[0]["steps"][0]["run"];
        assert_eq!(run["kind"], "command");
        assert_eq!(run["mode"], "User");
        assert_eq!(run["multiline_mode"], "whole");
        assert_eq!(run["command"], "echo ****** ******");
        assert_eq!(run["dyn_params"]["kind"], "******");
        assert_eq!(run["dyn_params"]["mode"], "******");
        assert_eq!(run["interaction"]["prompts"][0]["patterns"][0], "******");
        assert_eq!(run["interaction"]["prompts"][0]["response"], "******");
        let rollback = &blocks[0]["steps"][0]["rollback"];
        assert_eq!(rollback["kind"], "flow");
        assert_eq!(rollback["steps"][0]["mode"], "User");
        assert_eq!(rollback["steps"][0]["multiline_mode"], "split_lines");
        assert_eq!(rollback["steps"][0]["command"], "undo ******");
    }

    #[test]
    fn previews_mask_context_secrets_without_changing_json_shape() {
        let context = json!({"vars":{"token":"long-secret", "password":"secret", "addresses":["192.0.2.1"]}, "connections":{"peer":{"private_key":"key\nbody"}}});
        let mut value = json!({"blocks":[{"command":"echo long-secret secret key\nbody embedded-key", "prompts":["secret\n"], "dyn_params":{"enable_password":"embedded-key"}}], "count":2, "enabled":true});
        redact_preview_json(&mut value, &context);
        assert_eq!(
            value["blocks"][0]["command"],
            "echo ****** ****** ****** ******"
        );
        assert_eq!(
            value["blocks"][0]["dyn_params"]["enable_password"],
            "******"
        );
        assert_eq!(value["blocks"][0]["prompts"][0], "******\n");
        assert_eq!(value["count"], 2);
        assert_eq!(value["enabled"], true);
    }
}
