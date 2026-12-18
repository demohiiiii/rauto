use super::{BASE64_STANDARD, Engine, KEY_LEN, Key, KeyIssue, MasterKeyError};
use keyring_core::{Entry, Error};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
#[cfg(not(test))]
use std::sync::Arc;

#[cfg(not(test))]
const SERVICE_NAME: &str = "rauto";
#[cfg(not(test))]
const MASTER_KEY_REF: &str = "master/encryption-key/v1";
#[cfg(target_os = "macos")]
const NO_DEFAULT_KEYCHAIN: i32 = -25307;
#[cfg(all(target_os = "macos", not(test)))]
const DUPLICATE_ITEM: i32 = -25299;

pub(super) fn lock(path: &Path) -> Result<fs::File, MasterKeyError> {
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let unavailable = |_| MasterKeyError::new("lock", KeyIssue::Unavailable);
    let file = options.open(path).map_err(unavailable)?;
    file.lock().map_err(unavailable)?;
    Ok(file)
}

#[cfg(test)]
pub(super) fn system_lock(database: &Path) -> Result<Option<fs::File>, MasterKeyError> {
    lock(&database.with_file_name("mock-keyring.lock")).map(Some)
}

#[cfg(all(
    not(test),
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
pub(super) fn system_lock(_: &Path) -> Result<Option<fs::File>, MasterKeyError> {
    use nix::unistd::{Uid, User};
    let user = User::from_uid(Uid::effective())
        .ok()
        .flatten()
        .filter(|user| user.dir.is_absolute())
        .ok_or_else(|| MasterKeyError::new("lock", KeyIssue::Unavailable))?;
    lock(&user.dir.join(".rauto-master-key-v1.lock")).map(Some)
}

#[cfg(all(not(test), windows))]
pub(super) fn system_lock(_: &Path) -> Result<Option<fs::File>, MasterKeyError> {
    let root =
        dirs::data_local_dir().ok_or_else(|| MasterKeyError::new("lock", KeyIssue::Unavailable))?;
    lock(&root.join("rauto-master-key-v1.lock")).map(Some)
}

#[cfg(all(
    not(test),
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        not(any(unix, windows))
    )
))]
pub(super) fn system_lock(_: &Path) -> Result<Option<fs::File>, MasterKeyError> {
    Ok(None)
}

