use super::*;
use crate::infrastructure::db;
use keyring_core::{Error, mock::Cred};
use std::sync::atomic::{AtomicUsize, Ordering};

const LEGACY_SECRET: &str =
    "enc:v1:AAECAwQFBgcICQoLK2exeqac72/oMuOmwowbH+aiuwa1fVIbln9DfPNHcbAsEw==";

fn fixture_key() -> Key {
    std::array::from_fn(|index| index as u8)
}

#[test]
fn decrypts_existing_v1_ciphertext_and_rejects_tampering() {
    let key = fixture_key();
    assert_eq!(
        decrypt_secret_with_key(LEGACY_SECRET, &key).unwrap(),
        "legacy-test-secret"
    );
    let mut payload = BASE64_STANDARD
        .decode(LEGACY_SECRET.strip_prefix(SECRET_FORMAT_PREFIX).unwrap())
        .unwrap();
    payload[NONCE_LEN] ^= 1;
    let modified = format!("{SECRET_FORMAT_PREFIX}{}", BASE64_STANDARD.encode(payload));
    assert!(decrypt_secret_with_key(&modified, &key).is_err());
    assert!(decrypt_secret_with_key(LEGACY_SECRET, &[0; 32]).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_store_round_trips_with_unique_nonces_and_never_initializes_on_read() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let entry = mock_entry();
    let first = with_test_keyring(entry.clone(), async {
        let error = load_secret(Some(LEGACY_SECRET)).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<MasterKeyError>().unwrap().issue,
            KeyIssue::Missing
        );
        assert!(backend::read_entry(&entry).unwrap().is_none());
        let first = store_secret(Some("test-secret")).await.unwrap().unwrap();
        let second = store_secret(Some("test-secret")).await.unwrap().unwrap();
        assert!(first.starts_with(SECRET_FORMAT_PREFIX));
        assert_ne!(first, second);
        first
    })
    .await;
    let value = with_test_keyring(entry, load_secret(Some(&first))).await?;
    assert_eq!(value.as_deref(), Some("test-secret"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_invalid_and_unreadable_keys_never_replace_history() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let entry = mock_entry();
    let attempt = || with_test_keyring(entry.clone(), load_or_create_master_key_cached(true));
    for column in ["password_ref", "enable_password_ref"] {
        sqlx::query("INSERT INTO device_credentials(id,name,username,password_ref,enable_password_ref,created_at_ms,updated_at_ms) VALUES ('test','test','test',?,?,1,1)")
            .bind(if column == "password_ref" { LEGACY_SECRET } else { "" })
            .bind(if column == "enable_password_ref" { LEGACY_SECRET } else { "" })
            .execute(db::pool()).await?;
        assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Missing);
        assert!(backend::read_entry(&entry)?.is_none());
        sqlx::query("DELETE FROM device_credentials")
            .execute(db::pool())
            .await?;
    }
    sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES ('test','test',1,?)")
        .bind(LEGACY_SECRET).execute(db::pool()).await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Missing);
    for raw in [
        "invalid".to_owned(),
        BASE64_STANDARD.encode([0; 31]),
        BASE64_STANDARD.encode([0; 32]),
    ] {
        entry.set_password(&raw)?;
        assert!(matches!(
            attempt().await.unwrap_err().issue,
            KeyIssue::Invalid | KeyIssue::Mismatch
        ));
        assert_eq!(entry.get_password()?, raw);
    }
    entry.set_password(&BASE64_STANDARD.encode(fixture_key()))?;
    let mock = entry.as_any().downcast_ref::<Cred>().unwrap();
    mock.set_error(Error::PlatformFailure("private-system-error".into()));
    let error = attempt().await.unwrap_err();
    assert_eq!(error.issue, KeyIssue::Unavailable);
    assert!(!format!("{error:?}").contains("private-system-error"));
    assert_eq!(attempt().await?, fixture_key());
    let stored: String = sqlx::query_scalar("SELECT snapshot FROM workflow_plans")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(stored, LEGACY_SECRET);
    entry.delete_credential()?;
    sqlx::query("DROP TABLE workflow_plans")
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::History);
    assert!(backend::read_entry(&entry)?.is_none());
    Ok(())
}

#[test]
fn write_failure_does_not_publish_or_cache_a_key() {
    let cache = KeyCache::default();
    let entry = mock_entry();
    let mock = entry.as_any().downcast_ref::<Cred>().unwrap();
    mock.set_error(Error::PlatformFailure("private-write-error".into()));
    let initialize = || {
        cache.initialize(|| {
            backend::create_entry(&entry, &fixture_key())?;
            Ok(fixture_key())
        })
    };
    assert_eq!(initialize().unwrap_err().issue, KeyIssue::Write);
    assert!(backend::read_entry(&entry).unwrap().is_none());
    assert_eq!(initialize().unwrap(), fixture_key());
}

#[test]
fn concurrent_retries_share_one_successful_initialization() {
    let cache = KeyCache::default();
    let barrier = std::sync::Barrier::new(8);
    let attempts = AtomicUsize::new(0);
    assert!(
        cache
            .initialize(|| Err(MasterKeyError::new("keyring", KeyIssue::Denied)))
            .is_err()
    );
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                barrier.wait();
                let key = cache
                    .initialize(|| {
                        attempts.fetch_add(1, Ordering::SeqCst);
                        Ok(fixture_key())
                    })
                    .unwrap();
                assert_eq!(key, fixture_key());
            });
        }
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_deployment_survives_restart_without_migration_or_overwrite() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let database = db::db_path();
    let path = database.with_file_name("keys").join("master.key");
    let first = tokio::task::block_in_place(|| {
        load_or_create_master_key(&database, &path, true, || Ok(None))
    })?;
    assert_eq!(backend::read_file(&path)?, Some(first));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
    }
    let encrypted = with_test_keyring(mock_entry(), store_secret(Some("snapshot")))
        .await?
        .unwrap();
    sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES ('test','test',1,?)")
        .bind(&encrypted).execute(db::pool()).await?;
    let restart = || {
        tokio::task::block_in_place(|| {
            load_or_create_master_key(&database, &path, true, || panic!("must not migrate"))
        })
    };
    assert!(backend::create_file(&path, &fixture_key()).is_err());
    assert_eq!(
        decrypt_secret_with_key(&encrypted, &restart()?)?,
        "snapshot"
    );
    std::fs::write(&path, [0; 31])?;
    assert_eq!(restart().unwrap_err().issue, KeyIssue::Invalid);
    std::fs::remove_file(&path)?;
    let missing = tokio::task::block_in_place(|| {
        load_or_create_master_key(&database, &path, true, || Ok(None))
    });
    assert_eq!(missing.unwrap_err().issue, KeyIssue::Missing);
    assert!(!path.exists());
    Ok(())
}
