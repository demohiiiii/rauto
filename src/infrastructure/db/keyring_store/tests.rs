use super::*;
use crate::infrastructure::db;
use keyring_core::{Entry, Error, mock::Cred};
use std::sync::Arc;

const LEGACY_SECRET: &str =
    "enc:v1:AAECAwQFBgcICQoLK2exeqac72/oMuOmwowbH+aiuwa1fVIbln9DfPNHcbAsEw==";

fn fixture_key() -> Key {
    std::array::from_fn(|index| u8::try_from(index).unwrap())
}

fn failed_keychain_probe(status: i32) -> Result<Option<Arc<Entry>>, MasterKeyError> {
    backend::open_user_keychain(Err(backend::mock_probe_error(status)), || {
        panic!("failed probe must not open the keychain")
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keychain_probe_only_allows_fallback_for_no_default_keychain() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let database = db::db_path();
    let path = database.with_file_name("keys").join("master.key");
    for (status, issue) in [
        (-128, KeyIssue::Denied),
        (-25293, KeyIssue::Denied),
        (-25308, KeyIssue::Denied),
        (-25315, KeyIssue::Denied),
        (-25291, KeyIssue::Unavailable),
        (-25294, KeyIssue::Unavailable),
        (-25300, KeyIssue::Unavailable),
        (-1, KeyIssue::Unavailable),
    ] {
        let failure = master_key::initialize(database.clone(), Access::Write, move || {
            failed_keychain_probe(status)
        })
        .await
        .unwrap_err();
        assert_eq!(failure.backend, "keyring");
        assert_eq!(failure.issue, issue);
        assert_eq!(failure.os_status, Some(status));
        assert!(!path.exists());
    }
    let failure =
        backend::open_user_keychain(Ok(()), || Err(backend::mock_probe_error(-25307))).unwrap_err();
    assert_eq!(failure.issue, KeyIssue::Unavailable);
    assert_eq!(failure.os_status, Some(-25307));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM master_key_verification")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(count, 0);
    let entry = mock_entry();
    let opened = Arc::clone(&entry);
    let key = master_key::initialize(database, Access::Write, move || {
        backend::open_user_keychain(Ok(()), || Ok(Some(opened)))
    })
    .await?;
    assert!(backend::read_entry(&entry)? == Some(key));
    assert!(!path.exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keychain_read_failure_after_successful_probe_never_initializes_storage() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let database = db::db_path();
    let path = database.with_file_name("keys").join("master.key");
    let entry = mock_entry();
    let mock = entry.as_any().downcast_ref::<Cred>().unwrap();
    #[cfg(target_os = "macos")]
    mock.set_error(apple_native_keyring_store::keychain::decode_error(
        security_framework::base::Error::from_code(-25307),
    ));
    #[cfg(not(target_os = "macos"))]
    mock.set_error(Error::PlatformFailure("storage unavailable".into()));

    let opened = Arc::clone(&entry);
    let failure = master_key::initialize(database, Access::Write, move || {
        backend::open_user_keychain(Ok(()), || Ok(Some(opened)))
    })
    .await
    .unwrap_err();
    assert_eq!(failure.backend, "keyring");
    assert_eq!(failure.issue, KeyIssue::Unavailable);
    #[cfg(target_os = "macos")]
    assert_eq!(failure.os_status, Some(-25307));
    assert!(backend::read_entry(&entry)?.is_none());
    assert!(!path.exists());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM master_key_verification")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_default_keychain_preserves_legacy_snapshot_and_verification_record() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let path = db::db_path().with_file_name("keys").join("master.key");
    let attempt = || {
        master_key::initialize(db::db_path(), Access::Write, || {
            failed_keychain_probe(-25307)
        })
    };
    let marker = || {
        sqlx::query_scalar::<_, String>("SELECT ciphertext FROM master_key_verification")
            .fetch_optional(db::pool())
    };
    sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES ('test','test',1,?)")
        .bind(LEGACY_SECRET).execute(db::pool()).await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Missing);
    assert!(!path.exists());
    assert!(marker().await?.is_none());
    let wrong = [7; KEY_LEN];
    backend::create_file(&path, &wrong)?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Mismatch);
    assert!(backend::read_file(&path)? == Some(wrong));
    assert!(marker().await?.is_none());
    let snapshot: String = sqlx::query_scalar("SELECT snapshot FROM workflow_plans")
        .fetch_one(db::pool())
        .await?;
    assert!(snapshot == LEGACY_SECRET);

    std::fs::remove_file(&path)?;
    let entry = mock_entry();
    entry.set_password(&BASE64_STANDARD.encode(fixture_key()))?;
    let key = with_test_keyring(entry, master_key(Access::Read)).await?;
    assert_eq!(
        decrypt_secret_with_key(&snapshot, &key)?,
        "legacy-test-secret"
    );
    let original = marker().await?.unwrap();
    sqlx::query("DELETE FROM workflow_plans")
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Missing);
    assert!(!path.exists());
    backend::create_file(&path, &wrong)?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Mismatch);
    assert!(backend::read_file(&path)? == Some(wrong));
    assert!(marker().await? == Some(original));
    Ok(())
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
    let attempt = || with_test_keyring(entry.clone(), master_key(Access::Write));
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
    sqlx::query("DROP TABLE master_key_verification")
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::History);
    assert!(backend::read_entry(&entry)?.is_none());
    Ok(())
}

