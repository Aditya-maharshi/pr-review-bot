use crate::analyzer_client::AnalyzerClient;
use crate::api_types::JobStatus;
use crate::contracts::{ReviewConfig, ReviewInput, Usage};
use crate::embed::EmbedClient;
use crate::github::{GitHubClient, ReviewSubmission};
use crate::index_store::IndexStore;
use crate::posting::{build_validated_comments, format_review_summary_body, job_marker};
use crate::retriever::{build_context, DEFAULT_TOKEN_BUDGET};
use crate::store::{ClaimedJob, EnqueueOutcome, JobCompletion, JobStore, StoredFindingRecord};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct RetrievalDeps {
    pub index_store: Arc<dyn IndexStore>,
    pub embedder: Arc<dyn EmbedClient>,
    pub token_budget: usize,
}

impl RetrievalDeps {
    pub fn new(index_store: Arc<dyn IndexStore>, embedder: Arc<dyn EmbedClient>) -> Self {
        Self {
            index_store,
            embedder,
            token_budget: DEFAULT_TOKEN_BUDGET,
        }
    }
}

#[derive(Debug, Deserialize)]
struct BaseBranchConfig {
    reviewers: Option<Vec<String>>,
    threshold: Option<f32>,
    max_comments: Option<u32>,
}

fn default_review_config() -> ReviewConfig {
    ReviewConfig {
        reviewers: vec!["general".to_string()],
        threshold: 0.5,
        max_comments: 8,
    }
}

/// Invariant 3: Review configuration is read from the base branch only.
async fn load_base_branch_config(
    github: &dyn GitHubClient,
    job: &ClaimedJob,
) -> ReviewConfig {
    let mut cfg = default_review_config();
    let content = match github
        .get_file_content(
            job.installation_id,
            &job.repo_full_name,
            ".pr-review.json",
            &job.base_sha,
        )
        .await
    {
        Ok(Some(text)) => text,
        _ => return cfg,
    };

    if let Ok(parsed) = serde_json::from_str::<BaseBranchConfig>(&content) {
        if let Some(reviewers) = parsed.reviewers {
            if !reviewers.is_empty() {
                cfg.reviewers = reviewers;
            }
        }
        if let Some(threshold) = parsed.threshold {
            cfg.threshold = threshold.clamp(0.0, 1.0);
        }
        if let Some(max_comments) = parsed.max_comments {
            cfg.max_comments = max_comments.min(8);
        }
    }
    cfg
}

/// Startup reconciliation: list open PRs on all installed repos and enqueue any unreviewed head.
pub async fn reconcile_open_prs(
    store: &dyn JobStore,
    github: &dyn GitHubClient,
) -> Result<usize, String> {
    let repos = store.list_repositories().await.map_err(|e| e.to_string())?;
    let mut enqueued = 0usize;

    for repo in repos {
        let prs = match github.list_open_prs(repo.installation_id, &repo.full_name).await {
            Ok(list) => list,
            Err(err) => {
                tracing::warn!(repo = %repo.full_name, error = %err, "reconcile failed for repo");
                continue;
            }
        };
        for pr in prs {
            if pr.draft {
                continue;
            }
            match store
                .enqueue_pr_job(repo.id, pr.pr_number as i32, &pr.head_sha, &pr.base_sha)
                .await
            {
                Ok(EnqueueOutcome::Enqueued(_)) => enqueued += 1,
                Ok(EnqueueOutcome::AlreadyExists) => {}
                Err(err) => {
                    tracing::warn!(
                        repo = %repo.full_name,
                        pr = pr.pr_number,
                        error = %err,
                        "failed to enqueue PR during reconciliation"
                    );
                }
            }
        }
    }

    Ok(enqueued)
}

