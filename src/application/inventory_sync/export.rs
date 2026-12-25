use super::{
    MAX_PAGE_SIZE, db, device_credential_store, inventory_catalog, matches_credential_revision,
};
use crate::infrastructure::db::keyring_store::{DecryptError, MasterKeyError};
use crate::interfaces::api::models::integrations::{
    CredentialExportRequest, CredentialExportResponse, CredentialSecretItem,
};
use device_credential_store::{AuthDataError, SecretField};

pub(crate) const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_CONCURRENT_EXPORTS: usize = 2;

pub(crate) enum ExportError {
    Invalid,
    TooLarge,
    Busy,
    Missing,
    Changed,
    Key {
        credential_id: String,
        field: SecretField,
        source: MasterKeyError,
    },
    Decryption {
        credential_id: String,
        field: SecretField,
        kind: &'static str,
    },
    Storage,
}

pub(crate) async fn export(
    request: CredentialExportRequest,
) -> Result<CredentialExportResponse, ExportError> {
    let mut ids = request.credential_ids;
    if ids
        .iter()
        .any(|id| id.trim().is_empty() || id.trim() != id || id.chars().any(char::is_control))
    {
        return Err(ExportError::Invalid);
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > usize::from(MAX_PAGE_SIZE) {
        return Err(ExportError::Invalid);
    }
    let mut transaction = db::pool().begin().await.map_err(|_| ExportError::Storage)?;
    let catalog = inventory_catalog::read(&mut transaction)
        .await
        .map_err(|_| ExportError::Storage)?;
    if !matches_credential_revision(&catalog, request.expected_credential_catalog_revision) {
        return Err(ExportError::Changed);
    }
    let selection = device_credential_store::export_selection(
        &mut transaction,
        &ids,
        MAX_PAGE_SIZE + 1,
        MAX_EXPORT_BYTES,
    )
    .await
    .map_err(|_| ExportError::Storage)?
    .ok_or(ExportError::TooLarge)?;
    if !ids.is_empty() && ids.len() != selection.len() {
        return Err(ExportError::Missing);
    }
    if selection.len() > usize::from(MAX_PAGE_SIZE) {
        return Err(ExportError::Invalid);
    }
    transaction
        .commit()
        .await
        .map_err(|_| ExportError::Storage)?;
    let mut items = Vec::with_capacity(selection.len());
    for record in selection {
        let credential_id = record.id().map_err(|_| ExportError::Storage)?;
        let (revision, credential) = match record.resolve().await {
            Ok(resolved) => resolved,
            Err(error) => return Err(classify_resolve_error(credential_id, error)),
        };
        items.push(CredentialSecretItem {
            credential_id,
            revision,
            name: credential.name,
            username: credential.username,
            auth_type: credential.auth_type,
            password: credential.password,
            private_key: credential.private_key,
            private_key_path: credential.private_key_path,
            passphrase: credential.passphrase,
            enable_enabled: credential.enable_enabled,
            enable_password: credential.enable_password,
        });
    }
    let mut connection = db::pool()
        .acquire()
        .await
        .map_err(|_| ExportError::Storage)?;
    let current = inventory_catalog::read(&mut connection)
        .await
        .map_err(|_| ExportError::Storage)?;
    if current.instance_id != catalog.instance_id
        || current.catalog_epoch != catalog.catalog_epoch
        || current.credential_catalog_revision != catalog.credential_catalog_revision
    {
        return Err(ExportError::Changed);
    }
    Ok(CredentialExportResponse {
        instance_id: catalog.instance_id,
        catalog_epoch: catalog.catalog_epoch,
        credential_catalog_revision: catalog.credential_catalog_revision,
        items,
    })
}

fn classify_resolve_error(credential_id: String, error: anyhow::Error) -> ExportError {
    if error.is::<sqlx::Error>() {
        return ExportError::Storage;
    }
    let field = error
        .downcast_ref::<SecretField>()
        .copied()
        .unwrap_or(SecretField::Login);
    let error = match error.downcast::<MasterKeyError>() {
        Ok(source) => {
            return ExportError::Key {
                credential_id,
                field,
                source,
            };
        }
        Err(error) => error,
    };
    let kind = match error.downcast_ref::<DecryptError>() {
        Some(DecryptError::UnsupportedFormat) => "unsupported_ciphertext_format",
        Some(DecryptError::Unreadable) => "ciphertext_unreadable",
        None => match error.downcast_ref::<AuthDataError>() {
            Some(AuthDataError::Metadata) => {
                return ExportError::Decryption {
                    credential_id,
                    field: SecretField::Metadata,
                    kind: "invalid_auth_metadata",
                };
            }
            Some(AuthDataError::Secret) => "invalid_auth_secret",
            Some(AuthDataError::MissingPassword) => "missing_password",
            None => "credential_record_invalid",
        },
    };
    ExportError::Decryption {
        credential_id,
        field,
        kind,
    }
}
