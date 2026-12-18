use crate::config::paths::rauto_home_dir;
use anyhow::{Context, Result, anyhow};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tar::{Archive, Builder};

pub fn list_backups() -> Result<Vec<PathBuf>> {
    let dir = backups_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut files = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext == "gz")
        {
            files.push(path);
        }
    }

    files.sort();
    files.reverse();
    Ok(files)
}

#[cfg(feature = "server")]
pub fn backup_path_by_name(name: &str) -> Result<PathBuf> {
    backup_path_by_name_in(&backups_dir(), name)
}

#[cfg(any(test, feature = "server"))]
fn backup_path_by_name_in(root: &Path, name: &str) -> Result<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("backup name is required"));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed == "." || trimmed == ".." {
        return Err(anyhow!("invalid backup name"));
    }
    let path = root.join(trimmed);
    let metadata = fs::symlink_metadata(&path)
        .map_err(|_| anyhow!("backup archive not found: {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(anyhow!("backup archive not found: {}", path.display()));
    }
    let canonical_root = fs::canonicalize(root)?;
    let canonical_path = fs::canonicalize(&path)?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(anyhow!("invalid backup archive path"));
    }
    Ok(canonical_path)
}

pub fn create_backup(output: Option<&Path>) -> Result<PathBuf> {
    let root = rauto_home_dir();
    fs::create_dir_all(&root)?;

    let output_path = if let Some(path) = output {
        // If caller provides a directory path (or a path ending with separator),
        // auto-generate filename with timestamp under that directory.
        let raw = path.to_string_lossy();
        if path.is_dir() || raw.ends_with('/') || raw.ends_with('\\') {
            fs::create_dir_all(path)?;
            path.join(default_backup_file_name())
        } else {
            path.to_path_buf()
        }
    } else {
        fs::create_dir_all(backups_dir())?;
        backups_dir().join(default_backup_file_name())
    };

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(&output_path)
        .with_context(|| format!("failed to create backup file: {}", output_path.display()))?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut tar = Builder::new(encoder);
    let archive_root = PathBuf::from("rauto-data");

    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let path = entry.path();
        if matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("backups" | "runtime.lock" | "runtime.json" | "master-key.lock")
        ) {
            continue;
        }
        let rel = archive_root.join(entry.file_name());
        append_path_recursive(&mut tar, &path, &rel)?;
    }

    tar.finish()?;
    Ok(output_path)
}

#[derive(Debug, thiserror::Error)]
#[error("Stop the service and use rauto backup restore <archive> for database or full restores")]
pub struct OfflineRestoreRequired;

pub fn restore_backup(
    archive_path: &Path,
    replace: bool,
    exclusive: Option<&crate::infrastructure::runtime::RuntimeLock>,
) -> Result<()> {
    let online = exclusive.is_none() || crate::infrastructure::db::pool_initialized();
    if online && replace {
        return Err(OfflineRestoreRequired.into());
    }
    if !archive_path.exists() {
        return Err(anyhow!(
            "backup archive not found: {}",
            archive_path.display()
        ));
    }

    let staging = tempfile::Builder::new()
        .prefix("rauto-restore-")
        .tempdir()?;
    let temp_dir = staging.path();

    let file = File::open(archive_path).with_context(|| {
        format!(
            "failed to open backup archive for restore: {}",
            archive_path.display()
        )
    })?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    unpack_archive(&mut archive, temp_dir)?;

    let extracted_root = {
        let root_a = temp_dir.join("rauto-data");
        let root_b = temp_dir.join(".rauto");
        if root_a.exists() {
            root_a
        } else if root_b.exists() {
            root_b
        } else {
            temp_dir.to_path_buf()
        }
    };

    let database = extracted_root.join("rauto.db");
    let sidecars = ["rauto.db-wal", "rauto.db-shm", "rauto.db-journal"];
    let has_sidecars = sidecars
        .iter()
        .any(|name| extracted_root.join(name).exists());
    if online && (database.exists() || has_sidecars) {
        return Err(OfflineRestoreRequired.into());
    }
    anyhow::ensure!(
        !has_sidecars || database.is_file(),
        "backup is missing its database"
    );
    crate::infrastructure::db::inventory_catalog::prepare_restore(&database)?;
    let target = rauto_home_dir();
    if replace {
        clear_rauto_except_backups(&target)?;
    } else if database.is_file() {
        crate::infrastructure::db::checkpoint_before_restore(&target.join("rauto.db"))?;
    }
    fs::create_dir_all(&target)?;
    copy_dir_recursive(&extracted_root, &target)?;
    Ok(())
}

fn unpack_archive<R: Read>(archive: &mut Archive<R>, temp_dir: &Path) -> Result<()> {
    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() && !entry_type.is_dir() {
            return Err(anyhow!(
                "backup archive contains unsupported link or special file"
            ));
        }
        if !entry.unpack_in(temp_dir)? {
            return Err(anyhow!("backup archive contains an unsafe path"));
        }
    }
    Ok(())
}

fn backups_dir() -> PathBuf {
    rauto_home_dir().join("backups")
}

