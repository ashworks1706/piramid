//! Request id assignment.

// every request gets a name tag. when somebody says "it failed", they send the id and we find
// exactly that line in the logs. if the caller brings an id, we keep it, so its the same one in
// their logs and in ours.

use std::time::Instant;

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use uuid::Uuid;

use super::request_log::{header_text, RequestLog};

/// The header a caller sends its own id in, and the response returns the id in.
const REQUEST_ID_HEADER: &str = "x-request-id";

/// Request ID stored in request extensions.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Assigns a request ID, adds it to extensions, echoes it in the response header, and logs the
/// request once it is answered.
pub async fn assign_request_id(mut request: Request, next: Next) -> Response {
    let request_id = header_text(request.headers(), REQUEST_ID_HEADER)
        .filter(|id| !id.trim().is_empty())
        .map_or_else(|| Uuid::new_v4().to_string(), ToOwned::to_owned);
    let log = RequestLog::read(&request, &request_id);
    request
        .extensions_mut()
        .insert(RequestId(request_id.clone()));

    let start = Instant::now();
    let mut response = next.run(request).await;
    log.write(&response, start.elapsed());

    if let Ok(value) = request_id.parse() {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
    response
}
