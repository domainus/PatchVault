use thiserror::Error;

#[derive(Debug, Error)]
pub enum PatchVaultError {
    #[error("Some files match this release. Review the missing or different files before repairing.")]
    PartialOverlay(Vec<String>),
    #[error("GitHub API rate limit reached")]
    GithubLimit,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("URL parse error: {0}")]
    Url(#[from] url::ParseError),

    #[error("Archive error: {0}")]
    Archive(String),

    #[error("Steam library error: {0}")]
    Steam(String),

    #[error("Authentication error ({provider}): {message}")]
    Auth { provider: String, message: String },

    #[error("Checksum mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),
}

pub type Result<T> = std::result::Result<T, PatchVaultError>;
