//! Collector-owned TextFSM extraction and bounded Rhai normalization.
use super::identifier;
use anyhow::{Context, Result, bail};
use rhai::{AST, Dynamic, Engine, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

pub const MAX_DATA_BYTES: usize = 64 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Normalizer {
    /// None selects IETF configuration delivery; Some selects an operational dataset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_id: Option<String>,
    pub id: String,
    pub version: String,
    /// Omit only when the device already returns JSON.
    #[serde(default)]
    pub textfsm: Option<String>,
    pub script: String,
    /// Complete declares coverage of the entire bound configuration or dataset.
    #[serde(default)]
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizerBinding {
    pub profile: String,
    pub format: String,
    pub normalizer_id: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Normalized {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_id: Option<String>,
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
    pub provenance: Provenance,
    pub complete: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extensions {
    pub namespaces: Vec<String>,
    #[serde(default)]
    pub upserts: Vec<Extension>,
    #[serde(default)]
    pub deletes: Vec<ExtensionId>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub id: ExtensionId,
    pub data: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionId {
    pub namespace: String,
    pub entity_path: Vec<PathElement>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathElement {
    pub name: String,
    pub keys: std::collections::BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub parser_id: String,
    pub parser_version: String,
    pub code_digest: String,
    pub format: String,
    pub template_digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptOutput {
    data: Value,
    #[serde(default)]
    extensions: Option<Extensions>,
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", crate::domain::sha256_hex(bytes))
}

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(10_000_000)
        .set_max_call_levels(32)
        .set_max_expr_depths(64, 32)
        .set_max_string_size(MAX_DATA_BYTES)
        .set_max_array_size(100_000)
        .set_max_map_size(100_000);
    engine.disable_symbol("eval");
    engine.disable_symbol("import");
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});
    let started = Instant::now();
    engine.on_progress(move |_| {
        (started.elapsed() > Duration::from_secs(5)).then_some(Dynamic::UNIT)
    });
    engine.register_fn(
        "ipv4_prefix",
        |mask: &str| -> Result<i64, Box<rhai::EvalAltResult>> {
            let mask = mask
                .parse::<std::net::Ipv4Addr>()
                .map(u32::from)
                .map_err(|_| Box::<rhai::EvalAltResult>::from("invalid IPv4 netmask"))?;
            let prefix = mask.leading_ones();
            if mask != u32::MAX.checked_shl(32 - prefix).unwrap_or(0) {
                return Err("non-contiguous IPv4 netmask".into());
            }
            Ok(i64::from(prefix))
        },
    );
    engine.register_fn(
        "ipv4_network",
        |address: &str, mask: &str| -> Result<String, Box<rhai::EvalAltResult>> {
            let address = address
                .parse::<std::net::Ipv4Addr>()
                .map(u32::from)
                .map_err(|_| Box::<rhai::EvalAltResult>::from("invalid IPv4 address"))?;
            let mask = if mask.contains('.') {
                mask.parse::<std::net::Ipv4Addr>()
                    .map(u32::from)
                    .map_err(|_| Box::<rhai::EvalAltResult>::from("invalid IPv4 netmask"))?
            } else {
                let prefix = mask
                    .parse::<u32>()
                    .ok()
                    .filter(|prefix| *prefix <= 32)
                    .ok_or("invalid IPv4 prefix length")?;
                u32::MAX.checked_shl(32 - prefix).unwrap_or(0)
            };
            let prefix = mask.leading_ones();
            if mask != u32::MAX.checked_shl(32 - prefix).unwrap_or(0) {
                return Err("non-contiguous IPv4 netmask".into());
            }
            Ok(format!(
                "{}/{prefix}",
                std::net::Ipv4Addr::from(address & mask)
            ))
        },
    );
    engine
}

fn compile(engine: &Engine, normalizer: &Normalizer) -> Result<AST> {
    static CACHE: OnceLock<Mutex<VecDeque<(String, AST)>>> = OnceLock::new();
    let digest = digest(normalizer.script.as_bytes());
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(ast) = cache
        .lock()
        .map_err(|_| anyhow::anyhow!("normalizer cache unavailable"))?
        .iter()
        .find(|(key, _)| key == &digest)
        .map(|(_, ast)| ast.clone())
    {
        return Ok(ast);
    }
    let ast = engine.compile(&normalizer.script).map_err(|_| {
        anyhow::anyhow!(
            "invalid Rhai script in {}@{}",
            normalizer.id,
            normalizer.version
        )
    })?;
    if !ast
        .iter_functions()
        .any(|function| function.name == "normalize" && function.params.len() == 1)
    {
        bail!("normalizer must export normalize(input)");
    }
    let mut cache = cache
        .lock()
        .map_err(|_| anyhow::anyhow!("normalizer cache unavailable"))?;
    if cache.len() >= 32 {
        cache.pop_front();
    }
    cache.push_back((digest, ast.clone()));
    Ok(ast)
}

impl Normalizer {
    pub fn validate_collection(&self, kind: &str) -> Result<()> {
        if (kind != "running") != self.dataset_id.is_some() {
            bail!(
                "running requires a configuration normalizer; show objects require a normalizer with dataset_id"
            );
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(id) = &self.dataset_id {
            identifier(id)?;
            if id.len() > 64 {
                bail!("dataset_id exceeds 64 bytes");
            }
        }
        identifier(&self.id)?;
        identifier(&self.version)?;
        if self.script.is_empty()
            || self.script.len() > MAX_SOURCE_BYTES
            || self
                .textfsm
                .as_ref()
                .is_some_and(|text| text.is_empty() || text.len() > MAX_SOURCE_BYTES)
        {
            bail!("normalizer source must be nonempty and at most 256 KiB");
        }
        if let Some(text) = &self.textfsm {
            textfsm_rust::Template::parse_str(text)
                .map_err(|_| anyhow::anyhow!("invalid normalizer TextFSM template"))?;
        }
        compile(&engine(), self)?;
        Ok(())
    }
}

impl NormalizerBinding {
    pub fn validate(&self) -> Result<()> {
        for value in [
            &self.profile,
            &self.format,
            &self.normalizer_id,
            &self.version,
        ] {
            identifier(value)?;
        }
        if self.profile == "autodetect" {
            bail!("normalizer bindings require a concrete device profile");
        }
        Ok(())
    }
}

/// Scripts receive extracted/device JSON and metadata without runtime credentials or report authority.
pub fn normalize(
    normalizer: &Normalizer,
    profile: &str,
    format: &str,
    content: &str,
) -> Result<Normalized> {
    if content.len() > MAX_DATA_BYTES || content.trim().is_empty() || content.contains('\0') {
        bail!("invalid normalization input size or content");
    }
    normalizer.validate()?;
    let rows: Value = if let Some(template) = &normalizer.textfsm {
        let template = textfsm_rust::Template::parse_str(template)
            .map_err(|_| anyhow::anyhow!("invalid normalizer TextFSM template"))?;
        let mut parser = template.parser();
        let mut rows = parser
            .parse_text_into::<Value>(content)
            .map_err(|_| anyhow::anyhow!("normalizer TextFSM extraction failed"))?;
        if rows.len() > 100_000 {
            bail!("normalizer extracted too many rows");
        }
        // Nonempty source with no matches must never publish an empty complete baseline.
        if rows.is_empty() {
            bail!("normalizer TextFSM template matched no records");
        }
        for row in &mut rows {
            if let Some(columns) = row.as_object_mut() {
                for value in columns.values_mut() {
                    if value.is_null() {
                        *value = Value::String(String::new());
                    }
                }
            }
        }
        serde_json::to_value(rows)?
    } else {
        serde_json::from_str(content)
            .context("normalizer requires device JSON or a TextFSM template")?
    };
    let input = serde_json::json!({"rows": rows, "profile": profile, "format": format});
    let input = json_to_dynamic(&input, 0)?;
    let engine = engine();
    let ast = compile(&engine, normalizer)?;
    let result: Dynamic = engine
        .call_fn(&mut Scope::new(), &ast, "normalize", (input,))
        .map_err(|_| {
            anyhow::anyhow!(
                "Rhai normalization failed or exceeded its budget ({}@{})",
                normalizer.id,
                normalizer.version
            )
        })?;
    let json = dynamic_to_json(result, 0)?;
    let bytes = serde_json::to_vec(&json)?;
    if bytes.len() > MAX_DATA_BYTES {
        bail!("normalized output exceeds 64 MiB");
    }
    let output: ScriptOutput = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid normalizer output contract"))?;
    if !output.data.is_object() {
        bail!("normalizer data and extensions must be JSON objects");
    }
    if output
        .extensions
        .as_ref()
        .is_some_and(|extensions| !extensions.deletes.is_empty())
    {
        bail!(
            "extension deletes require delta semantics; current normalizers support complete/partial only"
        );
    }
    if normalizer.dataset_id.is_some() && output.extensions.is_some() {
        bail!("operational datasets cannot contain configuration extensions");
    }
    Ok(Normalized {
        dataset_id: normalizer.dataset_id.clone(),
        data: output.data,
        extensions: output.extensions,
        complete: normalizer.complete,
        provenance: Provenance {
            parser_id: normalizer.id.clone(),
            parser_version: normalizer.version.clone(),
            code_digest: digest(&serde_json::to_vec(normalizer)?),
            format: format.into(),
            template_digest: normalizer
                .textfsm
                .as_ref()
                .map(|text| digest(text.as_bytes())),
        },
    })
}

fn json_to_dynamic(value: &Value, depth: usize) -> Result<Dynamic> {
    if depth > 64 {
        bail!("normalizer input nesting exceeds 64 levels");
    }
    if value.as_array().is_some_and(|v| v.len() > 100_000)
        || value.as_object().is_some_and(|v| v.len() > 100_000)
    {
        bail!("normalizer input collection exceeds 100000 entries");
    }
    Ok(match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(value) => (*value).into(),
        Value::String(value) => value.clone().into(),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                value.into()
            } else if value.is_f64() {
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .context("nonfinite JSON number")?
                    .into()
            } else {
                bail!("Rhai input integer exceeds signed 64-bit range; encode it as a string");
            }
        }
        Value::Array(values) => values
            .iter()
            .map(|value| json_to_dynamic(value, depth + 1))
            .collect::<Result<rhai::Array>>()?
            .into(),
        Value::Object(values) => values
            .iter()
            .map(|(k, v)| Ok((k.clone().into(), json_to_dynamic(v, depth + 1)?)))
            .collect::<Result<rhai::Map>>()?
            .into(),
    })
}

fn dynamic_to_json(value: Dynamic, depth: usize) -> Result<Value> {
    if depth > 64 {
        bail!("normalizer output nesting exceeds 64 levels");
    }
    if value.is_unit() {
        return Ok(Value::Null);
    }
    if value.is::<bool>() {
        return Ok(Value::Bool(value.cast()));
    }
    if value.is::<rhai::INT>() {
        return Ok(Value::from(value.cast::<rhai::INT>()));
    }
    if value.is::<rhai::FLOAT>() {
        return serde_json::Number::from_f64(value.cast())
            .map(Value::Number)
            .context("nonfinite normalizer output");
    }
    if value.is::<rhai::ImmutableString>() {
        return Ok(Value::String(value.cast::<rhai::ImmutableString>().into()));
    }
    if value.is::<rhai::Array>() {
        return value
            .cast::<rhai::Array>()
            .into_iter()
            .map(|value| dynamic_to_json(value, depth + 1))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array);
    }
    if value.is::<rhai::Map>() {
        return value
            .cast::<rhai::Map>()
            .into_iter()
            .map(|(key, value)| Ok((key.to_string(), dynamic_to_json(value, depth + 1)?)))
            .collect::<Result<serde_json::Map<_, _>>>()
            .map(Value::Object);
    }
    bail!("normalizer output contains a non-JSON type")
}

pub fn bundled() -> Vec<(Normalizer, Vec<NormalizerBinding>)> {
    let cisco = Normalizer {
        dataset_id: None,
        id: "builtin.cisco-ios".into(),
        version: "1".into(),
        complete: true,
        textfsm: Some(include_str!("../../../assets/netfact-normalizers/cisco-ios.textfsm").into()),
        script: include_str!("../../../assets/netfact-normalizers/cisco-ios.rhai").into(),
    };
    let binding = NormalizerBinding {
        profile: "cisco_ios".into(),
        format: "cisco-ios-running-config".into(),
        normalizer_id: cisco.id.clone(),
        version: cisco.version.clone(),
    };
    let huawei = Normalizer {
        dataset_id: None,
        id: "builtin.huawei-vrp".into(),
        version: "1".into(),
        complete: true,
        textfsm: Some(
            include_str!("../../../assets/netfact-normalizers/huawei-vrp.textfsm").into(),
        ),
        script: include_str!("../../../assets/netfact-normalizers/huawei-vrp.rhai").into(),
    };
    let huawei_binding = NormalizerBinding {
        profile: "huawei".into(),
        format: "huawei-vrp-running-config".into(),
        normalizer_id: huawei.id.clone(),
        version: huawei.version.clone(),
    };
    let routes = Normalizer {
        dataset_id: Some("routing.ipv4".into()),
        id: "builtin.huawei-vrp-ipv4-routes".into(),
        version: "2".into(),
        complete: true,
        textfsm: Some(
            include_str!("../../../assets/netfact-normalizers/huawei-vrp-ipv4-routes.textfsm")
                .into(),
        ),
        script: include_str!("../../../assets/netfact-normalizers/huawei-vrp-ipv4-routes.rhai")
            .into(),
    };
    let route_binding = NormalizerBinding {
        profile: "huawei".into(),
        format: "huawei-vrp-ipv4-routes".into(),
        normalizer_id: routes.id.clone(),
        version: routes.version.clone(),
    };
    vec![
        (cisco, vec![binding]),
        (huawei, vec![huawei_binding]),
        (routes, vec![route_binding]),
    ]
}

#[cfg(test)]
mod huawei_tests;

#[cfg(test)]
mod route_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizer_digest_preserves_the_sha256_wire_format() {
        assert_eq!(
            digest(b"abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn json_normalizer(script: &str) -> Normalizer {
        Normalizer {
            dataset_id: None,
            id: "vendor.test".into(),
            version: "1".into(),
            textfsm: None,
            script: script.into(),
            complete: false,
        }
    }

    #[test]
    fn dataset_declarations_select_delivery_type_and_are_frozen_in_results() {
        let mut normalizer = json_normalizer("fn normalize(input) { #{data: input.rows} }");
        assert!(normalizer.validate_collection("running").is_ok());
        assert!(normalizer.validate_collection("route").is_err());
        normalizer.dataset_id = Some("routing.ipv4".into());
        assert!(normalizer.validate_collection("running").is_err());
        assert!(normalizer.validate_collection("route").is_ok());
        let result = normalize(&normalizer, "test", "routes", "{}").unwrap();
        normalizer.dataset_id = Some("routing.ipv6".into());
        assert_eq!(result.dataset_id.as_deref(), Some("routing.ipv4"));
        for id in [
            "".to_owned(),
            "a".repeat(65),
            "路".repeat(22),
            "bad\nname".into(),
        ] {
            normalizer.dataset_id = Some(id);
            assert!(normalizer.validate().is_err());
        }
        normalizer.dataset_id = Some("routing.ipv4".into());
        normalizer.script =
            "fn normalize(input) { #{data: #{}, extensions: #{namespaces: []}} }".into();
        assert!(normalize(&normalizer, "test", "routes", "{}").is_err());
    }

    #[test]
    fn textfsm_and_rhai_map_fields_and_retain_private_properties() {
        let normalizer = bundled().remove(0).0;
        let result = normalize(&normalizer, "cisco_ios", "cisco-ios-running-config",
            "hostname edge\ninterface GigabitEthernet0/1\n description uplink\n ip address 192.0.2.1 255.255.255.0\n switchport mode trunk\n!\ninterface Loopback0\n shutdown\n!\nend\n").unwrap();
        let rows = result.data["ietf-interfaces:interfaces"]["interface"]
            .as_array()
            .unwrap();
        assert_eq!(rows[0]["name"], "GigabitEthernet0/1");
        assert_eq!(rows[0]["description"], "uplink");
        assert_eq!(rows[0]["ietf-ip:ipv4"]["address"][0]["prefix-length"], 24);
        assert_eq!(rows[1]["enabled"], false);
        assert_eq!(result.extensions.as_ref().unwrap().upserts.len(), 2);
        assert!(result.provenance.template_digest.is_some());
        assert!(result.complete);
    }

    #[test]
    fn scripts_return_values_directly_and_each_invocation_has_fresh_state() {
        let normalizer =
            json_normalizer("fn normalize(input) { input.rows.counter += 1; #{data: input.rows} }");
        for _ in 0..2 {
            let result = normalize(
                &normalizer,
                "fortinet",
                "example",
                r#"{"counter":0,"enabled":true}"#,
            )
            .unwrap();
            assert_eq!(result.data, json!({"counter":1,"enabled":true}));
        }
    }

    #[test]
    fn malformed_data_unknown_outputs_and_invalid_types_fail_before_delivery() {
        for script in [
            "fn normalize(input) { #{data: [], authority: \"admin\"} }",
            "fn normalize(input) { #{data: #{}, scope: \"complete\"} }",
            "fn normalize(input) { #{data: #{}, extensions: #{unknown: true}} }",
            "fn normalize(input) { #{data: #{}, extensions: #{namespaces: [], deletes: [#{namespace: \"vendor.test\", entity_path: []}]}} }",
        ] {
            assert!(normalize(&json_normalizer(script), "test", "json", "{}").is_err());
        }
        let error = normalize(
            &json_normalizer("fn normalize(input) { #{data: #{}, extensions: #{namespaces: input.rows.secret}} }"),
            "test", "json", r#"{"secret":"private-value"}"#,
        ).unwrap_err();
        assert!(!format!("{error:#}").contains("private-value"));
        let normalizer = bundled().remove(0).0;
        assert!(
            normalize(
                &normalizer,
                "cisco_ios",
                "config",
                "interface Loopback0\ninterface Loopback0\n"
            )
            .is_err()
        );
        assert!(
            normalize(
                &normalizer,
                "cisco_ios",
                "config",
                "interface Ethernet1\n ip address 192.0.2.1 255.0.255.0\n"
            )
            .is_err()
        );
    }

    #[test]
    fn runaway_scripts_are_stopped_and_host_access_is_unavailable() {
        let normalizer = json_normalizer("fn normalize(input) { loop {} }");
        let started = Instant::now();
        assert!(normalize(&normalizer, "test", "json", "{}").is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        for script in [
            "import \"secret\" as secret; fn normalize(input) { #{data: #{}} }",
            "fn normalize(input) { eval(\"loop {}\") }",
            "fn normalize(input) { read_file(\"/etc/passwd\") }",
        ] {
            assert!(normalize(&json_normalizer(script), "test", "json", "{}").is_err());
        }
    }

    #[test]
    fn textfsm_records_keep_lists_and_define_empty_scalar_values() {
        let mut normalizer =
            json_normalizer("fn normalize(input) { #{data: #{rows: input.rows}} }");
        normalizer.textfsm = Some("Value Required GROUP (\\S+)\nValue List MEMBER (\\S+)\nValue OPTIONAL (\\S+)\n\nStart\n  ^group ${GROUP}$$ -> Members\n\nMembers\n  ^ member ${MEMBER}$$\n  ^!$$ -> Record Start\n".into());
        let output = normalize(
            &normalizer,
            "test",
            "group",
            "group ports\n member port1\n member port2\n!\n",
        )
        .unwrap();
        assert_eq!(output.data["rows"][0]["member"], json!(["port1", "port2"]));
        assert_eq!(output.data["rows"][0]["optional"], "");
    }

    #[test]
    fn json_integer_round_trips_without_float_or_arbitrary_precision_wrappers() {
        let normalizer = json_normalizer("fn normalize(input) { #{data: input.rows} }");
        let result = normalize(
            &normalizer,
            "test",
            "json",
            r#"{"counter":9223372036854775807,"id":"18446744073709551615"}"#,
        )
        .unwrap();
        assert_eq!(result.data["counter"].as_i64(), Some(i64::MAX));
        assert_eq!(result.data["id"], "18446744073709551615");
        assert!(
            normalize(
                &normalizer,
                "test",
                "json",
                r#"{"counter":18446744073709551615}"#
            )
            .is_err()
        );
    }
}
