use crate::contracts::{ReviewInput, ReviewOutput};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum AnalyzerError {
    #[error("analyzer transport error: {0}")]
    Transport(String),
    #[error("analyzer returned HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
}

pub trait AnalyzerClient: Send + Sync {
    fn review<'a>(
        &'a self,
        input: &'a ReviewInput,
    ) -> BoxFuture<'a, Result<ReviewOutput, AnalyzerError>>;
}

pub struct HttpAnalyzerClient {
    http: reqwest::Client,
    base_url: String,
    secret: String,
}

impl HttpAnalyzerClient {
    pub fn new(base_url: String, secret: String, timeout_secs: u64) -> Result<Self, AnalyzerError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(|e| AnalyzerError::Transport(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            secret,
        })
    }
}

impl AnalyzerClient for HttpAnalyzerClient {
    fn review<'a>(
        &'a self,
        input: &'a ReviewInput,
    ) -> BoxFuture<'a, Result<ReviewOutput, AnalyzerError>> {
        let url = format!("{}/v1/review", self.base_url);
        Box::pin(async move {
            let mut req = self.http.post(&url).json(input);
            if !self.secret.is_empty() {
                req = req.header("X-Analyzer-Secret", &self.secret);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| AnalyzerError::Transport(e.to_string()))?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(AnalyzerError::HttpStatus {
                    status: status.as_u16(),
                    body,
                });
            }
            resp.json::<ReviewOutput>()
                .await
                .map_err(|e| AnalyzerError::Transport(e.to_string()))
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct FakeAnalyzerClient {
    responses: Arc<Mutex<Vec<Result<ReviewOutput, String>>>>,
    calls: Arc<Mutex<Vec<ReviewInput>>>,
}

impl FakeAnalyzerClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_ok(&self, output: ReviewOutput) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.push(Ok(output));
        }
    }

    pub fn push_err(&self, msg: impl Into<String>) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.push(Err(msg.into()));
        }
    }

    pub fn recorded_calls(&self) -> Vec<ReviewInput> {
        self.calls
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl AnalyzerClient for FakeAnalyzerClient {
    fn review<'a>(
        &'a self,
        input: &'a ReviewInput,
    ) -> BoxFuture<'a, Result<ReviewOutput, AnalyzerError>> {
        let input_clone = input.clone();
        Box::pin(async move {
            if let Ok(mut calls) = self.calls.lock() {
                calls.push(input_clone);
            }
            let next = self
                .responses
                .lock()
                .map_err(|_| AnalyzerError::Transport("mutex poisoned".to_string()))?
                .pop();
            match next {
                Some(Ok(out)) => Ok(out),
                Some(Err(msg)) => Err(AnalyzerError::Transport(msg)),
                None => Ok(ReviewOutput {
                    findings: vec![],
                    skipped_files: vec![],
                    usage: Default::default(),
                    prompt_hashes: Default::default(),
                }),
            }
        })
    }
}