#[cfg(not(test))]
pub(super) fn open() -> Result<Option<Arc<Entry>>, MasterKeyError> {
    #[cfg(target_os = "macos")]
    use apple_native_keyring_store::keychain::{Store, decode_error};
    #[cfg(target_os = "windows")]
    use windows_native_keyring_store::Store;
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    use zbus_secret_service_keyring_store::Store;

    #[cfg(all(any(unix, windows), not(any(target_os = "ios", target_os = "android"))))]
    {
        use keyring_core::api::CredentialStoreApi;
        #[cfg(target_os = "macos")]
        {
            use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
            match SecKeychain::default_for_domain(SecPreferencesDomain::User) {
                Ok(_) => {}
                Err(error) if error.code() == NO_DEFAULT_KEYCHAIN => return Ok(None),
                Err(error) => return Err(classify(&decode_error(error))),
            }
        }
        let store = match Store::new() {
            Ok(store) => store,
            #[cfg(all(unix, not(target_os = "macos")))]
            Err(Error::PlatformFailure(source))
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
                    && missing_session_bus(source.as_ref()) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(classify(&error)),
        };
        let entry = store
            .build(SERVICE_NAME, MASTER_KEY_REF, None)
            .map_err(|error| classify(&error))?;
        Ok(Some(Arc::new(entry)))
    }
    #[cfg(not(all(any(unix, windows), not(any(target_os = "ios", target_os = "android")))))]
    Ok(None)
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn missing_session_bus(source: &(dyn std::error::Error + 'static)) -> bool {
    if matches!(
        source.downcast_ref::<secret_service::Error>(),
        Some(secret_service::Error::Unavailable)
    ) {
        return true;
    }
    std::iter::successors(Some(source), |error| error.source()).any(|error| {
        error
            .downcast_ref::<std::sync::Arc<io::Error>>()
            .is_some_and(|cause| cause.kind() == io::ErrorKind::NotFound)
    })
}

#[cfg(all(
    test,
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
#[test]
fn missing_bus_is_not_a_permission_or_transient_failure() {
    for kind in [
        io::ErrorKind::NotFound,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::ConnectionRefused,
    ] {
        let cause = std::sync::Arc::new(io::Error::from(kind));
        assert_eq!(missing_session_bus(&cause), kind == io::ErrorKind::NotFound);
    }
    assert!(!missing_session_bus(&secret_service::Error::Locked));
}

fn classify(error: &Error) -> MasterKeyError {
    #[cfg(target_os = "macos")]
    let os_status = std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<security_framework::base::Error>())
        .map(|error| error.code());
    #[cfg(not(target_os = "macos"))]
    let os_status = None;
    const NOT_AVAILABLE: i32 = -25291;
    const NO_SUCH_KEYCHAIN: i32 = -25294;
    const USER_CANCELLED: i32 = -128;
    const AUTH_FAILED: i32 = -25293;
    const INTERACTION_NOT_ALLOWED: i32 = -25308;
    const INTERACTION_REQUIRED: i32 = -25315;
    let issue = match os_status {
        Some(NOT_AVAILABLE | NO_SUCH_KEYCHAIN) => KeyIssue::Unavailable,
        Some(USER_CANCELLED | AUTH_FAILED | INTERACTION_NOT_ALLOWED | INTERACTION_REQUIRED) => {
            KeyIssue::Denied
        }
        _ => match error {
            Error::NoStorageAccess(_) => KeyIssue::Denied,
            Error::BadEncoding(_)
            | Error::BadDataFormat(..)
            | Error::BadStoreFormat(_)
            | Error::Ambiguous(_) => KeyIssue::Invalid,
            _ => KeyIssue::Unavailable,
        },
    };
    MasterKeyError {
        backend: "keyring",
        issue,
        os_status,
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn classifies_missing_default_keychain_as_unavailable() {
        let error = apple_native_keyring_store::keychain::decode_error(
            security_framework::base::Error::from_code(NO_DEFAULT_KEYCHAIN),
        );
        let failure = classify(&error);
        assert_eq!(failure.issue, KeyIssue::Unavailable);
        assert_eq!(failure.os_status, Some(NO_DEFAULT_KEYCHAIN));
    }

    #[test]
    fn keeps_keychain_access_failures_denied() {
        for status in [-128, -25293, -25308, -25315] {
            let error = apple_native_keyring_store::keychain::decode_error(
                security_framework::base::Error::from_code(status),
            );
            let failure = classify(&error);
            assert_eq!(failure.issue, KeyIssue::Denied);
            assert_eq!(failure.os_status, Some(status));
        }
    }
}

pub(super) fn read_entry(entry: &Entry) -> Result<Option<Key>, MasterKeyError> {
    match entry.get_password() {
        Ok(raw) => BASE64_STANDARD
            .decode(raw.trim())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Some)
            .ok_or_else(|| MasterKeyError::new("keyring", KeyIssue::Invalid)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(classify(&error)),
    }
}

pub(super) fn create_entry(entry: &Entry, key: &Key) -> Result<Key, MasterKeyError> {
    let encoded = BASE64_STANDARD.encode(key);
    #[cfg(all(target_os = "macos", not(test)))]
    let result = {
        use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
        SecKeychain::default_for_domain(SecPreferencesDomain::User)
            .and_then(|keychain| {
                keychain.add_generic_password(SERVICE_NAME, MASTER_KEY_REF, encoded.as_bytes())
            })
            .map_err(apple_native_keyring_store::keychain::decode_error)
    };
    #[cfg(any(not(target_os = "macos"), test))]
    let result = entry.set_password(&encoded);
    if let Err(error) = result {
        let mut failure = classify(&error);
        #[cfg(all(target_os = "macos", not(test)))]
        if failure.os_status == Some(DUPLICATE_ITEM) {
            return read_entry(entry)?.ok_or(failure);
        }
        if failure.issue == KeyIssue::Unavailable {
            failure.issue = KeyIssue::Write;
        }
        return Err(failure);
    }
    if read_entry(entry)?.as_ref() != Some(key) {
        return Err(MasterKeyError::new("keyring", KeyIssue::Write));
    }
    Ok(*key)
}

fn file_error(error: &io::Error, default: KeyIssue) -> MasterKeyError {
    let issue = if error.kind() == io::ErrorKind::PermissionDenied {
        KeyIssue::Denied
    } else {
        default
    };
    MasterKeyError::new("file", issue)
}

pub(super) fn read_file(path: &Path) -> Result<Option<Key>, MasterKeyError> {
    let unavailable = |error| file_error(&error, KeyIssue::Unavailable);
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unavailable(error)),
    };
    if !metadata.is_file() || metadata.len() != KEY_LEN as u64 {
        return Err(MasterKeyError::new("file", KeyIssue::Invalid));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o777 != 0o600 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(unavailable)?;
        }
    }
    fs::read(path)
        .map_err(unavailable)?
        .try_into()
        .map(Some)
        .map_err(|_| MasterKeyError::new("file", KeyIssue::Invalid))
}

pub(super) fn create_file(path: &Path, key: &Key) -> Result<(), MasterKeyError> {
    let write = |error| file_error(&error, KeyIssue::Write);
    let parent = path
        .parent()
        .ok_or_else(|| MasterKeyError::new("file", KeyIssue::Write))?;
    fs::create_dir_all(parent).map_err(write)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(write)?;
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(write)?;
    temporary.write_all(key).map_err(write)?;
    temporary.as_file().sync_all().map_err(write)?;
    temporary
        .persist_noclobber(path)
        .map_err(|error| write(error.error))?;
    if read_file(path)?.as_ref() != Some(key) {
        return Err(MasterKeyError::new("file", KeyIssue::Write));
    }
    Ok(())
}
