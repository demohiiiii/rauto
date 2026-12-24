use crate::domain::execution::tx_operation::operation_commands;
use crate::infrastructure::db;
use anyhow::{Result, anyhow};
use rneter::session::{RollbackPolicy, TxBlock, TxWorkflow};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::domain::execution::command_policy::BlockedCommand;
use crate::domain::execution::command_policy::{
    find_blocked_command as match_blocked_command, normalize_match_text, normalize_pattern,
};

#[cfg(feature = "cli")]
pub fn storage_path() -> PathBuf {
    db::db_path()
}

#[derive(Debug, thiserror::Error)]
#[error("Unable to read command blacklist")]
pub(crate) struct ReadError;

pub async fn list_patterns() -> Result<Vec<String>> {
    async {
        let mut connection = db::pool().acquire().await?;
        read_patterns(&mut connection).await
    }
    .await
    .map_err(|_| ReadError.into())
}

pub async fn read_patterns(connection: &mut sqlx::SqliteConnection) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar(
            "SELECT pattern FROM blacklist_patterns ORDER BY normalized_pattern ASC",
        )
        .fetch_all(connection)
        .await?,
    )
}

pub async fn add_pattern(pattern: &str) -> Result<(bool, PathBuf)> {
    let normalized = normalize_pattern(pattern)?;
    let normalized_match = normalize_match_text(&normalized);
    let created_at_ms = now_epoch_ms() as i64;
    let result = sqlx::query(
        r#"
            INSERT INTO blacklist_patterns (pattern, normalized_pattern, created_at_ms)
            VALUES (?, ?, ?)
            ON CONFLICT(normalized_pattern) DO NOTHING
            "#,
    )
    .bind(&normalized)
    .bind(&normalized_match)
    .bind(created_at_ms)
    .execute(db::pool())
    .await
    .map_err(|_| anyhow!("Unable to update command blacklist"))?;
    Ok((result.rows_affected() > 0, db::db_path()))
}

pub async fn delete_pattern(pattern: &str) -> Result<bool> {
    let normalized = normalize_pattern(pattern)?;
    let normalized_match = normalize_match_text(&normalized);
    let result = sqlx::query("DELETE FROM blacklist_patterns WHERE normalized_pattern = ?")
        .bind(&normalized_match)
        .execute(db::pool())
        .await
        .map_err(|_| anyhow!("Unable to update command blacklist"))?;
    Ok(result.rows_affected() > 0)
}

pub async fn find_blocked_command(command: &str) -> Result<Option<BlockedCommand>> {
    let patterns = list_patterns().await?;
    Ok(match_blocked_command(
        command,
        patterns.iter().map(String::as_str),
    ))
}

fn check_command(command: &str, context: &str, patterns: &[String]) -> Result<()> {
    if let Some(blocked) = match_blocked_command(command, patterns.iter().map(String::as_str)) {
        return Err(anyhow!(
            "{} is blocked by blacklist pattern '{}'",
            context,
            blocked.pattern
        ));
    }
    Ok(())
}

pub async fn ensure_commands_allowed<'a>(
    commands: impl IntoIterator<Item = &'a str>,
    context: &str,
) -> Result<()> {
    let patterns = list_patterns().await?;
    for command in commands {
        check_command(command, context, &patterns)?;
    }
    Ok(())
}

pub async fn ensure_tx_block_allowed(tx_block: &TxBlock, context: &str) -> Result<()> {
    check_block(tx_block, context, &list_patterns().await?)
}

fn check_block(tx_block: &TxBlock, context: &str, patterns: &[String]) -> Result<()> {
    let check = |commands: Vec<String>, location: &str| {
        commands
            .iter()
            .try_for_each(|command| check_command(command, location, patterns))
    };
    for (idx, step) in tx_block.steps.iter().enumerate() {
        let commands = operation_commands(&step.run)?;
        check(commands, &format!("{} step {} command", context, idx))?;
        if let Some(rollback) = &step.rollback {
            let rollback_commands = operation_commands(rollback)?;
            check(
                rollback_commands,
                &format!("{} step {} rollback_command", context, idx),
            )?;
        }
    }

    if let RollbackPolicy::WholeResource { rollback, .. } = &tx_block.rollback_policy {
        let rollback_commands = operation_commands(rollback)?;
        check(
            rollback_commands,
            &format!("{} whole_resource rollback", context),
        )?;
    }

    Ok(())
}

pub async fn ensure_tx_workflow_allowed(workflow: &TxWorkflow, context: &str) -> Result<()> {
    check_workflow(workflow, context, &list_patterns().await?)
}

pub fn check_workflow(workflow: &TxWorkflow, context: &str, patterns: &[String]) -> Result<()> {
    for (idx, block) in workflow.blocks.iter().enumerate() {
        let block_context = format!("{} block {} ({})", context, idx, block.name);
        check_block(block, &block_context, patterns)?;
    }
    Ok(())
}

fn now_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::db;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tx_block_validation_checks_commands_and_rollbacks() {
        let _env_guard = db::isolated_test_db();
        db::init_sync().expect("db");
        add_pattern("reload").await.expect("insert reload");

        let tx_block = TxBlock {
            name: "demo".to_string(),
            rollback_policy: crate::domain::execution::tx_operation::whole_resource_rollback_policy(
                "Config", "reload", None, 0,
            ),
            steps: vec![crate::domain::execution::tx_operation::command_tx_step(
                "Config",
                "configure terminal",
                None,
                Some("write erase".to_string()),
                false,
            )],
            fail_fast: true,
        };

        let err = ensure_tx_block_allowed(&tx_block, "test")
            .await
            .expect_err("should block");
        assert!(err.to_string().contains("reload") || err.to_string().contains("write erase"));
    }
}
