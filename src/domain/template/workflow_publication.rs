use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Publication {
    #[serde(default)]
    pub allow_submit: bool,
    pub description: String,
    pub risk: Risk,
    pub parameters: BTreeMap<String, Parameter>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Risk {
    ReadOnly,
    Change,
    High,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Parameter {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    description: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    default: Option<Value>,
    #[serde(
        rename = "enum",
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    choices: Option<Vec<Value>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    minimum: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    maximum: Option<i64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    max_length: Option<u16>,
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    String,
    Integer,
    Boolean,
}

impl Parameter {
    fn accepts(&self, value: &Value) -> bool {
        self.choices
            .as_ref()
            .is_none_or(|choices| choices.contains(value))
            && self.valid_scalar(value)
    }

    fn valid_scalar(&self, value: &Value) -> bool {
        match self.kind {
            Kind::String => value.as_str().is_some_and(|text| {
                !text.chars().any(char::is_control)
                    && text.chars().count() <= usize::from(self.max_length.unwrap_or(1024))
            }),
            Kind::Integer => value.as_i64().is_some_and(|number| {
                (self.minimum.unwrap_or(-MAX_SAFE_INTEGER)
                    ..=self.maximum.unwrap_or(MAX_SAFE_INTEGER))
                    .contains(&number)
            }),
            Kind::Boolean => value.is_boolean(),
        }
    }

    fn valid(&self) -> bool {
        let min = self.minimum.unwrap_or(-MAX_SAFE_INTEGER);
        let max = self.maximum.unwrap_or(MAX_SAFE_INTEGER);
        self.description.len() <= 1024
            && min >= -MAX_SAFE_INTEGER
            && max <= MAX_SAFE_INTEGER
            && min <= max
            && (self.kind == Kind::Integer || (self.minimum.is_none() && self.maximum.is_none()))
            && self
                .max_length
                .is_none_or(|len| self.kind == Kind::String && (1..=1024).contains(&len))
            && self.choices.as_ref().is_none_or(|choices| {
                (1..=100).contains(&choices.len())
                    && choices.iter().enumerate().all(|(index, value)| {
                        self.valid_scalar(value) && !choices[..index].contains(value)
                    })
            })
            && self
                .default
                .as_ref()
                .is_none_or(|value| self.accepts(value))
    }
}

impl Publication {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.description.trim().is_empty() && self.description.len() <= 2048,
            "provide a public description of up to 2048 bytes"
        );
        ensure!(self.parameters.len() <= 64, "too many workflow parameters");
        for (name, parameter) in &self.parameters {
            ensure!(
                name.len() <= 64
                    && name.starts_with(|ch: char| ch.is_ascii_alphabetic())
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                    && !matches!(
                        name.as_str(),
                        "vars"
                            | "connection"
                            | "now"
                            | "defaults"
                            | "host"
                            | "port"
                            | "name"
                            | "connection_name"
                            | "device_profile"
                            | "username"
                            | "password"
                            | "enable_password"
                            | "private_key"
                            | "token"
                    ),
                "invalid or reserved workflow parameter name"
            );
            ensure!(parameter.valid(), "invalid schema for parameter '{name}'");
            ensure!(
                !self.allow_submit || parameter.kind != Kind::String || parameter.choices.is_some(),
                "executable workflow string parameter '{name}' requires an enum"
            );
        }
        Ok(())
    }

    #[cfg(feature = "server")]
    pub fn resolve(
        &self,
        mut values: BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, ParameterError> {
        if values
            .keys()
            .any(|name| !self.parameters.contains_key(name))
        {
            return Err(ParameterError::Unknown);
        }
        for (name, parameter) in &self.parameters {
            match values.get(name) {
                Some(value) if !parameter.accepts(value) => {
                    return Err(ParameterError::Invalid(name.clone()));
                }
                Some(_) => (),
                None => {
                    if let Some(value) = &parameter.default {
                        values.insert(name.clone(), value.clone());
                    } else if parameter.required {
                        return Err(ParameterError::Missing(name.clone()));
                    }
                }
            }
        }
        Ok(values)
    }
}

#[cfg(feature = "server")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum ParameterError {
    #[error("Unknown workflow parameter")]
    Unknown,
    #[error("Missing required parameter: {0}")]
    Missing(String),
    #[error("Invalid value for parameter: {0}")]
    Invalid(String),
}

#[cfg(feature = "server")]
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlanBlocker {
    TargetDisabled,
    IncompleteEndpoint,
    CredentialUnavailable,
    UnsupportedProfile,
    MissingVariable,
    InvalidTemplate,
    InvalidControl,
    InvalidWorkflow,
    ExecutionPolicyDenied,
}

#[cfg(feature = "server")]
impl From<crate::RenderError> for PlanBlocker {
    fn from(error: crate::RenderError) -> Self {
        use crate::workflow_template::WorkflowFailureKind;
        match error {
            crate::RenderError::Workflow(failure) => match failure.kind() {
                WorkflowFailureKind::MissingVariable => Self::MissingVariable,
                WorkflowFailureKind::Template => Self::InvalidTemplate,
                WorkflowFailureKind::Control => Self::InvalidControl,
            },
            crate::RenderError::Undefined => Self::MissingVariable,
            _ => Self::InvalidTemplate,
        }
    }
}
