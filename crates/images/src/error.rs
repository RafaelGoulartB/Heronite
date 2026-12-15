use std::fmt;

/// Cloneable error so one failed load can be fanned out to several waiters.
#[derive(Debug, Clone)]
pub enum ImageError {
    NoCandidates,
    Io(String),
    Http(String),
    NotAnImage(String),
    Decode(String),
    AllFailed(Vec<String>),
    Panic(String),
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCandidates => write!(f, "no image candidates"),
            Self::Io(m) => write!(f, "io: {m}"),
            Self::Http(m) => write!(f, "http: {m}"),
            Self::NotAnImage(m) => write!(f, "not an image: {m}"),
            Self::Decode(m) => write!(f, "decode: {m}"),
            Self::AllFailed(v) => write!(f, "all candidates failed: {}", v.join("; ")),
            Self::Panic(m) => write!(f, "panic: {m}"),
        }
    }
}

impl std::error::Error for ImageError {}

impl From<std::io::Error> for ImageError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ImageError>;
