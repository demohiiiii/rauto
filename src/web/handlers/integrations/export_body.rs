use super::export::{ExportError, MAX_EXPORT_BYTES};
use crate::interfaces::api::models::integrations::CredentialExportResponse;
use bytes::Bytes;
use std::io::{self, Write};
use tokio::sync::OwnedSemaphorePermit;
use zeroize::Zeroizing;

struct ExportBody {
    data: Zeroizing<Vec<u8>>,
    _permit: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for ExportBody {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl Write for ExportBody {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_EXPORT_BYTES - self.data.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let required = self.data.len() + bytes.len();
        if required > self.data.capacity() {
            let capacity = required.next_power_of_two().min(MAX_EXPORT_BYTES);
            let mut next = Zeroizing::new(Vec::with_capacity(capacity));
            next.extend_from_slice(&self.data);
            self.data = next;
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode(
    snapshot: &CredentialExportResponse,
    permit: OwnedSemaphorePermit,
) -> Result<Bytes, ExportError> {
    let mut body = ExportBody {
        data: Zeroizing::new(Vec::with_capacity(4096)),
        _permit: permit,
    };
    serde_json::to_writer(&mut body, snapshot).map_err(|error| {
        if error.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            ExportError::TooLarge
        } else {
            ExportError::Storage
        }
    })?;
    Ok(Bytes::from_owner(body))
}
