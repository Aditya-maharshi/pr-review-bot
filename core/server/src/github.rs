use crate::contracts::DiffFile;
use base64::Engine as _;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum GitHubError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("rate limited (retry after {retry_after_secs:?}s)")]
    RateLimited { retry_after_secs: Option<u64> },
    #[error("auth error: {0}")]
    Auth(String),
    #[error("transport error: {0}")]
    Transport(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestMeta {
    pub repo: String,
    pub pr_number: u32,
    pub title: String,
    pub body: String,
    pub head_sha: String,
    pub base_sha: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingReview {
    pub id: u64,
    pub commit_id: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InlineComment {
    pub path: String,
    pub line: u32,
    pub side: &'static str,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSubmission {
    pub commit_id: String,
    pub body: String,
    pub comments: Vec<InlineComment>,
}

pub trait GitHubClient: Send + Sync {
    fn list_open_prs<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PullRequestMeta>, GitHubError>>;

    fn get_pr_meta<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<PullRequestMeta, GitHubError>>;

    fn get_pr_files<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<DiffFile>, GitHubError>>;

    fn get_file_content<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        path: &'a str,
        ref_sha: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, GitHubError>>;

    fn list_pr_reviews<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<ExistingReview>, GitHubError>>;

    fn post_comment_review<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
        review: ReviewSubmission,
    ) -> BoxFuture<'a, Result<u64, GitHubError>>;
}

#[derive(Debug, Serialize)]
struct AppJwtClaims {
    iat: u64,
    exp: u64,
    iss: String,
}

/// Real GitHub App client. Mints short-lived installation tokens on demand;
/// never stores or logs private keys or installation tokens.
pub struct RealGitHubClient {
    http: reqwest::Client,
    api_base: String,
    app_id: String,
    encoding_key: EncodingKey,
}

impl RealGitHubClient {
    pub fn new(
        app_id: String,
        private_key_pem: &[u8],
        api_base: Option<String>,
        timeout_secs: u64,
    ) -> Result<Self, GitHubError> {
        let encoding_key = EncodingKey::from_rsa_pem(private_key_pem)
            .map_err(|e| GitHubError::Auth(format!("invalid RSA PEM key: {e}")))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .user_agent("pr-review-bot/0.1")
            .build()
            .map_err(|e| GitHubError::Transport(e.to_string()))?;
        Ok(Self {
            http,
            api_base: api_base
                .unwrap_or_else(|| "https://api.github.com".to_string())
                .trim_end_matches('/')
                .to_string(),
            app_id,
            encoding_key,
        })
    }

    fn mint_app_jwt(&self) -> Result<String, GitHubError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| GitHubError::Auth(e.to_string()))?
            .as_secs();
        let claims = AppJwtClaims {
            iat: now.saturating_sub(60),
            exp: now + 540,
            iss: self.app_id.clone(),
        };
        encode(&Header::new(Algorithm::RS256), &claims, &self.encoding_key)
            .map_err(|e| GitHubError::Auth(e.to_string()))
    }

    async fn mint_installation_token(&self, installation_id: i64) -> Result<String, GitHubError> {
        let jwt = self.mint_app_jwt()?;
        let url = format!(
            "{}/app/installations/{}/access_tokens",
            self.api_base, installation_id
        );
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&jwt)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .map_err(|e| GitHubError::Transport(e.to_string()))?;

        check_rate_limit(&resp)?;
        if !resp.status().is_success() {
            return Err(GitHubError::Auth(format!(
                "installation token mint failed with HTTP {}",
                resp.status().as_u16()
            )));
        }

        #[derive(Deserialize)]
        struct TokenResp {
            token: String,
        }
        let body: TokenResp = resp
            .json()
            .await
            .map_err(|e| GitHubError::Transport(e.to_string()))?;
        Ok(body.token)
    }
}

