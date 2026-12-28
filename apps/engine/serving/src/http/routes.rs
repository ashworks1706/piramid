//! The route table and the middleware stack of the server.

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::header::{HeaderName, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS};
use axum::http::HeaderValue;
use axum::routing::{get, post};
use axum::{middleware, Router};
use tower_http::cors::{Any, CorsLayer};
use tower_http::set_header::SetResponseHeaderLayer;

use super::auth::require_api_key;
use super::handlers;
use super::rate_limit::RateLimit;
use super::request_id::assign_request_id;
use crate::state::SharedState;

// 100 MB. sounds like a lot, but 10000 vectors with 768 numbers written as json text are already
// in that area.
/// Largest request body the server reads, in bytes.
const MAX_BODY_BYTES: usize = 100 * 1024 * 1024;

// layers are like an onion, and the last one added is on the outside, so its the first one a
// request meets. thats why the request id comes so late here: also a request that gets rejected
// by the rate limit should have an id.
/// Builds the router: /api, the Prometheus endpoint, the OpenAI-compatible /v1 routes, middleware.
pub fn create_router(state: SharedState, rate_limit: Option<&RateLimit>) -> Router {
    let mut protected = Router::new()
        .nest("/api", api_routes())
        .route("/metrics", get(handlers::prometheus_metrics))
        // OpenAI-compatible clients take a base URL ending in /v1.
        .nest("/v1", openai_routes());
    if let Some(api_key) = state.http_config().auth.api_key.clone() {
        protected = protected.route_layer(middleware::from_fn_with_state(
            Arc::new(api_key),
            require_api_key,
        ));
    }

    // health checks have no key. a load balancer only wants to know "are you alive?"
    // Routes added after the authentication layer are served without a key.
    let mut router = protected
        .route("/api/health", get(handlers::health))
        .route("/api/readyz", get(handlers::readyz))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(allow_any_origin());
    if let Some(rate_limit) = rate_limit {
        router = router.layer(rate_limit.layer());
    }
    router
        .layer(middleware::from_fn(assign_request_id))
        .layer(default_header(
            HeaderName::from_static("x-api-version"),
            "v1",
        ))
        .layer(default_header(X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(default_header(X_FRAME_OPTIONS, "DENY"))
        .with_state(state)
}

/// Every API route except liveness and readiness.
fn api_routes() -> Router<SharedState> {
    Router::new()
        .merge(server_routes())
        .merge(collection_routes())
        .merge(vector_routes())
        .merge(search_routes())
        .merge(generation_routes())
}

fn server_routes() -> Router<SharedState> {
    Router::new()
        .route("/version", get(handlers::version))
        .route("/metrics", get(handlers::metrics))
        .route("/health/embeddings", get(handlers::health_embeddings))
        .route("/config", get(handlers::config_status))
        .route("/config/reload", post(handlers::reload_config))
}

fn collection_routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/collections",
            get(handlers::list_collections).post(handlers::create_collection),
        )
        .route(
            "/collections/{collection}",
            get(handlers::get_collection).delete(handlers::delete_collection),
        )
        .route(
            "/collections/{collection}/count",
            get(handlers::collection_count),
        )
        .route(
            "/collections/{collection}/compact",
            post(handlers::compact_collection),
        )
        .route("/collections/{collection}/index", get(handlers::index_info))
        .route(
            "/collections/{collection}/index/train",
            post(handlers::train_index),
        )
}

fn vector_routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/collections/{collection}/vectors",
            get(handlers::list_vectors)
                .post(handlers::insert_vector)
                .delete(handlers::delete_vectors),
        )
        .route(
            "/collections/{collection}/vectors/{id}",
            get(handlers::get_vector).delete(handlers::delete_vector),
        )
        .route(
            "/collections/{collection}/upsert",
            post(handlers::upsert_vector),
        )
        .route(
            "/collections/{collection}/embed",
            post(handlers::embed_text),
        )
}

fn search_routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/collections/{collection}/search",
            post(handlers::search_vectors),
        )
        .route(
            "/collections/{collection}/search/range",
            post(handlers::range_search_vectors),
        )
        .route(
            "/collections/{collection}/search/text",
            post(handlers::search_by_text),
        )
}

fn generation_routes() -> Router<SharedState> {
    Router::new()
        .route("/model", get(handlers::model))
        .route("/generate", post(handlers::generate))
}

fn openai_routes() -> Router<SharedState> {
    Router::new()
        .route("/models", get(handlers::openai_models))
        .route("/chat/completions", post(handlers::openai_chat_completions))
}

fn allow_any_origin() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
}

/// A header every response gets, unless the handler already set it.
fn default_header(name: HeaderName, value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value))
}
