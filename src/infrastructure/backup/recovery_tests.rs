use super::{Restore, create_in, restore_in, staging_in};
use crate::infrastructure::db;
use anyhow::Result;
use flate2::{Compression, write::GzEncoder};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::fs;
use std::path::Path;

fn archive_file(archive: &Path, name: &str, data: &[u8]) -> Result<()> {
    let encoder = GzEncoder::new(fs::File::create(archive)?, Compression::default());
    let mut tar = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o600);
    tar.append_data(&mut header, name, data)?;
    tar.into_inner()?.finish()?;
    Ok(())
}

#[test]
fn live_backups_include_committed_wal_data_and_never_archive_the_output() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init_sync()?;
    let database = db::db_path();
    let root = database.parent().unwrap();
    let output = root.join("uploads/report.tar.gz");
    fs::write(root.join("Bastion_Known_Hosts"), "local trust")?;
    let restored = tempfile::tempdir()?;
    assert!(create_in(root, Some(&root.join("keys/master.key"))).is_err());
    assert!(!root.join("keys/master.key").exists());
    db::run_sync(async {
        let mut writer = db::pool().acquire().await?;
        sqlx::query("INSERT INTO connections(name,host,created_at_ms,updated_at_ms) VALUES('edge','192.0.2.1',1,1)")
            .execute(&mut *writer).await?;
        assert!(root.join("rauto.db-wal").metadata()?.len() > 0);
        Ok(())
    })?;
    let first = create_in(root, None)?;
    let second = create_in(root, None)?;
    assert_ne!(first, second);
    assert!(first.is_file() && second.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(first.metadata()?.permissions().mode() & 0o777, 0o600);
    }
    for _ in 0..2 {
        assert_eq!(create_in(root, Some(&output))?, output);
    }
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(&output)?));
    let names = tar
        .entries()?
        .map(|entry| Ok(entry?.path()?.into_owned()))
        .collect::<Result<Vec<_>>>()?;
    assert!(names.contains(&"rauto-data/rauto.db".into()));
    for path in names {
        assert!(!path.ends_with("Bastion_Known_Hosts"));
        assert!(!path.ends_with("report.tar.gz"));
        assert!(!path.to_string_lossy().contains(super::STAGING_PREFIX));
        assert!(!super::SIDECARS.iter().any(|name| path.ends_with(name)));
    }
    fs::write(restored.path().join("obsolete"), "replace me")?;
    restore_in(&output, restored.path(), true, false)?;
    assert!(!restored.path().join("obsolete").exists());
    db::run_sync(async {
        let options = SqliteConnectOptions::new().filename(restored.path().join("rauto.db"));
        let mut connection = SqliteConnection::connect_with(&options).await?;
        let address: String = sqlx::query_scalar("SELECT host FROM connections WHERE name='edge'")
            .fetch_one(&mut connection)
            .await?;
        assert_eq!(address, "192.0.2.1");
        connection.close().await?;
        Ok(())
    })
}

