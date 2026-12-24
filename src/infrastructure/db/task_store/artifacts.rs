use crate::domain::task::TaskArtifactRecord;
use anyhow::Result;

pub(super) async fn replace_task_artifacts(
    connection: &mut sqlx::SqliteConnection,
    task_id: &str,
    artifacts: &[TaskArtifactRecord],
) -> Result<()> {
    sqlx::query("DELETE FROM task_artifacts WHERE task_id = ?")
        .bind(task_id)
        .execute(&mut *connection)
        .await?;
    for artifact in artifacts {
        sqlx::query(
            r#"
            INSERT INTO task_artifacts (
                task_id, artifact_type, name, storage_ref, content_type, size_bytes, content_text, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&artifact.task_id)
        .bind(&artifact.artifact_type)
        .bind(&artifact.name)
        .bind(&artifact.storage_ref)
        .bind(&artifact.content_type)
        .bind(artifact.size_bytes.map(|value| value as i64))
        .bind(&artifact.content_text)
        .bind(&artifact.created_at)
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
