use super::UnknownMember;
use crate::domain::connection::{
    InventoryLabel, normalize_simple_name, parse_labels_json, safe_connection_name,
};
use crate::infrastructure::db;
use anyhow::{Result, ensure};
use futures_util::TryStreamExt;
use std::collections::{BTreeMap, BTreeSet};

const CONNECTION_LABELS: &str = "SELECT name, labels_json FROM connections ORDER BY name";

pub(crate) async fn list_labels() -> Result<Vec<InventoryLabel>> {
    let mut rows = sqlx::query_as::<_, (String, String)>(CONNECTION_LABELS).fetch(db::pool());
    let mut labels = BTreeMap::<String, Vec<String>>::new();
    while let Some((name, raw)) = rows.try_next().await? {
        for label in parse_labels_json(raw)? {
            labels.entry(label).or_default().push(name.clone());
        }
    }
    Ok(labels
        .into_iter()
        .map(|(name, hosts)| InventoryLabel { name, hosts })
        .collect())
}

pub(crate) async fn replace_label_hosts(
    name: &str,
    hosts: &[String],
) -> Result<(InventoryLabel, bool)> {
    let label = normalize_simple_name(name)?;
    let hosts = hosts
        .iter()
        .map(|host| safe_connection_name(host))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let mut transaction = db::begin_catalog_write().await?;
    let mut changes = Vec::new();
    let mut missing = hosts.clone();
    {
        let mut rows =
            sqlx::query_as::<_, (String, String)>(CONNECTION_LABELS).fetch(&mut *transaction);
        while let Some((host, raw)) = rows.try_next().await? {
            let wanted = missing.remove(&host);
            let mut labels =
                parse_labels_json(raw).map_err(|_| anyhow::anyhow!("invalid stored labels"))?;
            match (labels.binary_search(&label), wanted) {
                (Ok(index), false) => {
                    labels.remove(index);
                }
                (Err(index), true) => labels.insert(index, label.clone()),
                _ => continue,
            }
            changes.push((host, labels));
        }
    }
    if let Some(host) = missing.pop_first() {
        return Err(UnknownMember(host).into());
    }
    if !changes.is_empty() {
        let updated = sqlx::query(
            "UPDATE connections SET labels_json = json_extract(change.value, '$[1]'),
                revision = revision + 1, updated_at_ms = ?
             FROM json_each(?) AS change WHERE connections.name = json_extract(change.value, '$[0]')",
        )
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(serde_json::to_string(&changes)?)
        .execute(&mut *transaction).await?;
        ensure!(
            updated.rows_affected() == changes.len() as u64,
            "incomplete label update"
        );
        db::inventory_catalog::advance(&mut transaction).await?;
    }
    transaction.commit().await?;
    Ok((
        InventoryLabel {
            name: label,
            hosts: hosts.into_iter().collect(),
        },
        !changes.is_empty(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn label_edits_are_atomic_and_only_advance_affected_revisions() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        sqlx::query(r#"INSERT INTO connections(name, labels_json, vars_json, created_at_ms, updated_at_ms)
            VALUES ('beta','["keep"]','{"site":"east"}',1,1), ('alpha','[]','{}',1,1), ('third','[]','{}',1,1)"#)
            .execute(db::pool()).await?;
        let revisions = async || {
            sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(
                "SELECT catalog_revision, credential_catalog_revision,
                (SELECT revision FROM connections WHERE name='alpha'),
                (SELECT revision FROM connections WHERE name='beta'),
                (SELECT revision FROM connections WHERE name='third') FROM inventory_catalog",
            )
            .fetch_one(db::pool())
            .await
        };
        let hosts = [" beta.toml ".into(), "alpha".into(), "alpha".into()];
        let (label, changed) = replace_label_hosts("prod", &hosts).await?;
        assert!(changed);
        assert_eq!(label.hosts, ["alpha", "beta"]);
        assert!(!replace_label_hosts("prod", &hosts).await?.1);
        assert_eq!(revisions().await?, (1, 0, 2, 2, 1));
        assert!(
            replace_label_hosts("prod", &["absent".into()])
                .await
                .unwrap_err()
                .is::<UnknownMember>()
        );
        sqlx::query("CREATE TRIGGER fail_catalog BEFORE UPDATE ON inventory_catalog BEGIN SELECT RAISE(ABORT, 'fixture'); END")
            .execute(db::pool()).await?;
        assert!(
            replace_label_hosts("prod", &["third".into()])
                .await
                .is_err()
        );
        assert_eq!(revisions().await?, (1, 0, 2, 2, 1));
        assert_eq!(list_labels().await?[1].hosts, ["alpha", "beta"]);
        sqlx::query("DROP TRIGGER fail_catalog")
            .execute(db::pool())
            .await?;
        let beta = ["beta".into()];
        tokio::try_join!(
            replace_label_hosts("edge", &beta),
            replace_label_hosts("prod", &[])
        )?;
        assert_eq!(revisions().await?, (3, 0, 3, 4, 1));
        let row: (String, String) =
            sqlx::query_as("SELECT labels_json, vars_json FROM connections WHERE name='beta'")
                .fetch_one(db::pool())
                .await?;
        assert_eq!(row.0, r#"["edge","keep"]"#);
        assert_eq!(row.1, r#"{"site":"east"}"#);
        assert!(!replace_label_hosts("prod", &[]).await?.1);
        db::close_test_db(&path).await;
        Ok(())
    }
}
