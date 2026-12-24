use crate::config::content_store;
use crate::domain::template::renderer as core;
use anyhow::Result;
use minijinja::{Error, ErrorKind};
use serde_json::Value;

pub struct Renderer<'a> {
    inner: core::Renderer<'a>,
}

impl Renderer<'static> {
    pub fn new() -> Self {
        Self {
            inner: core::Renderer::new_with_loader(load_command_template),
        }
    }

    pub(crate) fn with_root(name: String, content: Option<String>) -> Self {
        Self {
            inner: core::Renderer::new_with_loader(move |requested| {
                if requested == name {
                    Ok(content.clone())
                } else {
                    load_command_template(requested)
                }
            }),
        }
    }
}

impl<'a> Renderer<'a> {
    pub fn render_file(&self, template_name: &str, context: Value) -> Result<String> {
        self.inner
            .render_file(template_name, context)
            .map_err(Into::into)
    }

    pub fn render_string(&self, template_str: &str, context: Value) -> Result<String> {
        self.inner
            .render_string(template_str, context)
            .map_err(Into::into)
    }

    pub fn render_json_value(&self, input: &Value, context: &Value) -> Result<Value> {
        self.inner
            .render_json_value(input, context)
            .map_err(Into::into)
    }

    pub fn render_orchestration_plan(
        &self,
        input: &Value,
        context: &Value,
    ) -> Result<crate::domain::orchestration::OrchestrationPlan> {
        crate::domain::orchestration::template::render_plan_template(input, context, &self.inner)
    }
}

fn load_command_template(name: &str) -> core::TemplateLoaderResult {
    if let Some(stored) = content_store::Content::Command
        .load_sync(name)
        .map_err(|_| {
            Error::new(
                ErrorKind::InvalidOperation,
                "Unable to load command template",
            )
        })?
    {
        return Ok(Some(stored.content));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::Renderer;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetched_root_supports_nested_includes_without_reloading_the_root()
    -> anyhow::Result<()> {
        use crate::infrastructure::db::{self, content_store::Content};
        let _guard = db::isolated_test_db();
        db::init().await?;
        let store = Content::Command;
        store.create("root", "show {% include 'child' %}").await?;
        let root = store.load("root").await?.unwrap();
        let renderer = Renderer::with_root(root.name, Some(root.content));
        store.update("root", "changed").await?;
        store.create("child", "{{ item }}").await?;
        assert_eq!(
            renderer.render_file("root", serde_json::json!({"item":"clock"}))?,
            "show clock"
        );
        Ok(())
    }

    #[test]
    fn render_string_fails_on_missing_variables() {
        let renderer = Renderer::new();
        let err = renderer
            .render_string("{{ required_var }}", serde_json::json!({}))
            .expect_err("missing var should fail");
        let msg = format!("{err}");
        assert!(
            msg.contains("undefined") || msg.contains("Undefined") || msg.contains("required_var"),
            "unexpected error message: {msg}"
        );
    }
}
