use super::{MAX_DEPTH, WorkflowControl, has_workflow_controls, validate_item_variable};
use anyhow::{Context, Result, anyhow, ensure};
use minijinja::Environment;
use rneter::session::{RollbackPolicy, TxBlock, TxStep, TxWorkflow};
use serde_json::Value;

pub(crate) fn validate_source(source: Value) -> Result<()> {
    let blocks = source["blocks"]
        .as_array()
        .filter(|blocks| !blocks.is_empty())
        .context("expected non-empty workflow blocks")?;
    ensure!(
        source["name"].is_string() && source["fail_fast"].is_boolean(),
        "expected a workflow with a name and fail_fast"
    );
    let environment = Environment::new();
    let has_templates = inspect(&source, &environment)?;
    if has_templates || has_workflow_controls(&source) {
        check_nodes(blocks, Collection::Blocks, 0)
    } else {
        let workflow: TxWorkflow = serde_json::from_value(source)
            .map_err(|_| anyhow!("invalid static workflow structure"))?;
        workflow
            .validate()
            .map_err(|_| anyhow!("invalid static workflow operations or rollback policy"))
    }
}

fn inspect<'source>(value: &'source Value, environment: &Environment<'source>) -> Result<bool> {
    let mut dynamic = false;
    match value {
        Value::Object(fields) => {
            ensure!(
                !fields.contains_key("tx_block_template_name")
                    && !fields.contains_key("tx_block_template_content"),
                "publish self-contained workflows with inline blocks only"
            );
            for field in fields.values() {
                dynamic |= inspect(field, environment)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                dynamic |= inspect(item, environment)?;
            }
        }
        Value::String(text) if text.contains("{{") || text.contains("{%") => {
            environment
                .template_from_str(text)
                .map_err(|_| anyhow!("invalid workflow template syntax"))?;
            dynamic = true;
        }
        _ => (),
    }
    Ok(dynamic)
}

#[derive(Clone, Copy)]
enum Collection {
    Blocks,
    Steps,
}

fn check_nodes(nodes: &[Value], collection: Collection, depth: usize) -> Result<()> {
    ensure!(
        depth <= MAX_DEPTH,
        "workflow control nesting exceeds {MAX_DEPTH}"
    );
    for (index, node) in nodes.iter().enumerate() {
        check_node(node, collection, depth)
            .with_context(|| format!("invalid workflow node at index {index}"))?;
    }
    Ok(())
}

fn check_node(node: &Value, collection: Collection, depth: usize) -> Result<()> {
    if matches!(node["kind"].as_str(), Some("loop" | "choice")) {
        let control: WorkflowControl = serde_json::from_value(node.clone())
            .map_err(|_| anyhow!("invalid workflow control structure"))?;
        match control {
            WorkflowControl::Loop {
                iterations,
                item_variable,
                blocks,
                ..
            } => {
                validate_item_variable(&item_variable)?;
                check_expression(&iterations)?;
                check_nodes(&blocks, collection, depth + 1)?;
            }
            WorkflowControl::Choice(choice) => {
                let choice = choice.checked()?;
                for branch in choice.branches {
                    check_expression(&branch.condition)?;
                    check_nodes(&branch.blocks, collection, depth + 1)?;
                }
                check_nodes(&choice.otherwise, collection, depth + 1)?;
            }
        }
        return Ok(());
    }
    match collection {
        Collection::Blocks => {
            let steps = node["steps"]
                .as_array()
                .filter(|steps| !steps.is_empty())
                .context("expected non-empty block steps")?;
            ensure!(
                node["name"].is_string()
                    && !node["fail_fast"].is_null()
                    && !node["rollback_policy"].is_null(),
                "incomplete workflow block"
            );
            if has_workflow_controls(node) || contains_template(node) {
                check_nodes(steps, Collection::Steps, depth)?;
            } else {
                let block: TxBlock = serde_json::from_value(node.clone())
                    .map_err(|_| anyhow!("invalid static block structure"))?;
                block
                    .validate()
                    .map_err(|_| anyhow!("invalid static block operations or rollback policy"))?;
            }
        }
        Collection::Steps => {
            ensure!(
                node["run"].is_object(),
                "expected a step with a run operation"
            );
            if !contains_template(node) {
                let step: TxStep = serde_json::from_value(node.clone())
                    .map_err(|_| anyhow!("invalid static step structure"))?;
                TxBlock {
                    name: String::new(),
                    steps: vec![step],
                    rollback_policy: RollbackPolicy::None,
                    fail_fast: true,
                }
                .validate()
                .map_err(|_| anyhow!("invalid static step operation"))?;
            }
        }
    }
    Ok(())
}

fn contains_template(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("{{") || text.contains("{%"),
        Value::Object(fields) => fields.values().any(contains_template),
        Value::Array(items) => items.iter().any(contains_template),
        _ => false,
    }
}

fn check_expression(expression: &str) -> Result<()> {
    Environment::new()
        .compile_expression(expression)
        .map_err(|_| anyhow!("invalid workflow control expression"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_source;
    use serde_json::json;

    #[test]
    fn workflow_publication_checks_static_structure_and_operations() {
        let mut workflow = json!({"name":"test", "fail_fast":true, "blocks":[{}]});
        assert!(validate_source(workflow.clone()).is_err());
        workflow["blocks"][0] = json!({"name":"block", "fail_fast":true, "rollback_policy":"none",
            "steps":[{"run":{"kind":"command", "mode":"User", "command":""}}]});
        assert!(validate_source(workflow.clone()).is_err());
        workflow["blocks"][0]["steps"][0]["run"]["command"] = json!("show version");
        validate_source(workflow).unwrap();
    }

    #[test]
    fn workflow_publication_checks_all_branches_without_evaluating_them() {
        let mut workflow = json!({"name":"test", "fail_fast":true, "blocks":[{
            "kind":"loop", "iterations":"vars.count", "item_variable":"item", "blocks":[{
                "name":"block", "fail_fast":true, "rollback_policy":"none", "steps":[{
                    "kind":"choice", "branches":[{"condition":"true", "steps":[]}],
                    "else":[{"run":{"kind":"command", "mode":"User", "command":"show {{ vars.topic }}"}}]
                }]
            }]
        }]});
        validate_source(workflow.clone()).unwrap();
        for (pointer, value) in [
            ("/blocks/0/iterations", json!("vars.count +")),
            ("/blocks/0/item_variable", json!("vars")),
            (
                "/blocks/0/blocks/0/steps/0/branches/0/condition",
                json!("vars."),
            ),
            (
                "/blocks/0/blocks/0/steps/0/else/0/run/command",
                json!("{{ vars.topic"),
            ),
            ("/blocks/0/blocks/0/steps/0/branches", json!([])),
            ("/blocks/0/blocks/0/steps/0/else/0", json!({})),
            ("/blocks/0/blocks/0/steps/0/else/0/run", json!({})),
        ] {
            let mut invalid = workflow.clone();
            *invalid.pointer_mut(pointer).unwrap() = value;
            assert!(validate_source(invalid).is_err(), "{pointer}");
        }
        workflow["blocks"][0]["blocks"][0]["steps"][0]["condition"] = json!("true");
        assert!(validate_source(workflow).is_err());
    }
}