fn check_rate_limit(resp: &reqwest::Response) -> Result<(), GitHubError> {
    if resp.status().as_u16() == 403 || resp.status().as_u16() == 429 {
        let remaining = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        if remaining == Some(0) || resp.status().as_u16() == 429 || retry_after.is_some() {
            return Err(GitHubError::RateLimited {
                retry_after_secs: retry_after,
            });
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct GhPrRef {
    sha: String,
}

#[derive(Deserialize)]
struct GhPrPayload {
    number: u32,
    title: Option<String>,
    body: Option<String>,
    draft: Option<bool>,
    head: GhPrRef,
    base: GhPrRef,
}

impl GhPrPayload {
    fn into_meta(self, repo: &str) -> PullRequestMeta {
        PullRequestMeta {
            repo: repo.to_string(),
            pr_number: self.number,
            title: self.title.unwrap_or_default(),
            body: self.body.unwrap_or_default(),
            head_sha: self.head.sha,
            base_sha: self.base.sha,
            draft: self.draft.unwrap_or(false),
        }
    }
}

impl GitHubClient for RealGitHubClient {
    fn list_open_prs<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PullRequestMeta>, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let url = format!("{}/repos/{}/pulls?state=open&per_page=100", self.api_base, repo);
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            check_rate_limit(&resp)?;
            if !resp.status().is_success() {
                return Err(GitHubError::Transport(format!(
                    "list_open_prs HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let items: Vec<GhPrPayload> = resp
                .json()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            Ok(items.into_iter().map(|p| p.into_meta(repo)).collect())
        })
    }

    fn get_pr_meta<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<PullRequestMeta, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let url = format!("{}/repos/{}/pulls/{}", self.api_base, repo, pr_number);
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            check_rate_limit(&resp)?;
            if resp.status().as_u16() == 404 {
                return Err(GitHubError::NotFound(format!("{repo}#{pr_number}")));
            }
            if !resp.status().is_success() {
                return Err(GitHubError::Transport(format!(
                    "get_pr_meta HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let item: GhPrPayload = resp
                .json()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            Ok(item.into_meta(repo))
        })
    }

    fn get_pr_files<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<DiffFile>, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let mut all_files = Vec::new();
            let mut page = 1u32;

            #[derive(Deserialize)]
            struct GhFile {
                filename: String,
                status: Option<String>,
                patch: Option<String>,
            }

            loop {
                let url = format!(
                    "{}/repos/{}/pulls/{}/files?per_page=100&page={}",
                    self.api_base, repo, pr_number, page
                );
                let resp = self
                    .http
                    .get(&url)
                    .bearer_auth(&token)
                    .header("Accept", "application/vnd.github+json")
                    .header("X-GitHub-Api-Version", "2022-11-28")
                    .send()
                    .await
                    .map_err(|e| GitHubError::Transport(e.to_string()))?;
                check_rate_limit(&resp)?;
                if !resp.status().is_success() {
                    return Err(GitHubError::Transport(format!(
                        "get_pr_files HTTP {}",
                        resp.status().as_u16()
                    )));
                }
                let batch: Vec<GhFile> = resp
                    .json()
                    .await
                    .map_err(|e| GitHubError::Transport(e.to_string()))?;
                let count = batch.len();
                for f in batch {
                    all_files.push(DiffFile {
                        path: f.filename,
                        status: f.status.unwrap_or_else(|| "modified".to_string()),
                        patch: f.patch.unwrap_or_default(),
                        new_content: None,
                    });
                }
                if count < 100 || page >= 10 {
                    break;
                }
                page += 1;
            }
            Ok(all_files)
        })
    }

    fn get_file_content<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        path: &'a str,
        ref_sha: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let url = format!(
                "{}/repos/{}/contents/{}?ref={}",
                self.api_base, repo, path, ref_sha
            );
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            check_rate_limit(&resp)?;
            if resp.status().as_u16() == 404 {
                return Ok(None);
            }
            if !resp.status().is_success() {
                return Err(GitHubError::Transport(format!(
                    "get_file_content HTTP {}",
                    resp.status().as_u16()
                )));
            }

            #[derive(Deserialize)]
            struct GhContent {
                content: Option<String>,
                encoding: Option<String>,
            }
            let payload: GhContent = resp
                .json()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            if payload.encoding.as_deref() == Some("base64") {
                if let Some(encoded) = payload.content {
                    let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(cleaned)
                        .map_err(|e| GitHubError::Transport(e.to_string()))?;
                    return Ok(Some(String::from_utf8_lossy(&bytes).to_string()));
                }
            }
            Ok(None)
        })
    }

    fn list_pr_reviews<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<ExistingReview>, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let url = format!(
                "{}/repos/{}/pulls/{}/reviews?per_page=100",
                self.api_base, repo, pr_number
            );
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            check_rate_limit(&resp)?;
            if !resp.status().is_success() {
                return Err(GitHubError::Transport(format!(
                    "list_pr_reviews HTTP {}",
                    resp.status().as_u16()
                )));
            }

            #[derive(Deserialize)]
            struct GhReview {
                id: u64,
                commit_id: Option<String>,
                body: Option<String>,
            }
            let items: Vec<GhReview> = resp
                .json()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            Ok(items
                .into_iter()
                .map(|r| ExistingReview {
                    id: r.id,
                    commit_id: r.commit_id,
                    body: r.body.unwrap_or_default(),
                })
                .collect())
        })
    }

    fn post_comment_review<'a>(
        &'a self,
        installation_id: i64,
        repo: &'a str,
        pr_number: u32,
        review: ReviewSubmission,
    ) -> BoxFuture<'a, Result<u64, GitHubError>> {
        Box::pin(async move {
            let token = self.mint_installation_token(installation_id).await?;
            let url = format!(
                "{}/repos/{}/pulls/{}/reviews",
                self.api_base, repo, pr_number
            );

            // Invariant 4: always COMMENT; never APPROVE or REQUEST_CHANGES.
            #[derive(Serialize)]
            struct PostBody {
                commit_id: String,
                body: String,
                event: &'static str,
                comments: Vec<InlineComment>,
            }

            let payload = PostBody {
                commit_id: review.commit_id,
                body: review.body,
                event: "COMMENT",
                comments: review.comments,
            };

            let resp = self
                .http
                .post(&url)
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .json(&payload)
                .send()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            check_rate_limit(&resp)?;
            if !resp.status().is_success() {
                return Err(GitHubError::Transport(format!(
                    "post_comment_review HTTP {}",
                    resp.status().as_u16()
                )));
            }

            #[derive(Deserialize)]
            struct CreatedReview {
                id: u64,
            }
            let created: CreatedReview = resp
                .json()
                .await
                .map_err(|e| GitHubError::Transport(e.to_string()))?;
            Ok(created.id)
        })
    }
}

