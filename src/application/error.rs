use crate::config::device_credential_store::CredentialError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidRequest,
    #[cfg(feature = "server")]
    Unauthorized,
    #[cfg(feature = "server")]
    Shared(super::shared_sessions::SharedError),
    #[cfg(feature = "server")]
    PreconditionFailed,
    NotFound,
    Conflict,
    Unavailable,
    Internal,
}

#[derive(Debug)]
pub struct ApiError {
    pub kind: ErrorKind,
    pub message: String,
}

impl ApiError {
    pub(crate) fn credential(error: anyhow::Error) -> Self {
        let error = CredentialError::classify(error);
        match error {
            CredentialError::Changed | CredentialError::Referenced(..) => {
                Self::conflict(error.to_string())
            }
            CredentialError::Storage => Self::internal(error.to_string()),
            CredentialError::KeyUnavailable => Self::service_unavailable(error.to_string()),
            CredentialError::Missing(_)
            | CredentialError::Duplicate(_)
            | CredentialError::Invalid(_) => Self::bad_request(error.to_string()),
        }
    }

    pub(crate) fn command_policy(error: anyhow::Error) -> Self {
        if error.is::<crate::config::command_blacklist::ReadError>() {
            Self::internal(error.to_string())
        } else {
            Self::bad_request(error.to_string())
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::InvalidRequest,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Internal,
            message: message.into(),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Conflict,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::NotFound,
            message: message.into(),
        }
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Unavailable,
            message: message.into(),
        }
    }
}

impl<E> From<E> for ApiError
where
    E: Into<anyhow::Error>,
{
    fn from(value: E) -> Self {
        let err: anyhow::Error = value.into();
        if err.is::<CredentialError>() {
            return Self::credential(err);
        }
        ApiError::internal(err.to_string())
    }
}