/// Execute one claimed review job end-to-end with crash-recovery idempotency.
pub async fn process_claimed_job(
    job: &ClaimedJob,
    store: Arc<dyn JobStore>,
    github: Arc<dyn GitHubClient>,
    analyzer: Arc<dyn AnalyzerClient>,
    retrieval: Option<&RetrievalDeps>,
) -> Result<JobStatus, String> {
    let empty_usage = Usage::default();
    let empty_hashes = BTreeMap::new();

    // 1. Fetch current PR meta; check draft or superseded head_sha
    let pr_meta = match github
        .get_pr_meta(job.installation_id, &job.repo_full_name, job.pr_number as u32)
        .await
    {
        Ok(meta) => meta,
        Err(err) => {
            let msg = format!("get_pr_meta failed: {err}");
            let _ = store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Failed,
                    review_id: None,
                    usage: &empty_usage,
                    prompt_hashes: &empty_hashes,
                    findings: &[],
                    error: Some(&msg),
                })
                .await;
            return Ok(JobStatus::Failed);
        }
    };

    if pr_meta.draft {
        store
            .finish_job(JobCompletion {
                job_id: job.id,
                lease_epoch: job.lease_epoch,
                status: JobStatus::Skipped,
                review_id: None,
                usage: &empty_usage,
                prompt_hashes: &empty_hashes,
                findings: &[],
                error: None,
            })
            .await
            .map_err(|e| e.to_string())?;
        return Ok(JobStatus::Skipped);
    }

    if pr_meta.head_sha != job.head_sha {
        store
            .finish_job(JobCompletion {
                job_id: job.id,
                lease_epoch: job.lease_epoch,
                status: JobStatus::Superseded,
                review_id: None,
                usage: &empty_usage,
                prompt_hashes: &empty_hashes,
                findings: &[],
                error: None,
            })
            .await
            .map_err(|e| e.to_string())?;
        return Ok(JobStatus::Superseded);
    }

    // 2. Crash-recovery idempotency (Invariant 5): check if a review was already posted
    let marker = job_marker(job.id);
    if let Ok(existing_reviews) = github
        .list_pr_reviews(job.installation_id, &job.repo_full_name, job.pr_number as u32)
        .await
    {
        if let Some(existing) = existing_reviews.iter().find(|r| {
            r.body.contains(&marker)
                || (r.commit_id.as_deref() == Some(job.head_sha.as_str())
                    && r.body.contains("<!-- prr:"))
        }) {
            store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Posted,
                    review_id: Some(existing.id as i64),
                    usage: &empty_usage,
                    prompt_hashes: &empty_hashes,
                    findings: &[],
                    error: None,
                })
                .await
                .map_err(|e| e.to_string())?;
            return Ok(JobStatus::Posted);
        }
    }

    // 3. Fetch PR diff files and base-branch-only config
    let files = match github
        .get_pr_files(job.installation_id, &job.repo_full_name, job.pr_number as u32)
        .await
    {
        Ok(f) => f,
        Err(err) => {
            let msg = format!("get_pr_files failed: {err}");
            let _ = store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Failed,
                    review_id: None,
                    usage: &empty_usage,
                    prompt_hashes: &empty_hashes,
                    findings: &[],
                    error: Some(&msg),
                })
                .await;
            return Ok(JobStatus::Failed);
        }
    };

    let config = load_base_branch_config(github.as_ref(), job).await;
    let context = if let Some(ret) = retrieval {
        let base_rules = github
            .get_file_content(
                job.installation_id,
                &job.repo_full_name,
                ".pr-review-rules.md",
                &job.base_sha,
            )
            .await
            .ok()
            .flatten();
        let rules_pair = base_rules
            .as_deref()
            .map(|text| (".pr-review-rules.md", text));
        match build_context(
            job.repo_id,
            &files,
            rules_pair,
            ret.index_store.as_ref(),
            ret.embedder.as_ref(),
            ret.token_budget,
        )
        .await
        {
            Ok(snippets) => snippets,
            Err(err) => {
                tracing::warn!(job_id = %job.id, error = %err, "context retrieval failed; proceeding diff-only");
                vec![]
            }
        }
    } else {
        vec![]
    };

    let input = ReviewInput {
        case_or_job_id: job.id.to_string(),
        repo: job.repo_full_name.clone(),
        title: pr_meta.title,
        body: pr_meta.body,
        head_sha: job.head_sha.clone(),
        files: files.clone(),
        context,
        config,
    };

    // 4. Call Python analyzer
    let output = match analyzer.review(&input).await {
        Ok(out) => out,
        Err(err) => {
            let msg = format!("analyzer failed: {err}");
            let _ = store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Failed,
                    review_id: None,
                    usage: &empty_usage,
                    prompt_hashes: &empty_hashes,
                    findings: &[],
                    error: Some(&msg),
                })
                .await;
            return Ok(JobStatus::Failed);
        }
    };

    // 5. Repeat suppression + diff line validation
    let already_posted = store
        .list_posted_fingerprints(job.repo_id, job.pr_number)
        .await
        .map_err(|e| e.to_string())?;
    let (comments, posted_indices) =
        build_validated_comments(&output.findings, &files, &already_posted);

    // 6. Recheck head_sha right before posting (docs/03-review-pipeline.md)
    if let Ok(latest_meta) = github
        .get_pr_meta(job.installation_id, &job.repo_full_name, job.pr_number as u32)
        .await
    {
        if latest_meta.head_sha != job.head_sha {
            let records: Vec<StoredFindingRecord> = output
                .findings
                .into_iter()
                .map(|finding| StoredFindingRecord {
                    finding,
                    posted: false,
                })
                .collect();
            store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Superseded,
                    review_id: None,
                    usage: &output.usage,
                    prompt_hashes: &output.prompt_hashes,
                    findings: &records,
                    error: None,
                })
                .await
                .map_err(|e| e.to_string())?;
            return Ok(JobStatus::Superseded);
        }
    }

    // 7. If zero valid inline comments, store all candidate findings and mark no_findings
    if comments.is_empty() {
        let records: Vec<StoredFindingRecord> = output
            .findings
            .into_iter()
            .map(|finding| StoredFindingRecord {
                finding,
                posted: false,
            })
            .collect();
        store
            .finish_job(JobCompletion {
                job_id: job.id,
                lease_epoch: job.lease_epoch,
                status: JobStatus::NoFindings,
                review_id: None,
                usage: &output.usage,
                prompt_hashes: &output.prompt_hashes,
                findings: &records,
                error: None,
            })
            .await
            .map_err(|e| e.to_string())?;
        return Ok(JobStatus::NoFindings);
    }

    // 8. Post ONE COMMENT review with commit_id and hidden marker
    let submission = ReviewSubmission {
        commit_id: job.head_sha.clone(),
        body: format_review_summary_body(job.id, comments.len()),
        comments,
    };

    let review_id = match github
        .post_comment_review(
            job.installation_id,
            &job.repo_full_name,
            job.pr_number as u32,
            submission,
        )
        .await
    {
        Ok(id) => id as i64,
        Err(err) => {
            let msg = format!("post_comment_review failed: {err}");
            let records: Vec<StoredFindingRecord> = output
                .findings
                .into_iter()
                .map(|finding| StoredFindingRecord {
                    finding,
                    posted: false,
                })
                .collect();
            let _ = store
                .finish_job(JobCompletion {
                    job_id: job.id,
                    lease_epoch: job.lease_epoch,
                    status: JobStatus::Failed,
                    review_id: None,
                    usage: &output.usage,
                    prompt_hashes: &output.prompt_hashes,
                    findings: &records,
                    error: Some(&msg),
                })
                .await;
            return Ok(JobStatus::Failed);
        }
    };

    let records: Vec<StoredFindingRecord> = output
        .findings
        .into_iter()
        .enumerate()
        .map(|(idx, finding)| StoredFindingRecord {
            finding,
            posted: posted_indices.contains(&idx),
        })
        .collect();

    store
        .finish_job(JobCompletion {
            job_id: job.id,
            lease_epoch: job.lease_epoch,
            status: JobStatus::Posted,
            review_id: Some(review_id),
            usage: &output.usage,
            prompt_hashes: &output.prompt_hashes,
            findings: &records,
            error: None,
        })
        .await
        .map_err(|e| e.to_string())?;

    Ok(JobStatus::Posted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer_client::FakeAnalyzerClient;
    use crate::api_types::RepoSummary;
    use crate::contracts::{Category, DiffFile, Finding, Outcome, ReviewOutput, Severity};
    use crate::github::{FakeGitHubClient, PullRequestMeta};
    use crate::store::InMemoryStore;

    fn sample_finding(line: u32, fp: &str) -> Finding {
        Finding {
            reviewer: "general".to_string(),
            category: Category::Bug,
            severity: Severity::High,
            path: "src/lib.rs".to_string(),
            anchor_text: "timeout = 0".to_string(),
            start_line: Some(line),
            end_line: Some(line),
            title: "Zero timeout".to_string(),
            explanation: "Disables wait".to_string(),
            failure_scenario: "Immediate failure".to_string(),
            suggestion: Some("timeout = 30".to_string()),
            verdict: None,
            score: 0.85,
            fingerprint: fp.to_string(),
            outcome: Outcome::Post,
            drop_reason: None,
        }
    }

    #[tokio::test]
    async fn crash_mid_job_after_github_post_never_posts_twice() {
        let store = Arc::new(InMemoryStore::new());
        let github = Arc::new(FakeGitHubClient::new());
        let analyzer = Arc::new(FakeAnalyzerClient::new());

        store
            .upsert_repository(&RepoSummary {
                id: 1,
                installation_id: 99,
                full_name: "acme/app".to_string(),
                default_branch: "main".to_string(),
                indexed_sha: None,
            })
            .await
            .unwrap();

        github.insert_pr(
            PullRequestMeta {
                repo: "acme/app".to_string(),
                pr_number: 7,
                title: "Fix".to_string(),
                body: String::new(),
                head_sha: "head-1".to_string(),
                base_sha: "base-0".to_string(),
                draft: false,
            },
            vec![DiffFile {
                path: "src/lib.rs".to_string(),
                status: "modified".to_string(),
                patch: "@@ -1,2 +1,2 @@\n-timeout = 30\n+timeout = 0".to_string(),
                new_content: None,
            }],
        );
        // Base branch config should be read (max_comments=3), head branch ignored
        github.insert_file("acme/app", ".pr-review.json", "base-0", r#"{"max_comments": 3}"#);
        github.insert_file("acme/app", ".pr-review.json", "head-1", r#"{"max_comments": 1}"#);

        let EnqueueOutcome::Enqueued(job_id) = store
            .enqueue_pr_job(1, 7, "head-1", "base-0")
            .await
            .unwrap()
        else {
            panic!("expected enqueued");
        };

        // Worker 1 claims the job, posts to GitHub, then "crashes" before finish_job!
        let job1 = store.claim_next_job(60).await.unwrap().unwrap();
        assert_eq!(job1.id, job_id);
        github
            .post_comment_review(
                99,
                "acme/app",
                7,
                ReviewSubmission {
                    commit_id: "head-1".to_string(),
                    body: format_review_summary_body(job_id, 1),
                    comments: vec![],
                },
            )
            .await
            .unwrap();
        assert_eq!(github.posted_reviews().len(), 1);

        // Lease expires; Worker 2 reclaims the same job
        store.expire_all_leases();
        let job2 = store.claim_next_job(60).await.unwrap().unwrap();
        assert_eq!(job2.id, job_id);
        assert_eq!(job2.attempts, 2);

        analyzer.push_ok(ReviewOutput {
            findings: vec![sample_finding(1, "fp-1")],
            skipped_files: vec![],
            usage: Usage::default(),
            prompt_hashes: BTreeMap::new(),
        });

        let status = process_claimed_job(&job2, store.clone(), github.clone(), analyzer.clone(), None)
            .await
            .unwrap();
        assert_eq!(status, JobStatus::Posted);
        // CRITICAL GATE: Still only ONE review posted on GitHub!
        assert_eq!(github.posted_reviews().len(), 1);
        assert_eq!(analyzer.recorded_calls().len(), 0);
    }

    #[tokio::test]
    async fn full_worker_lifecycle_posts_valid_diff_line_and_reads_base_config() {
        let store = Arc::new(InMemoryStore::new());
        let github = Arc::new(FakeGitHubClient::new());
        let analyzer = Arc::new(FakeAnalyzerClient::new());

        store
            .upsert_repository(&RepoSummary {
                id: 2,
                installation_id: 55,
                full_name: "acme/web".to_string(),
                default_branch: "main".to_string(),
                indexed_sha: None,
            })
            .await
            .unwrap();

        github.insert_pr(
            PullRequestMeta {
                repo: "acme/web".to_string(),
                pr_number: 12,
                title: "Update".to_string(),
                body: String::new(),
                head_sha: "sha-new".to_string(),
                base_sha: "sha-base".to_string(),
                draft: false,
            },
            vec![DiffFile {
                path: "src/lib.rs".to_string(),
                status: "modified".to_string(),
                patch: "@@ -10,2 +10,2 @@\n-old\n+timeout = 0".to_string(),
                new_content: None,
            }],
        );
        github.insert_file("acme/web", ".pr-review.json", "sha-base", r#"{"max_comments": 4}"#);

        // Startup reconciliation enqueues the open PR
        let count = reconcile_open_prs(store.as_ref(), github.as_ref())
            .await
            .unwrap();
        assert_eq!(count, 1);

        let job = store.claim_next_job(60).await.unwrap().unwrap();
        analyzer.push_ok(ReviewOutput {
            findings: vec![
                sample_finding(10, "fp-valid"),
                sample_finding(999, "fp-bad-line"),
            ],
            skipped_files: vec![],
            usage: Usage {
                input_tokens: 100,
                output_tokens: 50,
                calls: 1,
                failures: vec![],
            },
            prompt_hashes: BTreeMap::new(),
        });

        let index_store = Arc::new(crate::index_store::InMemoryIndexStore::new());
        let embedder = Arc::new(crate::embed::FakeEmbedClient::new(16));
        github.insert_file(
            "acme/web",
            ".pr-review-rules.md",
            "sha-base",
            "Always set non-zero network timeouts.",
        );
        let retrieval = RetrievalDeps::new(index_store, embedder);

        let status = process_claimed_job(
            &job,
            store.clone(),
            github.clone(),
            analyzer.clone(),
            Some(&retrieval),
        )
        .await
        .unwrap();
        assert_eq!(status, JobStatus::Posted);

        // Base-branch config and base-branch rules context were passed to analyzer
        let calls = analyzer.recorded_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].config.max_comments, 4);
        assert_eq!(calls[0].context.len(), 1);
        assert_eq!(calls[0].context[0].path, ".pr-review-rules.md");

        // Only the valid diff line (10) was posted; line 999 was filtered out
        let posted = github.posted_reviews();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].2.comments.len(), 1);
        assert_eq!(posted[0].2.comments[0].line, 10);
        assert!(posted[0].2.body.contains("<!-- prr:"));

        // Both candidate findings stored in DB (Invariant 6)
        let rows = store.jobs_snapshot();
        assert_eq!(rows[0].findings.len(), 2);
        assert!(rows[0].findings[0].posted);
        assert!(!rows[0].findings[1].posted);
    }
}
