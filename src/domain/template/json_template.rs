use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum TemplateValue {
    Object(IndexMap<String, Self>),
    Array(Vec<Self>),
    String(String),
    Number(serde_json::Number),
    Bool(bool),
    Null,
}

pub(crate) fn normalize(content: &str) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&serde_json::from_str::<TemplateValue>(content)?)
}
