//! Periodic probes of the server and the website.

// knock on the door every few seconds. two questions: "are you alive?" and "can you work?"

use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;

use crate::console::client::root_cause;
use crate::console::settings::Settings;
use crate::console::types::{Event, Health, Probe};

/// How long to wait for a target to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Readiness opens every collection on disk and can be slow on a large data directory.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// How much of the body of an unhealthy answer is kept.
const BODY_CHARS: usize = 120;

/// What to probe and how often.
#[derive(Debug, Clone)]
pub struct Targets {
    live: String,
    ready: String,
    web: String,
    interval: Duration,
}

impl Targets {
    /// Targets from settings.
    pub fn from_settings(settings: &Settings) -> Self {
        let base_url = settings.base_url.trim_end_matches('/');
        Self {
            live: format!("{base_url}/api/health"),
            ready: format!("{base_url}/api/readyz"),
            web: settings.web_url.clone(),
            interval: settings.refresh,
        }
    }
}

/// Probes forever on the configured interval, sending each result to the UI.
pub async fn poll(targets: Targets, probe_web: bool, event_sender: UnboundedSender<Event>) {
    let http = match reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .build()
    {
        Ok(http) => http,
        Err(error) => {
            let _ = event_sender.send(Event::ProbesStopped(format!(
                "health probes are off: http client: {}",
                root_cause(&error)
            )));
            return;
        }
    };
    loop {
        let (live, ready) = tokio::join!(probe(&http, &targets.live), probe(&http, &targets.ready));
        let web = if probe_web {
            probe(&http, &targets.web).await
        } else {
            Probe::Unknown
        };
        let health = Box::new(Health { live, ready, web });
        // nobody listens anymore? then the console is closed and we can stop knocking.
        if event_sender.send(Event::Health(health)).is_err() {
            return;
        }
        tokio::time::sleep(targets.interval).await;
    }
}

async fn probe(http: &reqwest::Client, url: &str) -> Probe {
    let response = match http.get(url).send().await {
        Ok(response) => response,
        Err(error) => return Probe::Down(root_cause(&error)),
    };
    let status = response.status();
    if status.is_success() {
        return Probe::Up;
    }
    let detail = match response.text().await {
        Ok(body) => body.chars().take(BODY_CHARS).collect(),
        Err(error) => format!("body unreadable: {}", root_cause(&error)),
    };
    Probe::Degraded(format!("{status}: {detail}"))
}
