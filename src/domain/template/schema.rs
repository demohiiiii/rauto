use super::interactive::IMPLICIT_RUNTIME_VAR_NAMES;
use super::json_template::TemplateValue;
use super::renderer::strict_environment;
use crate::variables::{Hint, inspect_variables};
use anyhow::{Context, Result};
use indexmap::IndexMap;
use std::collections::HashSet;

pub(crate) struct Input {
    pub name: String,
    pub hint: Hint,
    pub required: bool,
}

impl Hint {
    fn merge(self, other: Self) -> Self {
        use Hint::{Boolean, Condition, Integer, Json, MultilineMode, Text};
        match (self, other) {
            (left, right) if left == right => left,
            (Json, _) | (_, Json) => Json,
            (Condition, Text) | (Text, Condition) => Text,
            (Text | Condition, typed) | (typed, Text | Condition) => typed,
            (Boolean | Integer | MultilineMode, _) => Json,
        }
    }
}

pub(crate) fn command_inputs(content: &str) -> Result<Vec<Input>> {
    let mut schema = Schema::new();
    schema.scan(content, Hint::Text, false)?;
    schema.fields.sort_keys();
    Ok(schema.fields.into_values().collect())
}

pub(crate) fn json_inputs(content: &str) -> Result<Vec<Input>> {
    let value = serde_json::from_str(content)?;
    let mut schema = Schema::new();
    schema.walk(&value, Position::Field(Hint::Text))?;
    Ok(schema.fields.into_values().collect())
}

#[derive(Clone, Copy)]
enum Position {
    Field(Hint),
    Nodes,
    Node,
    Branches,
    Branch,
    Expression(Hint),
    Parameters,
}

impl Position {
    fn element(self) -> Self {
        match self {
            Self::Nodes => Self::Node,
            Self::Branches => Self::Branch,
            Self::Parameters => Self::Parameters,
            _ => Self::Field(Hint::Text),
        }
    }

    fn child(self, control: Option<&str>, key: &str) -> Option<Self> {
        if matches!(self, Self::Parameters) {
            return Some(Self::Parameters);
        }
        match (control, key) {
            (_, "tx_block_template_content") => None,
            (_, "tx_block_template_vars" | "workflow_vars") => Some(Self::Parameters),
            (Some("loop" | "choice"), "kind" | "name" | "item_variable") => None,
            (Some("loop"), "iterations") => Some(Self::Expression(Hint::Json)),
            (Some("choice"), "branches") => Some(Self::Branches),
            (Some("choice"), "condition") => Some(Self::Expression(Hint::Condition)),
            (_, "condition") if matches!(self, Self::Branch) => {
                Some(Self::Expression(Hint::Condition))
            }
            (Some("choice"), "then" | "else") | (_, "blocks" | "steps") => Some(Self::Nodes),
            _ => Some(Self::Field(field_hint(key))),
        }
    }
}

fn field_hint(key: &str) -> Hint {
    match key {
        "targets" | "target_groups" | "target_tags" | "patterns" | "commands" => Hint::Json,
        "fail_fast"
        | "rollback_on_failure"
        | "rollback_on_stage_failure"
        | "rollback_completed_stages_on_failure"
        | "append_newline"
        | "record_input" => Hint::Boolean,
        "multiline_mode" => Hint::MultilineMode,
        "timeout_secs" | "timeout" | "max_parallel" | "port" => Hint::Integer,
        _ => Hint::Text,
    }
}

struct Schema<'source> {
    globals: HashSet<String>,
    items: Vec<&'source str>,
    fields: IndexMap<String, Input>,
}

impl<'source> Schema<'source> {
    fn new() -> Self {
        Self {
            globals: strict_environment()
                .globals()
                .map(|(name, _)| name.to_owned())
                .collect(),
            items: Vec::new(),
            fields: IndexMap::new(),
        }
    }

    fn scan(&mut self, source: &str, hint: Hint, bare: bool) -> Result<()> {
        inspect_variables(source, hint, bare, |path, hint, optional| {
            let root = path.root.as_str();
            let (name, nested) = if root == "vars" {
                let Some((name, rest)) = path.segments.split_first() else {
                    return;
                };
                (name.as_str(), !rest.is_empty())
            } else if matches!(root, "connection" | "now" | "defaults")
                || (root == "loop" && !self.items.is_empty())
                || IMPLICIT_RUNTIME_VAR_NAMES.contains(&root)
                || self.globals.contains(root)
            {
                return;
            } else {
                (root, !path.segments.is_empty())
            };
            if name.is_empty() || self.items.contains(&name) {
                return;
            }
            let hint = if nested { Hint::Json } else { hint };
            let required = nested || !optional;
            self.fields
                .entry(name.to_owned())
                .and_modify(|input| {
                    input.required |= required;
                    input.hint = input.hint.merge(hint);
                })
                .or_insert_with(|| Input {
                    name: name.to_owned(),
                    hint,
                    required,
                });
        })
        .map_err(crate::RenderError::Inspect)?;
        Ok(())
    }

    fn walk(&mut self, value: &'source TemplateValue, position: Position) -> Result<()> {
        use TemplateValue::{Array, Object, String};
        match value {
            Object(fields) => {
                let text = |key: &str| match fields.get(key) {
                    Some(String(value)) => Some(value.as_str()),
                    _ => None,
                };
                let control = if matches!(position, Position::Node) {
                    text("kind")
                } else {
                    None
                };
                for (key, child) in fields {
                    let Some(next) = position.child(control, key) else {
                        continue;
                    };
                    let loop_body = control == Some("loop") && matches!(next, Position::Nodes);
                    if loop_body {
                        self.items.push(text("item_variable").unwrap_or("item"));
                    }
                    self.walk(child, next).with_context(|| key.clone())?;
                    if loop_body {
                        self.items.pop();
                    }
                }
            }
            Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    self.walk(item, position.element())
                        .with_context(|| format!("[{index}]"))?;
                }
            }
            String(source) => match position {
                Position::Expression(hint) => self.scan(source, hint, true)?,
                _ if source.contains("{{") || source.contains("{%") => {
                    let hint = match position {
                        Position::Field(hint) => hint,
                        Position::Nodes | Position::Branches => Hint::Json,
                        _ => Hint::Text,
                    };
                    self.scan(source, hint, false)?;
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }
}
