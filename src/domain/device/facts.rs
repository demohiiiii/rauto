use serde_json::Value;

const DEVICE_MODEL_FACT_KEYS: &[&str] = &[
    "HARDWARE",
    "MODEL",
    "MODEL_NAME",
    "CHASSIS",
    "PRODUCT",
    "PRODUCT_NAME",
    "SYSTEM_PRODUCT_NAME",
    "PID",
    "PLATFORM",
];
const SOFTWARE_VERSION_FACT_KEYS: &[&str] = &[
    "VERSION",
    "SOFTWARE_VERSION",
    "OS_VERSION",
    "JUNOS_VERSION",
    "VRP_VERSION",
    "PRODUCT_VERSION",
    "IMAGE",
    "RELEASE",
    "OS",
];
const SERIAL_NUMBER_FACT_KEYS: &[&str] = &[
    "SERIAL",
    "SERIAL_NUMBER",
    "SERIALNUMBER",
    "SYSTEM_SERIAL_NUMBER",
    "DEVICE_SERIAL_NUMBER",
    "CHASSIS_SERIAL",
    "CHASSIS_SERIAL_NUMBER",
    "SERIAL_NUM",
    "PRODUCT_SERIAL",
    "SYSTEM_SERIAL",
    "ESN",
    "SN",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceFacts {
    pub device_model: Option<String>,
    pub software_version: Option<String>,
    pub serial_number: Option<String>,
}

pub fn extract_device_facts(parsed_output: &Value) -> DeviceFacts {
    let rows = match parsed_output {
        Value::Array(rows) => rows.as_slice(),
        Value::Object(_) => std::slice::from_ref(parsed_output),
        _ => return DeviceFacts::default(),
    };
    if let Some(facts) = inventory_facts(rows) {
        return facts;
    }
    let first_value = |keys: &[&str]| {
        rows.iter()
            .find_map(|row| fact_value_from_record(row, keys))
    };
    DeviceFacts {
        device_model: first_value(DEVICE_MODEL_FACT_KEYS),
        software_version: first_value(SOFTWARE_VERSION_FACT_KEYS),
        serial_number: first_value(SERIAL_NUMBER_FACT_KEYS),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InventoryRole {
    Component,
    Member,
    Chassis,
}

fn inventory_role(row: &Value) -> Option<InventoryRole> {
    use InventoryRole::{Chassis, Component, Member};

    if let Some(slot) = field(row, "SLOT_TYPE")
        && field(row, "DEVICE_SERIAL_NUMBER").is_some()
    {
        return Some(match slot.as_str()?.trim().to_ascii_lowercase().as_str() {
            "chassis" | "" => Chassis,
            "slot" => Member,
            _ => Component,
        });
    }
    field(row, "SN")?;
    field(row, "PID")?;
    field(row, "DESCR")?;
    let version = field(row, "VID")?.as_str()?;
    if let Some(port) = field(row, "PORT") {
        return Some(
            if port.as_str()?.trim().is_empty() && !version.trim().is_empty() {
                Chassis
            } else {
                Component
            },
        );
    }
    let name = field(row, "NAME")?.as_str()?.trim().to_ascii_lowercase();
    let number = name
        .strip_prefix("switch ")
        .or_else(|| name.strip_prefix("chassis "))
        .unwrap_or(&name);
    Some(match name.as_str() {
        "chassis" | "system" | "switch" | "router" => Chassis,
        _ if name.ends_with(" chassis") => Chassis,
        _ if number.parse::<u32>().is_ok() => Member,
        _ => Component,
    })
}

fn inventory_facts(rows: &[Value]) -> Option<DeviceFacts> {
    let mut selected = None;
    let mut ambiguous = false;
    for row in rows {
        let role = inventory_role(row)?;
        match selected {
            Some((best, _)) if role < best => continue,
            Some((best, _)) if role == best => ambiguous = true,
            _ => {
                selected = Some((role, row));
                ambiguous = false;
            }
        }
    }
    let (role, row) = selected?;
    if ambiguous || role == InventoryRole::Component {
        return Some(DeviceFacts::default());
    }
    Some(DeviceFacts {
        device_model: fact_value_from_record(row, &["PID", "DEVICE_NAME"]),
        software_version: fact_value_from_record(row, SOFTWARE_VERSION_FACT_KEYS),
        serial_number: fact_value_from_record(row, SERIAL_NUMBER_FACT_KEYS),
    })
}

fn field<'record>(record: &'record Value, key: &str) -> Option<&'record Value> {
    record
        .as_object()?
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn fact_value_from_record(record: &Value, candidate_keys: &[&str]) -> Option<String> {
    candidate_keys
        .iter()
        .find_map(|key| field(record, key).and_then(fact_scalar_text))
}

fn fact_scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => first_fact_text(text).map(str::to_owned),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(boolean) => Some(boolean.to_string()),
        Value::Array(values) => values.iter().find_map(fact_scalar_text),
        Value::Null | Value::Object(_) => None,
    }
}

