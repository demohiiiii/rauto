use crate::{
    cli::{ScheduleDefinitionArgs, TimerCommands},
    domain::scheduling::{StoredTimer, TimerDefinition},
    infrastructure::db::timer_store,
};
use anyhow::{Result, anyhow};

pub(crate) async fn run(command: TimerCommands) -> Result<()> {
    let value = match command {
        TimerCommands::List => serde_json::to_value(timer_store::list().await?)?,
        TimerCommands::Show { selector } => serde_json::to_value(resolve(&selector).await?)?,
        TimerCommands::Create(args) => {
            serde_json::to_value(timer_store::create(read(args)?).await?)?
        }
        TimerCommands::Update {
            selector,
            definition,
        } => {
            let timer = resolve(&selector).await?;
            serde_json::to_value(timer_store::update(&timer.id, read(definition)?).await?)?
        }
        TimerCommands::Delete { selector } => {
            let timer = resolve(&selector).await?;
            serde_json::json!({"id":timer.id,"changed":timer_store::delete(&timer.id).await?})
        }
        TimerCommands::Enable { selector } => serde_json::to_value(set(&selector, true).await?)?,
        TimerCommands::Disable { selector } => serde_json::to_value(set(&selector, false).await?)?,
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
fn read(args: ScheduleDefinitionArgs) -> Result<TimerDefinition> {
    let content = crate::cli::exec::read_text_body("timer definition", args.file, args.content)?;
    Ok(serde_json::from_str(&content)?)
}
async fn resolve(selector: &str) -> Result<StoredTimer> {
    if let Some(timer) = timer_store::get(selector.trim()).await? {
        return Ok(timer);
    }
    timer_store::list()
        .await?
        .into_iter()
        .find(|timer| timer.definition.name == selector.trim())
        .ok_or_else(|| anyhow!("timer not found"))
}
async fn set(selector: &str, enabled: bool) -> Result<StoredTimer> {
    let timer = resolve(selector).await?;
    timer_store::set_enabled(&timer.id, enabled)
        .await?
        .ok_or_else(|| anyhow!("timer not found"))
}
