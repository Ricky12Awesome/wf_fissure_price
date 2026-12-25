use thiserror::Error;

pub mod config;
pub mod last_seen;
pub mod ocr;
pub mod theme;
pub mod util;
pub mod wfinfo;

#[derive(Error, Debug)]
pub enum Error {
    #[error("Unknown Theme")]
    UnknownTheme,
    #[error("Invalid size, height > width: {1} > {0}")]
    InvalidSize(u32, u32),
    #[error("Invalid Image Format")]
    InvalidImageFormat,
    #[error(transparent)]
    InitializeError(#[from] tesseract::InitializeError),
    #[error(transparent)]
    SetVariableError(#[from] tesseract::SetVariableError),
    #[error(transparent)]
    SerdeJsonError(#[from] serde_json::Error),
    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),
    #[error(transparent)]
    TessBaseApiSetImageSafetyError(#[from] tesseract::plumbing::TessBaseApiSetImageSafetyError),
    #[error(transparent)]
    TessBaseApiGetUtf8TextError(#[from] tesseract::plumbing::TessBaseApiGetUtf8TextError),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
