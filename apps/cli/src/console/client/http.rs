//! Requests to the watched server.

use std::time::Duration;

use piramid_core::config::{ApiKey, API_KEY_ENV};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{ClientError, Compacted, Snapshot, Version};

/// The path of the resolved configuration.
const CONFIG_PATH: &str = "/api/config";

/// How long to wait for the server to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How much of an error body is shown.
const SUMMARY_CHARS: usize = 140;

/// An HTTP client bound to one server.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: String,
    has_key: bool,
}

impl Client {
    /// A client for base_url, with a request timeout and an optional bearer key.
    pub fn new(
        base_url: &str,
        timeout: Duration,
        key: Option<ApiKey>,
    ) -> Result<Self, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(key) = &key {
            headers.insert(AUTHORIZATION, bearer_header(key)?);
        }
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .default_headers(headers)
            .build()
            .map_err(|error| ClientError::Build(error.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            has_key: key.is_some(),
        })
    }

    /// Build identity, read once.
    pub async fn version(&self) -> Result<Version, ClientError> {
        self.get("/api/version").await
    }

    /// One refresh. Metrics, readiness and the collection list are requested concurrently.
    pub async fn snapshot(&self) -> Result<Snapshot, ClientError> {
        // all three at the same time. one after the other would mean waiting three times.
        let (metrics, ready, list) = tokio::join!(
            self.get("/api/metrics"),
            self.get("/api/readyz"),
            self.get("/api/collections")
        );
        Ok(Snapshot {
            metrics: metrics?,
            ready: ready?,
            list: list?,
        })
    }

    /// The configuration the server resolved, rendered as YAML from the app_config key.
    pub async fn config(&self) -> Result<String, ClientError> {
        let response: Value = self.get(CONFIG_PATH).await?;
        render_config(&response)
    }

    /// Compacts a collection, reclaiming space held by deleted records.
    pub async fn compact(&self, collection_name: &str) -> Result<Compacted, ClientError> {
        self.post_empty(&format!("/api/collections/{collection_name}/compact"))
            .await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let request = self.http.get(self.url(path));
        self.send(path, request).await
    }

    async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let request = self.http.post(self.url(path)).json(&serde_json::json!({}));
        self.send(path, request).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    // every request ends up here, so every one of them reports its errors the same way.
    async fn send<T: DeserializeOwned>(
        &self,
        path: &str,
        request: RequestBuilder,
    ) -> Result<T, ClientError> {
        let unreachable =
            |error: reqwest::Error| ClientError::Unreachable(path.to_owned(), root_cause(&error));
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(self.unauthorized_error(path));
        }
        let body = response.text().await.map_err(unreachable)?;
        if !status.is_success() {
            return Err(ClientError::Status(
                path.to_owned(),
                status.as_u16(),
                summarize(&body),
            ));
        }
        parse(path, &body)
    }

    fn unauthorized_error(&self, path: &str) -> ClientError {
        let reason = if self.has_key {
            format!("the server rejected the key in {API_KEY_ENV}")
        } else {
            format!("the server requires an API key; set {API_KEY_ENV}")
        };
        ClientError::Unauthorized {
            path: path.to_owned(),
            reason,
        }
    }
}

fn bearer_header(key: &ApiKey) -> Result<HeaderValue, ClientError> {
    let mut value = HeaderValue::from_str(&format!("Bearer {}", key.expose()))
        .map_err(|_| ClientError::Build(format!("{API_KEY_ENV} is not a valid header value")))?;
    // so the key doesnt show up when somebody prints the headers.
    value.set_sensitive(true);
    Ok(value)
}

/// Decodes the body path answered with into the shape T.
pub fn parse<T: DeserializeOwned>(path: &str, body: &str) -> Result<T, ClientError> {
    serde_json::from_str(body)
        .map_err(|error| ClientError::Decode(path.to_owned(), error.to_string()))
}

/// The configuration under the app_config key of a config response, rendered as YAML.
pub fn render_config(response: &Value) -> Result<String, ClientError> {
    let config = response.get("app_config").ok_or_else(|| {
        ClientError::Decode(
            CONFIG_PATH.to_owned(),
            "the response has no app_config field".to_owned(),
        )
    })?;
    yaml_serde::to_string(config)
        .map_err(|error| ClientError::Decode(CONFIG_PATH.to_owned(), error.to_string()))
}

// errors are wrapped like an onion: "error sending request" -> "client error" -> "connection
// refused". only the last one helps you.
/// The innermost reason a request failed, such as the refused connection or the timeout.
pub fn root_cause(error: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = error;
    while let Some(inner) = source.source() {
        source = inner;
    }
    source.to_string()
}

/// An error body trimmed to something that fits on the status line.
pub fn summarize(body: &str) -> String {
    let text = error_field(body).unwrap_or_else(|| body.trim().to_owned());
    text.chars().take(SUMMARY_CHARS).collect()
}

/// The error text of a JSON error body, if body is one.
fn error_field(body: &str) -> Option<String> {
    let body: Value = serde_json::from_str(body).ok()?;
    let error = body.get("error")?.as_str()?;
    Some(error.to_owned())
}
