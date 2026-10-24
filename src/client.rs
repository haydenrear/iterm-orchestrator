//! The `iterm-orchestrator` CLI side: thin HTTP client for the daemon.

use anyhow::{anyhow, Context, Result};
use serde::de::DeserializeOwned;

use crate::config::Config;

pub struct Client {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Client {
    pub fn new(cfg: &Config) -> Self {
        Self {
            base: cfg.base_url(),
            token: cfg.server.token.clone(),
            http: reqwest::Client::new(),
        }
    }

    async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
        if resp.status().is_success() {
            Ok(resp)
        } else {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            Err(anyhow!("daemon returned {status}: {text}"))
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(format!("{}{}", self.base, path))
            .header("x-iterm-orchestrator-token", &self.token)
            .send()
            .await
            .with_context(|| {
                format!(
                    "is the daemon running? (iterm-orchestrator daemon, or iterm-orchestrator install --load) — {}",
                    self.base
                )
            })?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base, path))
            .header("x-iterm-orchestrator-token", &self.token)
            .json(body)
            .send()
            .await
            .with_context(|| {
                format!(
                    "is the daemon running? (iterm-orchestrator daemon, or iterm-orchestrator install --load) — {}",
                    self.base
                )
            })?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .delete(format!("{}{}", self.base, path))
            .header("x-iterm-orchestrator-token", &self.token)
            .send()
            .await?;
        Ok(Self::check(resp).await?.json().await?)
    }
}