fn default_backup_file_name() -> String {
    format!("rauto-backup-{}.tar.gz", now_epoch_secs())
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn append_path_recursive(
    tar: &mut Builder<GzEncoder<File>>,
    source_path: &Path,
    archive_path: &Path,
) -> Result<()> {
    let metadata = fs::symlink_metadata(source_path)?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.file_type().is_dir() {
        tar.append_dir(archive_path, source_path)?;
        for entry in fs::read_dir(source_path)? {
            let entry = entry?;
            let child_source = entry.path();
            let child_archive = archive_path.join(entry.file_name());
            append_path_recursive(tar, &child_source, &child_archive)?;
        }
    } else if metadata.file_type().is_file() {
        tar.append_path_with_name(source_path, archive_path)?;
    }
    Ok(())
}

fn copy_dir_recursive(source: &Path, target: &Path) -> Result<()> {
    copy_backup_contents(source, target, true)
}

fn copy_backup_contents(source: &Path, target: &Path, root: bool) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        if root
            && matches!(
                entry.file_name().to_str(),
                Some("runtime.lock" | "runtime.json" | "master-key.lock")
            )
        {
            continue;
        }
        let target_path = target.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path)?;
        if fs::symlink_metadata(&target_path)
            .is_ok_and(|target_metadata| target_metadata.file_type().is_symlink())
        {
            return Err(anyhow!("backup restore target contains a symbolic link"));
        }
        if metadata.file_type().is_symlink() {
            return Err(anyhow!("backup archive contains a symbolic link"));
        }
        if metadata.file_type().is_dir() {
            fs::create_dir_all(&target_path)?;
            copy_backup_contents(&source_path, &target_path, false)?;
        } else if metadata.file_type().is_file() {
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&source_path, &target_path)?;
        } else {
            return Err(anyhow!("backup archive contains an unsupported file type"));
        }
    }

    Ok(())
}

fn clear_rauto_except_backups(target: &Path) -> Result<()> {
    if !target.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        let path = entry.path();
        let keep = matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("backups" | "runtime.lock" | "runtime.json" | "master-key.lock")
        );
        if keep {
            continue;
        }
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{backup_path_by_name_in, unpack_archive};

    #[test]
    fn restore_preserves_the_live_lock_inode_and_does_not_import_runtime_tokens() {
        let root = test_root();
        let archive = root.join("archive");
        let target = root.join("target");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(archive.join("runtime.lock"), "old lock").unwrap();
        std::fs::write(archive.join("master-key.lock"), "old lock").unwrap();
        std::fs::write(target.join("master-key.lock"), "current lock").unwrap();
        std::fs::write(archive.join("runtime.json"), "old instance").unwrap();
        std::fs::write(archive.join("data"), "restored data").unwrap();
        std::fs::write(target.join("runtime.json"), "current instance").unwrap();
        let lock_path = target.join("runtime.lock");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        lock.lock().unwrap();
        super::clear_rauto_except_backups(&target).unwrap();
        super::copy_dir_recursive(&archive, &target).unwrap();
        assert_eq!(
            std::fs::read_to_string(target.join("master-key.lock")).unwrap(),
            "current lock"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("runtime.json")).unwrap(),
            "current instance"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("data")).unwrap(),
            "restored data"
        );
        let other = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_path)
            .unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop((other, lock));
        std::fs::remove_dir_all(root).unwrap();
    }
    use flate2::Compression;
    use flate2::read::GzDecoder;
    use flate2::write::GzEncoder;
    use std::fs;
    use std::io::{Cursor, empty};
    use tar::{Archive, Builder, EntryType, Header};

    fn test_root() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rauto-backup-policy-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&root).expect("create backup test root");
        root
    }

    #[test]
    fn backup_names_cannot_escape_the_backup_directory() {
        let root = test_root();
        assert!(backup_path_by_name_in(&root, "../secret.tar.gz").is_err());
        assert!(backup_path_by_name_in(&root, "/etc/passwd").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn backup_names_reject_symbolic_links() {
        use std::os::unix::fs::symlink;

        let root = test_root();
        let outside = root.parent().unwrap().join(format!(
            "rauto-backup-link-target-{:016x}",
            rand::random::<u64>()
        ));
        fs::write(&outside, b"secret").expect("write outside file");
        symlink(&outside, root.join("linked.tar.gz")).expect("create backup symlink");

        assert!(backup_path_by_name_in(&root, "linked.tar.gz").is_err());
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn restore_rejects_links_from_untrusted_archives() {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = Builder::new(encoder);
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Symlink);
        header.set_path("rauto-data/escape").unwrap();
        header.set_link_name("/etc").unwrap();
        header.set_size(0);
        header.set_mode(0o777);
        header.set_cksum();
        builder.append(&header, empty()).unwrap();
        let encoder = builder.into_inner().unwrap();
        let bytes = encoder.finish().unwrap();

        let root = test_root();
        let mut archive = Archive::new(GzDecoder::new(Cursor::new(bytes)));
        let error = unpack_archive(&mut archive, &root)
            .expect_err("archive links must be rejected before extraction");
        assert!(error.to_string().contains("unsupported link"));
        assert!(!root.join("rauto-data/escape").exists());
        let _ = fs::remove_dir_all(root);
    }
}
