use crate::domain::template::StoredContent;
use crate::infrastructure::db;
use anyhow::Result;
use sqlx::{QueryBuilder, Sqlite};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Content {
    Command,
    Profile,
    Interactive,
    TxBlock,
    TxWorkflow,
    Orchestration,
}

#[cfg(feature = "server")]
#[derive(sqlx::FromRow)]
pub(crate) struct Metadata {
    pub name: String,
    #[sqlx(try_from = "i64")]
    pub size_bytes: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(sqlx::FromRow)]
struct ContentRow {
    name: String,
    content: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Content {
    fn table(self) -> &'static str {
        match self {
            Self::Command => "command_templates",
            Self::Profile => "custom_profiles",
            Self::Interactive => "interactive_templates",
            Self::TxBlock => "tx_block_templates",
            Self::TxWorkflow => "tx_workflow_templates",
            Self::Orchestration => "orchestration_templates",
        }
    }

    pub(crate) fn locator(self, name: &str) -> String {
        let path = match self {
            Self::Command => "templates",
            Self::Profile => "device-profiles",
            Self::Interactive => "interactive-templates",
            Self::TxBlock => "tx-block-templates",
            Self::TxWorkflow => "tx-workflow-templates",
            Self::Orchestration => "orchestration-templates",
        };
        format!(
            "sqlite://{}#{path}/{}",
            db::db_path().display(),
            name.trim()
        )
    }

    fn stored(self, row: ContentRow) -> StoredContent {
        StoredContent {
            locator: self.locator(&row.name),
            name: row.name,
            content: row.content,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
        }
    }

    pub(crate) async fn names(self) -> Result<Vec<String>> {
        Ok(QueryBuilder::<Sqlite>::new("SELECT name FROM ")
            .push(self.table())
            .push(" ORDER BY name ASC")
            .build_query_scalar()
            .fetch_all(db::pool())
            .await?)
    }

    #[cfg(feature = "server")]
    pub(crate) async fn metadata(self) -> Result<Vec<Metadata>> {
        Ok(QueryBuilder::<Sqlite>::new(
            "SELECT name, length(CAST(content AS BLOB)) AS size_bytes, created_at_ms, updated_at_ms FROM ",
        )
        .push(self.table())
        .push(" ORDER BY name ASC")
        .build_query_as()
        .fetch_all(db::pool())
        .await?)
    }

    pub(crate) async fn load(self, name: &str) -> Result<Option<StoredContent>> {
        let row =
            QueryBuilder::<Sqlite>::new("SELECT name, content, created_at_ms, updated_at_ms FROM ")
                .push(self.table())
                .push(" WHERE name = ")
                .push_bind(name.trim())
                .build_query_as()
                .fetch_optional(db::pool())
                .await?;
        Ok(row.map(|row| self.stored(row)))
    }

    pub(crate) fn load_sync(self, name: &str) -> Result<Option<StoredContent>> {
        db::run_sync(self.load(name))
    }

    pub(crate) async fn exists(self, name: &str) -> Result<bool> {
        Ok(QueryBuilder::<Sqlite>::new("SELECT EXISTS(SELECT 1 FROM ")
            .push(self.table())
            .push(" WHERE name = ")
            .push_bind(name.trim())
            .push(")")
            .build_query_scalar()
            .fetch_one(db::pool())
            .await?)
    }

    pub(crate) async fn create(self, name: &str, content: &str) -> Result<bool> {
        let mut query = self.insert(name, content);
        query.push(" ON CONFLICT(name) DO NOTHING");
        write(query).await
    }

    pub(crate) async fn upsert(self, name: &str, content: &str) -> Result<()> {
        let mut query = self.insert(name, content);
        query.push(" ON CONFLICT(name) DO UPDATE SET content = excluded.content, updated_at_ms = excluded.updated_at_ms");
        write(query).await?;
        Ok(())
    }

