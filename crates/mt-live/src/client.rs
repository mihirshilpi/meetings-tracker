//! A small client for the loopback server, used by `meetings-mcp` and the tests. It finds the server through
//! `<support>/live/endpoint.json`, which the app writes while the feed is on.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::cards::{Card, NewCard};
use crate::config::ENDPOINT_FILE;
use crate::{Error, Result};

#[derive(Clone, Debug, Deserialize)]
pub struct Endpoint {
    pub base_url: String,
    pub token: String,
    #[serde(default)]
    pub pid: Option<u32>,
}

impl Endpoint {
    /// Reads `<dir>/endpoint.json`. Missing means the feed is off or the app is not running.
    pub fn discover(dir: &Path) -> Result<Self> {
        let bytes = std::fs::read(dir.join(ENDPOINT_FILE)).map_err(|_| Error::Unavailable)?;
        serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    endpoint: Endpoint,
}

/// Arguments of a transcript read.
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub since: Option<u64>,
    pub since_ms: Option<u64>,
    pub limit: Option<usize>,
    pub wait_ms: Option<u64>,
    pub types: Option<String>,
}

impl Client {
    pub fn new(endpoint: Endpoint) -> Result<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| Error::Http(e.to_string()))?;
        Ok(Self { http, endpoint })
    }

    pub fn discover(dir: &Path) -> Result<Self> {
        Self::new(Endpoint::discover(dir)?)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.endpoint.base_url.trim_end_matches('/'), path)
    }

    async fn finish(res: reqwest::Result<reqwest::Response>) -> Result<Value> {
        let res = res.map_err(|e| {
            if e.is_connect() {
                Error::Unavailable
            } else {
                Error::Http(e.to_string())
            }
        })?;
        let status = res.status();
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let body: Value = res.json().await.map_err(|e| Error::Http(e.to_string()))?;
        if status.is_success() {
            return Ok(body);
        }
        let message = body["error"]["message"]
            .as_str()
            .unwrap_or("request failed")
            .to_owned();
        Err(match status.as_u16() {
            400 => Error::Invalid(message),
            404 => Error::NotFound,
            429 => Error::RateLimited,
            503 => Error::Unavailable,
            _ => Error::Http(format!("{status}: {message}")),
        })
    }

    pub async fn status(&self) -> Result<Value> {
        Self::finish(
            self.http
                .get(self.url("/v1/status"))
                .bearer_auth(&self.endpoint.token)
                .timeout(Duration::from_secs(5))
                .send()
                .await,
        )
        .await
    }

    /// One page of durable events (see `GET /v1/transcript`).
    pub async fn transcript(&self, r: &Read) -> Result<Value> {
        let mut q: Vec<(&str, String)> = Vec::new();
        if let Some(v) = r.since {
            q.push(("since", v.to_string()));
        }
        if let Some(v) = r.since_ms {
            q.push(("since_ms", v.to_string()));
        }
        if let Some(v) = r.limit {
            q.push(("limit", v.to_string()));
        }
        if let Some(v) = r.wait_ms {
            q.push(("wait_ms", v.to_string()));
        }
        if let Some(v) = &r.types {
            q.push(("types", v.clone()));
        }
        Self::finish(
            self.http
                .get(self.url("/v1/transcript"))
                .query(&q)
                .bearer_auth(&self.endpoint.token)
                .timeout(Duration::from_millis(r.wait_ms.unwrap_or(0) + 10_000))
                .send()
                .await,
        )
        .await
    }

    pub async fn post_card(&self, card: &NewCard) -> Result<Card> {
        let v = Self::finish(
            self.http
                .post(self.url("/v1/cards"))
                .bearer_auth(&self.endpoint.token)
                .timeout(Duration::from_secs(5))
                .json(card)
                .send()
                .await,
        )
        .await?;
        serde_json::from_value(v["card"].clone()).map_err(|e| Error::Http(e.to_string()))
    }

    pub async fn dismiss_card(&self, id: &str) -> Result<()> {
        Self::finish(
            self.http
                .delete(self.url(&format!("/v1/cards/{id}")))
                .bearer_auth(&self.endpoint.token)
                .timeout(Duration::from_secs(5))
                .send()
                .await,
        )
        .await
        .map(|_| ())
    }
}
