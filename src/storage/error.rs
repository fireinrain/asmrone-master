use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("could not determine a home directory for application data")]
    NoHomeDirectory,

    #[error("filesystem error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("configuration error: {0}")]
    Config(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("invalid domain data: {0}")]
    Domain(#[from] crate::domain::DomainError),
}

pub type Result<T> = std::result::Result<T, StorageError>;
