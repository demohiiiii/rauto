use crate::config::paths::rauto_home_dir;
use crate::infrastructure::db;
use anyhow::{Context, Result, anyhow, ensure};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::fs;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tar::{Archive, Builder};
use tempfile::NamedTempFile;

const SIDECARS: [&str; 3] = ["rauto.db-wal", "rauto.db-shm", "rauto.db-journal"];
const STAGING_PREFIX: &str = ".rauto-backup-stage-";
const FILE_KEY: &str = "keys/master.key";

fn reserved(path: &Path) -> bool {
    const RESERVED: &[&str] = &[
        "backups",
        "runtime.lock",
        "runtime.json",
        "master-key.lock",
        "bastion_known_hosts",
    ];
    path.file_name().is_some_and(|name| {
        RESERVED
            .iter()
            .any(|entry| name.eq_ignore_ascii_case(std::ffi::OsStr::new(entry)))
    }) || is_staging(path)
}

fn is_staging(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(STAGING_PREFIX))
}

fn operation_lock(root: &Path) -> Result<File> {
    let backups = root.join("backups");
    fs::create_dir_all(&backups)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(backups.join(".backup.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn staging_in(parent: &Path) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(STAGING_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(parent)?)
}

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
    if trimmed.contains(['/', '\\']) || matches!(trimmed, "." | ".." | ".backup.lock") {
        return Err(anyhow!("invalid backup name"));
    }
    let path = root.join(trimmed);
    let metadata = fs::symlink_metadata(&path).map_err(|_| anyhow!("backup archive not found"))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(anyhow!("backup archive not found"));
    }
    let canonical_root = fs::canonicalize(root)?;
    let canonical_path = fs::canonicalize(&path)?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(anyhow!("invalid backup archive path"));
    }
    Ok(canonical_path)
}

pub async fn create_backup(output: Option<PathBuf>) -> Result<PathBuf> {
    let root = rauto_home_dir();
    tokio::task::spawn_blocking(move || create_in(&root, output.as_deref())).await?
}

fn create_in(root: &Path, output: Option<&Path>) -> Result<PathBuf> {
    let root = root.canonicalize()?;
    let _lock = operation_lock(&root)?;
    let (parent, explicit) = match output {
        None => (root.join("backups"), None),
        Some(path) if path.is_dir() || path.to_string_lossy().ends_with(['/', '\\']) => {
            (path.to_owned(), None)
        }
        Some(path) => {
            let parent = path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            (parent.to_owned(), Some(path))
        }
    };
    fs::create_dir_all(&parent)?;
    let directory = parent.canonicalize()?;
    let destination = match explicit {
        Some(path) => directory.join(path.file_name().context("invalid backup output")?),
        None => directory.join(default_backup_file_name()),
    };
    if destination.starts_with(&root) {
        ensure!(
            destination
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("gz")),
            "backup output inside RAUTO_HOME must have a .gz extension"
        );
    }
    let staging = staging_in(&directory)?;
    let mut file = write_archive(&root, staging.path(), &destination)?;
    if let Some(path) = explicit {
        file.persist(&destination)
            .context("publish backup archive")?;
        return Ok(path.to_owned());
    }
    let mut path = destination;
    loop {
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(parent.join(path.file_name().context("invalid backup name")?)),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                file = error.file;
                path = directory.join(format!(
                    "rauto-backup-{}-{:016x}.tar.gz",
                    now_epoch_secs(),
                    rand::random::<u64>()
                ));
            }
            Err(error) => return Err(error.error.into()),
        }
    }
}

fn write_archive(root: &Path, staging: &Path, destination: &Path) -> Result<NamedTempFile> {
    let snapshot = staging.join("rauto.db");
    db::run_sync(db::backup::snapshot(&root.join("rauto.db"), &snapshot))?;
    let keys = root.join("keys");
    let source_key = root.join(FILE_KEY);
    let staged_key = staging.join(FILE_KEY);
    ensure!(
        !keys.is_symlink() && (!keys.try_exists()? || keys.is_dir()) && !source_key.is_symlink(),
        "invalid backup key location"
    );
    if source_key.try_exists()? {
        ensure!(source_key.is_file(), "invalid backup key file");
        fs::create_dir(staging.join("keys"))?;
        fs::copy(source_key, &staged_key)?;
        db::run_sync(db::backup::validate_snapshot_key(&snapshot))?;
    }
    let mut file = NamedTempFile::new_in(staging)?;
    let mut tar = Builder::new(GzEncoder::new(file.as_file_mut(), Compression::default()));
    let archive_root = Path::new("rauto-data");
    tar.append_path_with_name(&snapshot, archive_root.join("rauto.db"))?;
    if staged_key.try_exists()? {
        tar.append_path_with_name(&staged_key, archive_root.join(FILE_KEY))?;
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if reserved(&path) || name == "rauto.db" || SIDECARS.iter().any(|sidecar| name == *sidecar)
        {
            continue;
        }
        append_path_recursive(&mut tar, &path, &archive_root.join(name), destination)?;
    }
    tar.into_inner()?.finish()?.sync_all()?;
    Ok(file)
}

#[derive(Debug, thiserror::Error)]
#[error(
    "Stop the service and use rauto backup restore <archive> for database, master key or full restores"
)]
pub struct OfflineRestoreRequired;

pub fn restore_backup(
    archive_path: &Path,
    replace: bool,
    exclusive: Option<&crate::infrastructure::runtime::RuntimeLock>,
) -> Result<()> {
    let online = exclusive.is_none() || db::pool_initialized();
    if online && replace {
        return Err(OfflineRestoreRequired.into());
    }
    let target = rauto_home_dir();
    restore_in(archive_path, &target, replace, online)
}

