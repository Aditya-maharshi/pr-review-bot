use crate::contracts::DiffFile;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum GitHubError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("rate limited")]
    RateLimited,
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
pub struct InlineComment {
    pub path: String,
    pub line: u32,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSubmission {
    pub commit_id: String,
    pub body: String,
    pub comments: Vec<InlineComment>,
}

pub trait GitHubClient: Send + Sync {
    fn get_pr_meta<'a>(
        &'a self,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<PullRequestMeta, GitHubError>>;

    fn get_pr_files<'a>(
        &'a self,
        repo: &'a str,
        pr_number: u32,
    ) -> BoxFuture<'a, Result<Vec<DiffFile>, GitHubError>>;

    fn post_comment_review<'a>(
        &'a self,
        repo: &'a str,
        pr_number: u32,
        review: ReviewSubmission,
    ) -> BoxFuture<'a, Result<u64, GitHubError>>;
}

type PrKey = (String, u32);
type PrRecord = (PullRequestMeta, Vec<DiffFile>);
type PostedReview = (String, u32, ReviewSubmission);

#[derive(Debug, Default, Clone)]
pub struct FakeGitHubClient {
    prs: Arc<Mutex<HashMap<PrKey, PrRecord>>>,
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

    pub fn posted_reviews(&self) -> Vec<(String, u32, ReviewSubmission)> {
        self.posted
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

impl GitHubClient for FakeGitHubClient {
    fn get_pr_meta<'a>(
        &'a self,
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

    fn post_comment_review<'a>(
        &'a self,
        repo: &'a str,
        pr_number: u32,
        review: ReviewSubmission,
    ) -> BoxFuture<'a, Result<u64, GitHubError>> {
        let repo_owned = repo.to_string();
        Box::pin(async move {
            let mut guard = self
                .posted
                .lock()
                .map_err(|_| GitHubError::Transport("mutex poisoned".to_string()))?;
            guard.push((repo_owned, pr_number, review));
            Ok(guard.len() as u64)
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

        let meta = client.get_pr_meta("acme/app", 42).await.unwrap();
        assert_eq!(meta.head_sha, "head123");

        let files = client.get_pr_files("acme/app", 42).await.unwrap();
        assert_eq!(files.len(), 1);

        let review_id = client
            .post_comment_review(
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
    }
}
