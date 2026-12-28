//! Why a request to the watched server did not answer.

/// Anything that stopped a request from answering.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The server could not be reached, or did not answer in time.
    #[error("{0} unreachable: {1}")]
    Unreachable(String, String),
    /// The server refused the request for a missing or wrong API key.
    #[error("{path} was refused: {reason}")]
    Unauthorized {
        /// The request path.
        path: String,
        /// What to change.
        reason: String,
    },
    /// The server answered with a status other than 2xx.
    #[error("{0} returned {1}: {2}")]
    Status(String, u16, String),
    /// The body did not match the shape the dashboard expects.
    #[error("{0}: {1}")]
    Decode(String, String),
    /// The HTTP client itself could not be built.
    #[error("http client: {0}")]
    Build(String),
}
