//! Request id assignment and per-request logging.

// every request gets a name tag. when somebody says "it failed", they send the id and we find
// exactly that line in the logs. if the caller brings an id, we keep it, so its the same one in
// their logs and in ours.

use axum::{body::Body, http::Request, middleware::Next, response::Response};
use std::time::Instant;
use uuid::Uuid;

/// Request ID stored in request extensions.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Assigns a request ID, adds it to extensions, and echoes it in the response header.
pub async fn assign_request_id(mut request: Request<Body>, next: Next) -> Response {
    let req_id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| Uuid::new_v4().to_string(), ToOwned::to_owned);
    let method = request.method().to_string();
    let path = request.uri().path_and_query().map_or_else(
        || request.uri().path().to_string(),
        |v| v.as_str().to_string(),
    );
    let request_content_length = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let user_agent = request
        .headers()
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();
    let forwarded_for = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();
    let start = Instant::now();
    request.extensions_mut().insert(RequestId(req_id.clone()));

    let mut response = next.run(request).await;
    let status = response.status().as_u16();
    let elapsed_ms = start.elapsed().as_millis();
    let response_content_length = response
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Ok(header) = req_id.parse() {
        response.headers_mut().insert("x-request-id", header);
    }

    // 5xx = our fault -> error. 4xx = their fault -> warn. rest -> info. so you can wake up
    // somebody for the errors only.
    if status >= 500 {
        tracing::error!(
            target: "piramid::http",
            request_id = req_id.as_str(),
            method = method.as_str(),
            path = path.as_str(),
            status = status,
            elapsed_ms = elapsed_ms as u64,
            request_content_length = request_content_length,
            response_content_length = response_content_length,
            user_agent = user_agent.as_str(),
            forwarded_for = forwarded_for.as_str(),
            "http_request_failed"
        );
    } else if status >= 400 {
        tracing::warn!(
            target: "piramid::http",
            request_id = req_id.as_str(),
            method = method.as_str(),
            path = path.as_str(),
            status = status,
            elapsed_ms = elapsed_ms as u64,
            request_content_length = request_content_length,
            response_content_length = response_content_length,
            user_agent = user_agent.as_str(),
            forwarded_for = forwarded_for.as_str(),
            "http_request_client_error"
        );
    } else {
        tracing::info!(
            target: "piramid::http",
            request_id = req_id.as_str(),
            method = method.as_str(),
            path = path.as_str(),
            status = status,
            elapsed_ms = elapsed_ms as u64,
            request_content_length = request_content_length,
            response_content_length = response_content_length,
            user_agent = user_agent.as_str(),
            forwarded_for = forwarded_for.as_str(),
            "http_request"
        );
    }
    response
}