#[test]
fn restore_protects_the_existing_key_from_incomplete_archives() -> Result<()> {
    let _guard = db::isolated_test_db();
    db::init_sync()?;
    let database = db::db_path();
    let root = database.parent().unwrap();
    let target = tempfile::tempdir()?;
    let key = target.path().join("keys/master.key");
    fs::create_dir_all(key.parent().unwrap())?;
    fs::write(&key, [7; 32])?;
    let archive = root.join("key-only.tar.gz");
    archive_file(&archive, "rauto-data/keys/master.key", &[9; 32])?;
    let failure = restore_in(&archive, target.path(), false, true).unwrap_err();
    assert!(failure.is::<super::OfflineRestoreRequired>());
    assert!(restore_in(&archive, target.path(), false, false).is_err());
    let no_key = create_in(root, None)?;
    assert!(restore_in(&no_key, target.path(), true, false).is_err());
    assert_eq!(fs::read(&key)?, [7; 32]);
    assert!(!target.path().join("rauto.db").exists());
    fs::create_dir_all(root.join("keys"))?;
    fs::write(root.join("keys/master.key"), b"invalid")?;
    assert!(create_in(root, None).is_err());
    assert_eq!(fs::read(&key)?, [7; 32]);
    fs::write(root.join("keys/master.key"), [9; 32])?;
    let ciphertext = db::run_sync(async {
        Ok(db::keyring_store::store_secret(Some("fixture"))
            .await?
            .unwrap())
    })?;
    let complete = create_in(root, None)?;
    let original = fs::read(&complete)?;
    fs::write(root.join("keys/master.key"), [8; 32])?;
    let failure = create_in(root, Some(&complete)).unwrap_err();
    assert_eq!(
        failure
            .downcast_ref::<db::keyring_store::MasterKeyError>()
            .unwrap()
            .issue,
        db::keyring_store::KeyIssue::Mismatch
    );
    assert!(fs::read(&complete)? == original);
    assert_eq!(fs::read(root.join("keys/master.key"))?, [8; 32]);
    let mismatched = root.join("legacy.tar.gz");
    let legacy = tempfile::tempdir()?;
    let snapshot = legacy.path().join("rauto.db");
    db::run_sync(db::backup::snapshot(&database, &snapshot))?;
    let mut tar = tar::Builder::new(GzEncoder::new(
        fs::File::create(&mismatched)?,
        Compression::default(),
    ));
    tar.append_path_with_name(snapshot, "rauto-data/rauto.db")?;
    tar.append_path_with_name(root.join("keys/master.key"), "rauto-data/keys/master.key")?;
    tar.into_inner()?.finish()?;
    let failure = restore_in(&mismatched, target.path(), true, false).unwrap_err();
    assert_eq!(
        failure
            .downcast_ref::<db::keyring_store::MasterKeyError>()
            .unwrap()
            .issue,
        db::keyring_store::KeyIssue::Mismatch
    );
    assert_eq!(fs::read(&key)?, [7; 32]);
    restore_in(&complete, target.path(), true, false)?;
    assert_eq!(fs::read(&key)?, [9; 32]);
    let _restored = db::override_test_db_path(target.path().join("rauto.db"));
    let decrypted = db::run_sync(db::keyring_store::load_secret(Some(&ciphertext)))?;
    assert_eq!(decrypted.as_deref(), Some("fixture"));
    Ok(())
}

#[test]
fn invalid_archives_leave_existing_files_untouched() -> Result<()> {
    let root = tempfile::tempdir()?;
    let archive = root.path().join("input.tar.gz");
    let target = root.path().join("target");
    fs::create_dir(&target)?;
    let original = target.join("settings");
    fs::write(&original, "original")?;
    for name in [
        "rauto-data/settings",
        "rauto-data/rauto.db",
        "rauto-data/rauto.db-wal",
    ] {
        archive_file(&archive, name, b"not a database")?;
        assert!(restore_in(&archive, &target, true, false).is_err());
        assert_eq!(fs::read_to_string(&original)?, "original");
    }
    archive_file(&archive, "rauto-data/settings", b"replacement")?;
    let file = fs::OpenOptions::new().write(true).open(&archive)?;
    file.set_len(file.metadata()?.len() - 4)?;
    drop(file);
    assert!(restore_in(&archive, &target, false, true).is_err());
    assert_eq!(fs::read_to_string(&original)?, "original");
    archive_file(&archive, "rauto-data/settings", b"replacement")?;
    restore_in(&archive, &target, false, true)?;
    assert_eq!(fs::read_to_string(&original)?, "replacement");
    Ok(())
}

#[test]
fn failed_write_preserves_previous_archive_and_cleans_staging() -> Result<()> {
    let root = tempfile::tempdir()?;
    let output = root.path().join("existing.tar.gz");
    fs::write(&output, "previous")?;
    let database = root.path().join("rauto.db");
    fs::write(&database, "not a database")?;
    assert!(create_in(root.path(), Some(&output)).is_err());
    assert_eq!(fs::read_to_string(&output)?, "previous");
    assert!(create_in(root.path(), Some(&database)).is_err());
    assert_eq!(fs::read_to_string(&database)?, "not a database");
    assert!(!fs::read_dir(root.path())?.any(|entry| super::is_staging(&entry.unwrap().path())));
    Ok(())
}

#[test]
fn merge_failure_rolls_back_new_and_replaced_files() -> Result<()> {
    let source = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let mut restore = Restore {
        previous: staging_in(target.path())?,
        moves: Vec::new(),
    };
    fs::write(target.path().join("existing"), "original")?;
    for name in ["new", "existing"] {
        let incoming = source.path().join(name);
        fs::write(&incoming, "imported")?;
        restore.merge(incoming, target.path().join(name))?;
    }
    assert!(
        restore
            .merge(source.path().join("missing"), target.path().join("other"))
            .is_err()
    );
    restore.rollback()?;
    assert!(!target.path().join("new").exists());
    assert_eq!(
        fs::read_to_string(target.path().join("existing"))?,
        "original"
    );
    Ok(())
}