type PrKey = (String, u32);
type PrRecord = (PullRequestMeta, Vec<DiffFile>);
type FileKey = (String, String, String);
type PostedReview = (String, u32, ReviewSubmission);

#[derive(Debug, Default, Clone)]
pub struct FakeGitHubClient {
    prs: Arc<Mutex<HashMap<PrKey, PrRecord>>>,
    files: Arc<Mutex<HashMap<FileKey, String>>>,
    reviews: Arc<Mutex<HashMap<PrKey, Vec<ExistingReview>>>>,
    posted: Arc<Mutex<Vec<PostedReview>>>,
}

impl FakeGitHubClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_pr(&self, meta: PullRequestMeta, files: Vec<DiffFile>) {
        if let Ok(mut guard) = self.prs.lock() {
            guard.insert((meta.repo.clone(), meta.pr_number), (meta, files));
        }
    }

    pub fn insert_file(&self, repo: &str, path: &str, ref_sha: &str, content: &str) {
        if let Ok(mut guard) = self.files.lock() {
            guard.insert(
                (repo.to_string(), path.to_string(), ref_sha.to_string()),
                content.to_string(),
            );
        }
    }

    pub fn insert_existing_review(&self, repo: &str, pr_number: u32, review: ExistingReview) {
        if let Ok(mut guard) = self.reviews.lock() {
            guard
                .entry((repo.to_string(), pr_number))
                .or_default()
                .push(review);
        }
    }

    pub fn posted_reviews(&self) -> Vec<PostedReview> {
        self.posted
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

impl GitHubClient for FakeGitHubClient {
    fn list_open_prs<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PullRequestMeta>, GitHubError>> {
        let repo_owned = repo.to_string();
        Box::pin(async move {
            let guard = self
                .prs
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            Ok(guard
                .values()
                .filter(|(m, _)| m.repo == repo_owned)
                .map(|(m, _)| m.clone())
                .collect())
        })
    }

    fn get_pr_meta<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<PullRequestMeta, GitHubError>> {
        let key = (repo.to_string(), pr_number);
        Box::pin(async move {
            let guard = self
                .prs
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            guard
                .get(&key)
                .map(|(meta, _)| meta.clone())
                .ok_or_else(|| GitHubError::NotFound(format!("{}#{}", key.0, key.1)))
        })
    }

    fn get_pr_files<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<DiffFile>, GitHubError>> {
        let key = (repo.to_string(), pr_number);
        Box::pin(async move {
            let guard = self
                .prs
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            guard
                .get(&key)
                .map(|(_, files)| files.clone())
                .ok_or_else(|| GitHubError::NotFound(format!("{}#{}", key.0, key.1)))
        })
    }

    fn get_file_content<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
        path: &'a str,
        ref_sha: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, GitHubError>> {
        let key = (repo.to_string(), path.to_string(), ref_sha.to_string());
        Box::pin(async move {
            let guard = self
                .files
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            Ok(guard.get(&key).cloned())
        })
    }

    fn list_pr_reviews<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<ExistingReview>, GitHubError>> {
        let key = (repo.to_string(), pr_number);
        Box::pin(async move {
            let guard = self
                .reviews
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            Ok(guard.get(&key).cloned().unwrap_or_default())
        })
    }

    fn post_comment_review<'a>(
        &'a self,
        _installation_id: i64,
        repo: &'a str,
        pr_number: u32,
        review: ReviewSubmission,
    ) -> BoxFuture<'a, Result<u64, GitHubError>> {
        let repo_owned = repo.to_string();
        Box::pin(async move {
            let mut posted_guard = self
                .posted
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            let id = (posted_guard.len() as u64) + 1;
            posted_guard.push((repo_owned.clone(), pr_number, review.clone()));
            drop(posted_guard);

            let mut reviews_guard = self
                .reviews
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            reviews_guard
                .entry((repo_owned, pr_number))
                .or_default()
                .push(ExistingReview {
                    id,
                    commit_id: Some(review.commit_id),
                    body: review.body,
                });
            Ok(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fake_github_client_fetches_and_posts() {
        let client = FakeGitHubClient::new();
        client.insert_pr(
            PullRequestMeta {
                repo: "acme/app".to_string(),
                pr_number: 42,
                title: "Add timeout".to_string(),
                body: String::new(),
                head_sha: "head123".to_string(),
                base_sha: "base000".to_string(),
                draft: false,
            },
            vec![DiffFile {
                path: "src/net.rs".to_string(),
                status: "modified".to_string(),
                patch: "@@ -1 +1 @@\n-old\n+new".to_string(),
                new_content: Some("new".to_string()),
            }],
        );

        let meta = client.get_pr_meta(1, "acme/app", 42).await.unwrap();
        assert_eq!(meta.head_sha, "head123");

        let files = client.get_pr_files(1, "acme/app", 42).await.unwrap();
        assert_eq!(files.len(), 1);

        let review_id = client
            .post_comment_review(
                1,
                "acme/app",
                42,
                ReviewSubmission {
                    commit_id: "head123".to_string(),
                    body: "<!-- prr:job-1 -->".to_string(),
                    comments: vec![],
                },
            )
            .await
            .unwrap();
        assert_eq!(review_id, 1);
        assert_eq!(client.posted_reviews().len(), 1);
        assert_eq!(client.list_pr_reviews(1, "acme/app", 42).await.unwrap().len(), 1);
    }
}
