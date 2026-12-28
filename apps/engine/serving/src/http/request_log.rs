//! The log line written for every request.

use std::time::Duration;

use axum::extract::Request;
use axum::http::header::{AsHeaderName, CONTENT_LENGTH, USER_AGENT};
use axum::http::HeaderMap;
use axum::response::Response;

/// Shown for a header the caller did not send.
const MISSING: &str = "-";

/// What the log line says about a request. Read first, because the handler consumes the request.
pub(super) struct RequestLog {
    request_id: String,
    method: String,
    path: String,
    content_length: Option<u64>,
    user_agent: String,
    forwarded_for: String,
}

impl RequestLog {
    pub(super) fn read(request: &Request, request_id: &str) -> Self {
        let headers = request.headers();
        let uri = request.uri();
        let path = uri
            .path_and_query()
            .map_or(uri.path(), |path_and_query| path_and_query.as_str());
        Self {
            request_id: request_id.to_string(),
            method: request.method().to_string(),
            path: path.to_string(),
            content_length: content_length(headers),
            user_agent: header_text(headers, USER_AGENT)
                .unwrap_or(MISSING)
                .to_string(),
            forwarded_for: header_text(headers, "x-forwarded-for")
                .unwrap_or(MISSING)
                .to_string(),
        }
    }

    // 5xx = our fault -> error. 4xx = their fault -> warn. rest -> info. so you can wake up
    // somebody for the errors only.
    /// Logs the answered request, at a level that depends on the status of the response.
    pub(super) fn write(&self, response: &Response, elapsed: Duration) {
        let status = response.status().as_u16();
        // the level has to be fixed when we compile, it cant be a variable. so the same line three
        // times, and a small macro that writes it for us.
        macro_rules! log_at {
            ($level:ident, $message:literal) => {
                tracing::$level!(
                    target: "piramid::http",
                    request_id = self.request_id.as_str(),
                    method = self.method.as_str(),
                    path = self.path.as_str(),
                    status = status,
                    elapsed_ms = elapsed.as_millis() as u64,
                    request_content_length = self.content_length,
                    response_content_length = content_length(response.headers()),
                    user_agent = self.user_agent.as_str(),
                    forwarded_for = self.forwarded_for.as_str(),
                    $message
                )
            };
        }
        match status {
            500.. => log_at!(error, "http_request_failed"),
            400..=499 => log_at!(warn, "http_request_client_error"),
            _ => log_at!(info, "http_request"),
        }
    }
}

/// The value of a header, when it is there and is plain text.
pub(super) fn header_text(headers: &HeaderMap, name: impl AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    header_text(headers, CONTENT_LENGTH)?.parse().ok()
}
