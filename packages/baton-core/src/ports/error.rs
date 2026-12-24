use std::fmt;

/// Why a persisted record could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    NotFound,
    Failed(String),
}
impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => formatter.write_str("Record not found"),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}
impl std::error::Error for LoadError {}
impl From<std::io::Error> for LoadError {
    fn from(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::NotFound {
            Self::NotFound
        } else {
            Self::Failed(error.to_string())
        }
    }
}
impl From<String> for LoadError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}
impl From<LoadError> for String {
    fn from(error: LoadError) -> Self {
        error.to_string()
    }
}

/// Why a lease was not granted. `Busy` is worth retrying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseError {
    Busy(String),
    Failed(String),
}
impl fmt::Display for LeaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}
impl std::error::Error for LeaseError {}
impl From<String> for LeaseError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}
impl From<LeaseError> for String {
    fn from(error: LeaseError) -> Self {
        error.to_string()
    }
}
