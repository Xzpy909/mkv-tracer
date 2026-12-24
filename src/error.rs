use std::{fmt, io};

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Why something could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Reading failed.
    Io(io::Error),
    /// It is neither a Matroska nor a WebM file.
    UnknownFormat,
    /// The file is shorter than it should be.
    UnexpectedEnd,
    /// The file is damaged. The text names the part concerned.
    Invalid(&'static str),
    /// The file has no track with this number.
    UnknownTrack(u64),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(error) => write!(f, "reading failed: {error}"),
            Error::UnknownFormat => f.write_str("neither a Matroska nor a WebM file"),
            Error::UnexpectedEnd => f.write_str("unexpected end of the file"),
            Error::Invalid(what) => write!(f, "invalid file: {what}"),
            Error::UnknownTrack(number) => write!(f, "no track with number {number}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Error {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Error::UnexpectedEnd,
            _ => Error::Io(error),
        }
    }
}
