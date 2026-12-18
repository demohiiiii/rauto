use super::{BASE64_STANDARD, Engine, Key, KeyIssue, MasterKeyError};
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

#[cfg(not(test))]
pub(super) fn open() -> Result<Option<Arc<Entry>>, MasterKeyError> {
    #[cfg(target_os = "macos")]
    use apple_native_keyring_store::keychain::Store;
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
        let store = match Store::new() {
            Ok(store) => store,
            #[cfg(all(unix, not(target_os = "macos")))]
            Err(Error::PlatformFailure(source))
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
                    && missing_session_bus(source.as_ref()) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(classify(error)),
        };
        let entry = store
            .build(SERVICE_NAME, MASTER_KEY_REF, None)
            .map_err(classify)?;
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

fn classify(error: Error) -> MasterKeyError {
    #[cfg(target_os = "macos")]
    let os_status = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<security_framework::base::Error>())
        .map(|error| error.code());
    #[cfg(not(target_os = "macos"))]
    let os_status = None;
    let issue = match os_status {
        Some(-25291 | -25294) => KeyIssue::Unavailable,
        Some(-128 | -25293 | -25308 | -25315) => KeyIssue::Denied,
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

pub(super) fn read_entry(entry: &Entry) -> Result<Option<Key>, MasterKeyError> {
    match entry.get_password() {
        Ok(raw) => BASE64_STANDARD
            .decode(raw.trim())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Some)
            .ok_or_else(|| MasterKeyError::new("keyring", KeyIssue::Invalid)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(classify(error)),
    }
}

pub(super) fn create_entry(entry: &Entry, key: &Key) -> Result<(), MasterKeyError> {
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
    result.map_err(|error| {
        let mut failure = classify(error);
        if failure.issue == KeyIssue::Unavailable {
            failure.issue = KeyIssue::Write;
        }
        failure
    })?;
    if read_entry(entry)?.as_ref() != Some(key) {
        return Err(MasterKeyError::new("keyring", KeyIssue::Write));
    }
    Ok(())
}

fn file_error(error: io::Error, default: KeyIssue) -> MasterKeyError {
    let issue = if error.kind() == io::ErrorKind::PermissionDenied {
        KeyIssue::Denied
    } else {
        default
    };
    MasterKeyError::new("file", issue)
}

pub(super) fn read_file(path: &Path) -> Result<Option<Key>, MasterKeyError> {
    let unavailable = |error| file_error(error, KeyIssue::Unavailable);
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unavailable(error)),
    };
    if !metadata.is_file() || metadata.len() != 32 {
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
    let write = |error| file_error(error, KeyIssue::Write);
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