fn restore_in(archive_path: &Path, target: &Path, replace: bool, online: bool) -> Result<()> {
    let _lock = operation_lock(target)?;
    let staging = staging_in(target)?;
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
    io::copy(&mut archive.into_inner(), &mut io::sink()).context("verify backup checksum")?;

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
    let has_sidecars = SIDECARS
        .iter()
        .any(|name| extracted_root.join(name).exists());
    let has_database = database.try_exists()?;
    let key = extracted_root.join(FILE_KEY);
    let has_key = key.try_exists()?;
    if online && (has_database || has_sidecars || has_key) {
        return Err(OfflineRestoreRequired.into());
    }
    ensure!(
        has_database || !(replace || has_sidecars || has_key),
        "backup is missing its database"
    );
    if replace && !has_key {
        let existing_key = target.join(FILE_KEY);
        ensure!(
            !existing_key.is_symlink() && !existing_key.try_exists()?,
            "refusing to remove an existing master key; restore into an empty directory or use merge mode"
        );
    }
    for name in ["keys", "uploads"] {
        let directory = extracted_root.join(name);
        ensure!(
            !directory.try_exists()? || directory.is_dir(),
            "invalid backup directory: {name}"
        );
    }
    if has_database {
        ensure!(database.is_file(), "invalid backup database");
        db::backup::prepare_restore(&database)?;
        if !replace {
            db::backup::checkpoint_before_restore(&target.join("rauto.db"))?;
        }
    }
    install_restore(&extracted_root, target, replace)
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
    tar: &mut Builder<GzEncoder<&mut File>>,
    source_path: &Path,
    archive_path: &Path,
    destination: &Path,
) -> Result<()> {
    if source_path == destination
        || is_staging(source_path)
        || archive_path == Path::new("rauto-data/keys/master.key")
    {
        return Ok(());
    }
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
            append_path_recursive(tar, &child_source, &child_archive, destination)?;
        }
    } else if metadata.file_type().is_file() {
        let mut reader = File::open(source_path)?.take(metadata.len());
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&metadata);
        tar.append_data(&mut header, archive_path, &mut reader)?;
        ensure!(reader.limit() == 0, "file changed size during backup");
    }
    Ok(())
}

struct Restore {
    previous: tempfile::TempDir,
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Restore {
    fn rename(&mut self, from: PathBuf, to: PathBuf) -> Result<()> {
        fs::rename(&from, &to)?;
        self.moves.push((from, to));
        Ok(())
    }

    fn preserve(&mut self, path: PathBuf) -> Result<()> {
        let saved = self.previous.path().join(self.moves.len().to_string());
        self.rename(path, saved)
    }

    fn install(&mut self, source: &Path, target: &Path, replace: bool) -> Result<()> {
        let includes_database = source.join("rauto.db").is_file();
        let existing = fs::read_dir(target)?.collect::<io::Result<Vec<_>>>()?;
        for entry in existing {
            let path = entry.path();
            let sidecar = SIDECARS.iter().any(|name| entry.file_name() == *name);
            if !reserved(&path) && (replace || (includes_database && sidecar)) {
                self.preserve(path)?;
            }
        }
        for entry in fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()? {
            if !reserved(&entry.path()) && !SIDECARS.iter().any(|name| entry.file_name() == *name) {
                self.merge(entry.path(), target.join(entry.file_name()))?;
            }
        }
        Ok(())
    }

    fn merge(&mut self, source: PathBuf, target: PathBuf) -> Result<()> {
        ensure!(
            !target.is_symlink(),
            "backup restore target contains a symbolic link"
        );
        if target.try_exists()? {
            if source.is_dir() && target.is_dir() {
                for entry in fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()? {
                    self.merge(entry.path(), target.join(entry.file_name()))?;
                }
                return Ok(());
            }
            ensure!(
                source.is_file() && target.is_file(),
                "incompatible backup restore target"
            );
            self.preserve(target.clone())?;
        }
        self.rename(source, target)
    }

    fn rollback(self) -> Result<()> {
        let mut failed = false;
        for (from, to) in self.moves.into_iter().rev() {
            if fs::rename(to, from).is_err() {
                failed = true;
            }
        }
        if failed {
            let path = self.previous.keep();
            return Err(anyhow!(
                "restore rollback incomplete; previous files retained at {}",
                path.display()
            ));
        }
        Ok(())
    }
}

fn install_restore(source: &Path, target: &Path, replace: bool) -> Result<()> {
    let mut restore = Restore {
        previous: staging_in(target)?,
        moves: Vec::new(),
    };
    if let Err(error) = restore.install(source, target, replace) {
        restore.rollback()?;
        return Err(error.context("install backup"));
    }
    Ok(())
}

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod tests {
    use super::{backup_path_by_name_in, unpack_archive};

    #[test]
    fn restore_ignores_case_variants_of_local_trust_files() -> anyhow::Result<()> {
        for replace in [false, true] {
            let source = tempfile::tempdir()?;
            let target = tempfile::tempdir()?;
            let alias = "BASTION_Known_Hosts";
            fs::write(source.path().join(alias), "foreign trust")?;
            fs::write(target.path().join("bastion_known_hosts"), "local trust")?;
            super::install_restore(source.path(), target.path(), replace)?;
            assert_eq!(
                fs::read_to_string(target.path().join("bastion_known_hosts"))?,
                "local trust"
            );
            assert_eq!(fs::read_dir(target.path())?.count(), 1);
            assert!(source.path().join(alias).exists());
        }
        Ok(())
    }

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
        std::fs::write(archive.join("bastion_known_hosts"), "foreign trust").unwrap();
        std::fs::write(target.join("bastion_known_hosts"), "local trust").unwrap();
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
        super::install_restore(&archive, &target, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(target.join("bastion_known_hosts")).unwrap(),
            "local trust"
        );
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
