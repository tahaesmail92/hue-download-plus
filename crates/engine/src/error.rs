use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Http(#[from] reqwest::Error),
    #[error("disk: {0}")]
    Io(#[from] std::io::Error),
    #[error("state file: {0}")]
    State(#[from] serde_json::Error),
    #[error("invalid header: {0}")]
    Header(String),
    #[error("server answered HTTP {0}")]
    Status(u16),
    #[error("server is limiting connections (HTTP 429/503)")]
    Throttled { retry_after: Option<u64> },
    #[error("server ignored the requested byte range")]
    RangeIgnored,
    #[error("connection closed before the segment finished")]
    Incomplete,
    #[error("server sent {got} bytes but announced {expected}")]
    SizeMismatch { expected: u64, got: u64 },
    #[error("could not finish {path}: {source}")]
    Finish {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Error {
    /// Errors worth retrying on another connection attempt.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Error::Http(_) | Error::Incomplete | Error::Throttled { .. } => true,
            Error::Status(code) => *code == 408 || *code == 429 || *code >= 500,
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