    fn insert(self, name: &str, content: &str) -> QueryBuilder<Sqlite> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut query = QueryBuilder::new("INSERT INTO ");
        query
            .push(self.table())
            .push(" (name, content, created_at_ms, updated_at_ms) VALUES (")
            .push_bind(name.trim())
            .push(", ")
            .push_bind(content)
            .push(", ")
            .push_bind(now)
            .push(", ")
            .push_bind(now)
            .push(")");
        query
    }

    pub(crate) async fn update(self, name: &str, content: &str) -> Result<bool> {
        let mut query = QueryBuilder::new("UPDATE ");
        query
            .push(self.table())
            .push(" SET content = ")
            .push_bind(content)
            .push(", updated_at_ms = ")
            .push_bind(chrono::Utc::now().timestamp_millis())
            .push(" WHERE name = ")
            .push_bind(name.trim());
        write(query).await
    }

    pub(crate) async fn delete(self, name: &str) -> Result<bool> {
        let mut query = QueryBuilder::new("DELETE FROM ");
        query
            .push(self.table())
            .push(" WHERE name = ")
            .push_bind(name.trim());
        write(query).await
    }
}

async fn write(mut query: QueryBuilder<Sqlite>) -> Result<bool> {
    let mut transaction = db::begin_catalog_write().await?;
    let changed = query
        .build()
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    transaction.commit().await?;
    Ok(changed == 1)
}

pub(crate) async fn list_custom_profiles() -> Result<Vec<StoredContent>> {
    let rows = sqlx::query_as::<_, ContentRow>(
        "SELECT name, content, created_at_ms, updated_at_ms FROM custom_profiles ORDER BY name ASC",
    )
    .fetch_all(db::pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| Content::Profile.stored(row))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn content_crud_preserves_namespaces_locators_and_byte_sizes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let body = "交换机\0💡\n";
        let name = "a' OR 1=1 --";
        for (kind, namespace) in [
            (Content::Command, "templates"),
            (Content::Profile, "device-profiles"),
            (Content::Interactive, "interactive-templates"),
            (Content::TxBlock, "tx-block-templates"),
            (Content::TxWorkflow, "tx-workflow-templates"),
            (Content::Orchestration, "orchestration-templates"),
        ] {
            assert!(!kind.update(name, body).await?);
            assert!(kind.create("z", "other").await?);
            assert!(kind.create(&format!(" {name} "), body).await?);
            assert!(!kind.create(name, "replacement").await?);
            assert!(kind.exists(name).await?);
            assert_eq!(kind.names().await?, [name, "z"]);
            let stored = kind.load(name).await?.unwrap();
            assert_eq!(stored.content, body);
            assert_eq!(
                stored.locator,
                format!("sqlite://{}#{namespace}/{name}", path.display())
            );
            #[cfg(feature = "server")]
            {
                let metadata = kind.metadata().await?;
                assert_eq!(metadata[0].name, name);
                assert_eq!(metadata[0].size_bytes, body.len() as u64);
                assert_eq!(metadata[0].created_at_ms, stored.created_at_ms);
                assert_eq!(metadata[0].updated_at_ms, stored.updated_at_ms);
            }
            assert!(kind.update(name, "edited").await?);
            let edited = kind.load(name).await?.unwrap();
            assert_eq!(edited.content, "edited");
            assert_eq!(edited.created_at_ms, stored.created_at_ms);
            assert!(kind.delete(name).await?);
            assert!(!kind.delete(name).await?);
            assert!(kind.load(name).await?.is_none());
            assert_eq!(kind.names().await?, ["z"]);
        }
        db::close_test_db(&path).await;
        Ok(())
    }

    #[tokio::test]
    async fn content_writes_are_atomic_and_cancel_before_acquiring_the_lock() -> Result<()> {
        use tokio::time::{Duration, timeout};
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        let kind = Content::Profile;
        let (first, second) =
            tokio::try_join!(kind.create("edge", "first"), kind.create("edge", "second"))?;
        assert_ne!(first, second);
        let initial = kind.load("edge").await?.unwrap();
        assert_eq!(initial.content, if first { "first" } else { "second" });
        let lock = db::pool().begin_with("BEGIN IMMEDIATE").await?;
        for _ in 0..6 {
            assert!(
                timeout(Duration::from_millis(25), kind.upsert("edge", "cancelled"))
                    .await
                    .is_err()
            );
        }
        assert_eq!(
            timeout(Duration::from_secs(2), kind.names()).await??,
            ["edge"]
        );
        lock.rollback().await?;
        db::close_test_db(&path).await;
        db::init().await?;
        assert_eq!(kind.load("edge").await?.unwrap().content, initial.content);
        kind.upsert("edge", "updated").await?;
        let edited = kind.load("edge").await?.unwrap();
        assert_eq!(edited.content, "updated");
        assert_eq!(edited.created_at_ms, initial.created_at_ms);
        db::close_test_db(&path).await;
        Ok(())
    }
}
