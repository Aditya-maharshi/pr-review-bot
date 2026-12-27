use crate::contracts::{EmbedRequest, EmbedResponse};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const MAX_EMBED_BATCH: usize = 64;

#[derive(Debug, Error)]
pub enum EmbedError {
    #[error("embed transport error: {0}")]
    Transport(String),
    #[error("embed returned HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
}

pub trait EmbedClient: Send + Sync {
    fn embed_batch<'a>(
        &'a self,
        texts: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<Vec<f32>>, EmbedError>>;
}

/// Embed any number of texts by automatically chunking into batches of at most 64.
pub async fn embed_all(
    client: &dyn EmbedClient,
    texts: &[String],
) -> Result<Vec<Vec<f32>>, EmbedError> {
    let mut out = Vec::with_capacity(texts.len());
    for chunk in texts.chunks(MAX_EMBED_BATCH) {
        let vecs = client.embed_batch(chunk).await?;
        out.extend(vecs);
    }
    Ok(out)
}

pub struct HttpEmbedClient {
    http: reqwest::Client,
    base_url: String,
    secret: String,
}

impl HttpEmbedClient {
    pub fn new(base_url: String, secret: String, timeout_secs: u64) -> Result<Self, EmbedError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(|e| EmbedError::Transport(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            secret,
        })
    }
}

impl EmbedClient for HttpEmbedClient {
    fn embed_batch<'a>(
        &'a self,
        texts: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<Vec<f32>>, EmbedError>> {
        let url = format!("{}/v1/embed", self.base_url);
        let req_body = EmbedRequest {
            texts: texts.to_vec(),
        };
        Box::pin(async move {
            let mut req = self.http.post(&url).json(&req_body);
            if !self.secret.is_empty() {
                req = req.header("X-Analyzer-Secret", &self.secret);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| EmbedError::Transport(e.to_string()))?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(EmbedError::HttpStatus {
                    status: status.as_u16(),
                    body,
                });
            }
            let parsed: EmbedResponse = resp
                .json()
                .await
                .map_err(|e| EmbedError::Transport(e.to_string()))?;
            Ok(parsed.vectors)
        })
    }
}

/// Deterministic local embedder for tests and offline `snapshot --fake-embed`.
#[derive(Debug, Clone)]
pub struct FakeEmbedClient {
    dimension: usize,
}

impl FakeEmbedClient {
    pub fn new(dimension: usize) -> Self {
        Self { dimension }
    }

    fn vector_for(&self, text: &str) -> Vec<f32> {
        let mut values = Vec::with_capacity(self.dimension);
        let mut counter: u32 = 0;
        while values.len() < self.dimension {
            let mut hasher = Sha256::new();
            hasher.update(text.as_bytes());
            hasher.update(counter.to_be_bytes());
            let digest = hasher.finalize();
            for &chunk in digest.as_chunks::<4>().0 {
                if values.len() >= self.dimension {
                    break;
                }
                let raw = u32::from_be_bytes(chunk);
                values.push((raw as f32 / u32::MAX as f32) * 2.0 - 1.0);
            }
            counter += 1;
        }
        let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 0.0 {
            for v in &mut values {
                *v /= norm;
            }
        }
        values
    }
}

impl Default for FakeEmbedClient {
    fn default() -> Self {
        Self::new(64)
    }
}

impl EmbedClient for FakeEmbedClient {
    fn embed_batch<'a>(
        &'a self,
        texts: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<Vec<f32>>, EmbedError>> {
        let vecs: Vec<Vec<f32>> = texts.iter().map(|t| self.vector_for(t)).collect();
        Box::pin(async move { Ok(vecs) })
    }
}
