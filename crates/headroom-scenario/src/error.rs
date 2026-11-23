//! One error type for scenario, snapshot and ladder problems.

use std::fmt;

/// Errors that stop a run before any execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A scenario field is invalid. Names the field path, the problem and the fix.
    Invalid {
        path: String,
        problem: String,
        fix: String,
    },
    /// The scenario file could not be read or parsed.
    Parse(String),
    /// A limit snapshot is missing, malformed or does not match its hash.
    Snapshot(String),
}

impl Error {
    pub fn invalid(
        path: impl Into<String>,
        problem: impl Into<String>,
        fix: impl Into<String>,
    ) -> Error {
        Error::Invalid {
            path: path.into(),
            problem: problem.into(),
            fix: fix.into(),
        }
    }

    pub fn snapshot(message: impl Into<String>) -> Error {
        Error::Snapshot(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid { path, problem, fix } => write!(f, "{path}: {problem} ({fix})"),
            Error::Parse(message) => write!(f, "{message}"),
            Error::Snapshot(message) => write!(f, "limit snapshot: {message}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
