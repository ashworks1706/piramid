//! How a run fails: with one message that says what was being done.

use std::fmt::{Debug, Display, Formatter};

/// A failed run, reported as its message.
pub struct Failure(pub String);

impl Debug for Failure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure(message)
    }
}

/// Prefix an error with what was being done.
pub trait Context<T> {
    /// The value, or a failure naming what and the error.
    fn context(self, what: &str) -> Result<T, Failure>;
}

impl<T, E: Display> Context<T> for Result<T, E> {
    fn context(self, what: &str) -> Result<T, Failure> {
        self.map_err(|error| Failure(format!("{what}: {error}")))
    }
}
