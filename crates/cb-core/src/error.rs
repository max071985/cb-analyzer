use thiserror::Error;

/// Errors produced by `cb-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid JPEG file: {0}")]
    InvalidJpeg(String),

    #[error("invalid or missing FLIR FFF container: {0}")]
    InvalidFff(String),

    #[error("missing FFF record 0x{0:02x}")]
    MissingFffRecord(u16),

    #[error("PNG decode error: {0}")]
    PngDecode(String),

    #[error("image decode error: {0}")]
    ImageDecode(#[from] image::ImageError),

    #[error("alignment failed: {0}")]
    AlignmentFailed(String),

    #[error("invalid board profile: {0}")]
    InvalidProfile(String),
}