pub(crate) fn first_fact_text(text: &str) -> Option<&str> {
    let text = text.trim();
    let Some(items) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return (!text.is_empty()).then_some(text);
    };
    items
        .split(',')
        .map(str::trim)
        .find(|item| !item.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_facts_case_insensitively() {
        let facts = extract_device_facts(&json!([{
            "model": "C9300-24T",
            "software_version": "17.9.4"
        }]));

        assert_eq!(facts.device_model.as_deref(), Some("C9300-24T"));
        assert_eq!(facts.software_version.as_deref(), Some("17.9.4"));
    }

    #[test]
    fn ignores_unrelated_or_empty_values() {
        assert_eq!(extract_device_facts(&Value::Null), DeviceFacts::default());
        assert_eq!(
            extract_device_facts(&json!([{"HOSTNAME": "edge-01", "MODEL": "  "}])),
            DeviceFacts::default()
        );
    }

    #[test]
    fn extracts_optional_serial_number_aliases() {
        let facts = extract_device_facts(&json!([{"SN": " SN-123 "}]));

        assert_eq!(facts.serial_number.as_deref(), Some("SN-123"));
    }

    #[test]
    fn inventory_does_not_combine_a_chassis_model_with_a_member_serial() {
        let member =
            json!({"SLOT_TYPE": "Slot", "DEVICE_NAME": "Board", "DEVICE_SERIAL_NUMBER": "MB01"});
        let chassis =
            json!({"SLOT_TYPE": "Chassis", "DEVICE_NAME": "S12500", "DEVICE_SERIAL_NUMBER": ""});
        for rows in [json!([member, chassis]), json!([chassis, member])] {
            let facts = extract_device_facts(&rows);
            assert_eq!(facts.device_model.as_deref(), Some("S12500"));
            assert_eq!(facts.serial_number, None);
        }
    }

    #[test]
    fn inventory_requires_a_unique_device_or_member() {
        let switch = |name: &str, serial: &str| json!({"NAME": name, "DESCR": "Catalyst", "PID": "C9300", "VID": "V01", "SN": serial});
        let first = switch("Switch 1", "MEMBER1");
        let second = switch("Switch 2", "MEMBER2");
        let power = switch("Switch 1 - Power Supply A", "PSU123");
        let facts = extract_device_facts(&json!([power, first]));
        assert_eq!(facts.serial_number.as_deref(), Some("MEMBER1"));
        assert_eq!(
            extract_device_facts(&json!([first, second])),
            DeviceFacts::default()
        );
        let chassis = switch("Chassis", "MAIN");
        let facts = extract_device_facts(&json!([first, second, chassis]));
        assert_eq!(facts.serial_number.as_deref(), Some("MAIN"));
    }

    #[test]
    fn custom_facts_keep_generic_field_matching() {
        let facts = extract_device_facts(&json!({"NAME": "edge", "PID": "MX204", "SN": "JN123"}));
        assert_eq!(facts.device_model.as_deref(), Some("MX204"));
        assert_eq!(facts.serial_number.as_deref(), Some("JN123"));
    }

    #[test]
    fn serial_lists_use_the_first_nonempty_value_and_allow_fallback() {
        for serial in [
            json!(["", "SN-001", "SN-002"]),
            json!("[ , SN-001, SN-002]"),
        ] {
            let facts = extract_device_facts(&json!({"SERIAL": serial}));
            assert_eq!(facts.serial_number.as_deref(), Some("SN-001"));
        }
        let facts = extract_device_facts(&json!({"SERIAL": "[]", "SN": "rack[3]-01"}));
        assert_eq!(facts.serial_number.as_deref(), Some("rack[3]-01"));
        assert_eq!(
            extract_device_facts(&json!({"SERIAL": "[ ]"})).serial_number,
            None
        );
    }
}
