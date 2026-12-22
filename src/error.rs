//! Error types for Ferrite. Library code never panics; everything is a `Result`.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("profile '{0}' already exists")]
    ProfileExists(String),

    #[error("profile '{0}' not found")]
    ProfileNotFound(String),

    #[error("invalid profile name '{0}': use 1-64 chars of letters, digits, '_', '-'")]
    InvalidProfileName(String),

    #[error("download SHA1 mismatch for {url}: expected {expected}, got {actual}")]
    Sha1Mismatch {
        url: String,
        expected: String,
        actual: String,
    },

    #[error("download SHA256 mismatch for {name}: expected {expected}, got {actual}")]
    Sha256Mismatch {
        name: String,
        expected: String,
        actual: String,
    },

    #[error("unsupported Minecraft version '{0}'")]
    UnsupportedVersion(String),

    #[error("invalid username '{0}': allowed are letters, digits and '_', max 16 chars")]
    InvalidUsername(String),

    #[error("authentication failed: {0}")]
    Auth(String),

    #[error("Microsoft client id not configured: set FERRITE_MS_CLIENT_ID or create config.toml in the Ferrite app-data dir (see README)")]
    MissingClientId,

    #[error("launch failed: {0}")]
    Launch(String),

    #[error("no Java runtime found; install Java or let Ferrite download one")]
    JavaNotFound,

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;
