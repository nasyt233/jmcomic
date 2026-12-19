//! Error types used by the crate.

use thiserror::Error;

/// Convenience alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong while talking to JMComic or touching local files.
#[derive(Debug, Error)]
pub enum Error {
    /// The underlying HTTP request failed (DNS, TLS, timeout, ...).
    #[error("HTTP request failed: {0}")]
    Http(String),

    /// A URL could not be built or parsed.
    #[error("invalid URL: {0}")]
    Url(#[from] url::ParseError),

    /// A JSON document could not be parsed or serialized.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Local filesystem error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The server response could not be decoded or decrypted.
    #[error("response decode error: {0}")]
    Decode(String),

    /// An API response did not have the expected shape.
    #[error("parse error: {0}")]
    Parse(String),

    /// The remote API returned a non-success business code.
    #[error("API error (code {code}): {message}")]
    Api { code: i64, message: String },

    /// The requested album/chapter does not exist (or was removed).
    #[error("not found: {0}")]
    NotFound(String),

    /// The server says the current session is not logged in / has expired.
    #[error("authentication required: {0}")]
    AuthRequired(String),

    /// Invalid argument supplied by the caller.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Image decoding / re-encoding failed.
    #[error("image error: {0}")]
    Image(String),

    /// Packaging into ZIP/PDF failed.
    #[error("pack error: {0}")]
    Pack(String),
}
