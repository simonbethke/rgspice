//! Error type shared by all rgspice crates.

use std::fmt;

/// An error produced while parsing or simulating a netlist.
///
/// `message` is a stable English sentence (tests and the docs in
/// `docs/netlist-subset.md` assert it verbatim); `line` is the 1-based
/// netlist line that caused the error when the cause is a bad line, and
/// `None` for whole-netlist or solve-time errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Human-readable, stable error message.
    pub message: String,
    /// 1-based netlist line number, when the error comes from a specific line.
    pub line: Option<u32>,
}

impl Error {
    /// Create a whole-netlist or solve-time error (no line number).
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: None,
        }
    }

    /// Create an error tied to a 1-based netlist line.
    pub fn at(message: impl Into<String>, line: u32) -> Self {
        Self {
            message: message.into(),
            line: Some(line),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{} (line {})", self.message, line),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}

/// Result alias used throughout rgspice.
pub type Result<T> = std::result::Result<T, Error>;