#[test]
fn write_failure_does_not_publish_a_key() {
    let entry = mock_entry();
    let mock = entry.as_any().downcast_ref::<Cred>().unwrap();
    mock.set_error(Error::PlatformFailure("private-write-error".into()));
    let initialize = || backend::create_entry(&entry, &fixture_key());
    assert_eq!(initialize().unwrap_err().issue, KeyIssue::Write);
    assert!(backend::read_entry(&entry).unwrap().is_none());
    assert_eq!(initialize().unwrap(), fixture_key());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_retries_share_one_successful_initialization() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let entry = mock_entry();
    with_test_keyring(entry.clone(), async {
        let mock = entry.as_any().downcast_ref::<Cred>().unwrap();
        mock.set_error(Error::NoStorageAccess("locked".into()));
        assert_eq!(
            master_key(Access::Write).await.unwrap_err().issue,
            KeyIssue::Denied
        );
        let keys =
            futures_util::future::try_join_all((0..8).map(|_| master_key(Access::Write))).await?;
        let stored = backend::read_entry(&entry)?.unwrap();
        assert!(keys.iter().all(|key| *key == stored));
        mock.set_error(Error::NoStorageAccess("locked".into()));
        assert_eq!(master_key(Access::Read).await?, stored);
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_store_uses_verified_backend_despite_one_bad_snapshot() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::MIGRATOR.run_to(db::V0_5_3_SCHEMA, db::pool()).await?;
    sqlx::query("INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms) VALUES ('test','test','test',?,1,1)")
        .bind(LEGACY_SECRET).execute(db::pool()).await?;
    db::init().await?;
    sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES ('expired','test',1,'enc:v1:invalid')")
        .execute(db::pool()).await?;
    let path = db::db_path().with_file_name("keys").join("master.key");
    let stale = [7; KEY_LEN];
    backend::create_file(&path, &stale)?;
    let entry = mock_entry();
    entry.set_password(&BASE64_STANDARD.encode(fixture_key()))?;
    let attempt = || with_test_keyring(entry.clone(), master_key(Access::Write));
    sqlx::query("UPDATE workflow_plans SET snapshot = ?")
        .bind(encrypt_with_key("other", &stale)?)
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Conflict);
    sqlx::query("UPDATE workflow_plans SET snapshot = 'enc:v1:invalid'")
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await?, fixture_key());
    assert_eq!(backend::read_file(&path)?, Some(stale));
    let snapshot: String = sqlx::query_scalar("SELECT snapshot FROM workflow_plans")
        .fetch_one(db::pool())
        .await?;
    assert_eq!(snapshot, "enc:v1:invalid");
    sqlx::query("DELETE FROM device_credentials")
        .execute(db::pool())
        .await?;
    assert_eq!(attempt().await?, fixture_key());
    sqlx::query("DELETE FROM workflow_plans")
        .execute(db::pool())
        .await?;
    entry.delete_credential()?;
    assert_eq!(attempt().await.unwrap_err().issue, KeyIssue::Mismatch);
    assert_eq!(backend::read_file(&path)?, Some(stale));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_write_across_processes_uses_one_key() -> Result<()> {
    use std::process::Command;
    const CHILD: &str = "RAUTO_TEST_KEY_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let _guard = db::override_test_db_path(std::path::PathBuf::from(root).join("rauto.db"));
        let ciphertext = store_secret(Some("child fixture")).await?.unwrap();
        sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES (?,'test',1,?)")
            .bind(std::process::id().to_string()).bind(ciphertext).execute(db::pool()).await?;
        return Ok(());
    }
    let _guard = db::isolated_test_db();
    db::init().await?;
    let database = db::db_path();
    let lock = backend::lock(&database.with_file_name("master-key.lock"))?;
    let mut children = Vec::new();
    for _ in 0..4 {
        children.push(Command::new(std::env::current_exe()?)
            .args(["--exact", "infrastructure::db::keyring_store::tests::first_write_across_processes_uses_one_key"])
            .env(CHILD, database.parent().unwrap())
            .stdout(std::process::Stdio::null())
            .spawn()?);
    }
    drop(lock);
    for mut child in children {
        assert!(child.wait()?.success());
    }
    let snapshots: Vec<String> = sqlx::query_scalar("SELECT snapshot FROM workflow_plans")
        .fetch_all(db::pool())
        .await?;
    assert_eq!(snapshots.len(), 4);
    for snapshot in snapshots {
        assert_eq!(
            load_secret(Some(&snapshot)).await?.as_deref(),
            Some("child fixture")
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_default_keychain_initializes_file_only_on_write_and_survives_restart() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init().await?;
    let database = db::db_path();
    let path = database.with_file_name("keys").join("master.key");
    let restart =
        |access| master_key::initialize(database.clone(), access, || failed_keychain_probe(-25307));
    assert_eq!(
        restart(Access::Read).await.unwrap_err().issue,
        KeyIssue::Missing
    );
    assert!(!path.exists());
    let first = restart(Access::Write).await?;
    assert!(backend::read_file(&path)? == Some(first));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
    }
    let encrypted = store_secret(Some("snapshot")).await?.unwrap();
    sqlx::query("INSERT INTO workflow_plans(plan_id,principal,expires_at,snapshot) VALUES ('test','test',1,?)")
        .bind(&encrypted).execute(db::pool()).await?;
    assert!(backend::create_file(&path, &fixture_key()).is_err());
    let recovered = master_key::initialize(database.clone(), Access::Read, || {
        panic!("a verified file key must not require keychain access")
    })
    .await?;
    assert_eq!(decrypt_secret_with_key(&encrypted, &recovered)?, "snapshot");
    std::fs::write(&path, [0; 31])?;
    assert_eq!(
        restart(Access::Write).await.unwrap_err().issue,
        KeyIssue::Invalid
    );
    std::fs::remove_file(&path)?;
    let missing = restart(Access::Write).await;
    assert_eq!(missing.unwrap_err().issue, KeyIssue::Missing);
    assert!(!path.exists());
    Ok(())
}
