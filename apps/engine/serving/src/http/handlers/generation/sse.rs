//! Answering with server-sent events.

use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::stream::Stream;

/// One server-sent event, or the serialization error that ends the stream.
pub(super) type SseItem = Result<Event, axum::Error>;

/// Streams events to the client, with a comment line now and then to keep the connection open.
pub(super) fn sse_response(events: impl Stream<Item = SseItem> + Send + 'static) -> Response {
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}
