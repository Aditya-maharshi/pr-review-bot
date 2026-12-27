use crate::api_types::{
    FeedbackVerdict, JobDetail, JobStatus, JobSummary, RepoSummary, StoredFindingView,
};
use crate::contracts::{Finding, Usage};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use thiserror::Error;
use uuid::Uuid;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Db(String),
    #[error("lease lost for job {0}")]
    LeaseLost(Uuid),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Enqueued(Uuid),
    AlreadyExists,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub repo_id: i64,
    pub repo_full_name: String,
    pub installation_id: i64,
    pub pr_number: i32,
    pub head_sha: String,
    pub base_sha: String,
    pub attempts: i32,
    pub lease_epoch: i64,
}

#[derive(Debug, Clone)]
pub struct StoredFindingRecord {
    pub finding: Finding,
    pub posted: bool,
}

#[derive(Debug, Clone)]
pub struct JobCompletion<'a> {
    pub job_id: Uuid,
    pub lease_epoch: i64,
    pub status: JobStatus,
    pub review_id: Option<i64>,
    pub usage: &'a Usage,
    pub prompt_hashes: &'a BTreeMap<String, String>,
    pub findings: &'a [StoredFindingRecord],
    pub error: Option<&'a str>,
}

pub trait JobStore: Send + Sync {
    fn record_delivery<'a>(
        &'a self,
        delivery_id: &'a str,
        event: &'a str,
    ) -> BoxFuture<'a, Result<bool, StoreError>>;

    fn upsert_repository<'a>(
        &'a self,
        repo: &'a RepoSummary,
    ) -> BoxFuture<'a, Result<(), StoreError>>;

    fn delete_repository(&self, repo_id: i64) -> BoxFuture<'_, Result<(), StoreError>>;

    fn list_repositories(&self) -> BoxFuture<'_, Result<Vec<RepoSummary>, StoreError>>;

    fn enqueue_pr_job<'a>(
        &'a self,
        repo_id: i64,
        pr_number: i32,
        head_sha: &'a str,
        base_sha: &'a str,
    ) -> BoxFuture<'a, Result<EnqueueOutcome, StoreError>>;

    fn claim_next_job(&self, lease_secs: i64) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>>;

    fn list_posted_fingerprints(
        &self,
        repo_id: i64,
        pr_number: i32,
    ) -> BoxFuture<'_, Result<HashSet<String>, StoreError>>;

    fn finish_job<'a>(
        &'a self,
        completion: JobCompletion<'a>,
    ) -> BoxFuture<'a, Result<(), StoreError>>;

    fn list_jobs<'a>(
        &'a self,
        repo_filter: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>>;

    fn get_job_detail(&self, job_id: Uuid) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>>;

    fn rerun_failed_job(&self, job_id: Uuid) -> BoxFuture<'_, Result<(), StoreError>>;

    fn record_feedback<'a>(
        &'a self,
        finding_id: Uuid,
        verdict: FeedbackVerdict,
        note: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Uuid, StoreError>>;
}

fn parse_status(raw: &str) -> JobStatus {
    match raw {
        "queued" => JobStatus::Queued,
        "running" => JobStatus::Running,
        "posted" => JobStatus::Posted,
        "no_findings" => JobStatus::NoFindings,
        "superseded" => JobStatus::Superseded,
        "skipped" => JobStatus::Skipped,
        _ => JobStatus::Failed,
    }
}

fn verdict_as_str(v: &FeedbackVerdict) -> &'static str {
    match v {
        FeedbackVerdict::Correct => "correct",
        FeedbackVerdict::Wrong => "wrong",
        FeedbackVerdict::NotUseful => "not_useful",
    }
}

fn status_as_str(status: &JobStatus) -> &'static str {
    match status {
        JobStatus::Queued => "queued",
        JobStatus::Running => "running",
        JobStatus::Posted => "posted",
        JobStatus::NoFindings => "no_findings",
        JobStatus::Superseded => "superseded",
        JobStatus::Skipped => "skipped",
        JobStatus::Failed => "failed",
    }
}

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl JobStore for PostgresStore {
    fn record_delivery<'a>(
        &'a self,
        delivery_id: &'a str,
        event: &'a str,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(async move {
            let res = sqlx::query(
                "INSERT INTO webhook_deliveries (delivery_id, event) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(delivery_id)
            .bind(event)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;
            Ok(res.rows_affected() > 0)
        })
    }

    fn upsert_repository<'a>(
        &'a self,
        repo: &'a RepoSummary,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            sqlx::query(
                "INSERT INTO repositories (id, installation_id, full_name, default_branch, indexed_sha) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (id) DO UPDATE SET \
                   installation_id = EXCLUDED.installation_id, \
                   full_name = EXCLUDED.full_name, \
                   default_branch = EXCLUDED.default_branch",
            )
            .bind(repo.id)
            .bind(repo.installation_id)
            .bind(&repo.full_name)
            .bind(&repo.default_branch)
            .bind(&repo.indexed_sha)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn delete_repository(&self, repo_id: i64) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            sqlx::query("DELETE FROM repositories WHERE id = $1")
                .bind(repo_id)
                .execute(&self.pool)
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn list_repositories(&self) -> BoxFuture<'_, Result<Vec<RepoSummary>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query(
                "SELECT id, installation_id, full_name, default_branch, indexed_sha FROM repositories ORDER BY id",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                out.push(RepoSummary {
                    id: row.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?,
                    installation_id: row
                        .try_get("installation_id")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    full_name: row
                        .try_get("full_name")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    default_branch: row
                        .try_get("default_branch")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    indexed_sha: row
                        .try_get("indexed_sha")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                });
            }
            Ok(out)
        })
    }

    fn enqueue_pr_job<'a>(
        &'a self,
        repo_id: i64,
        pr_number: i32,
        head_sha: &'a str,
        base_sha: &'a str,
    ) -> BoxFuture<'a, Result<EnqueueOutcome, StoreError>> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;

            // Supersede older queued/running jobs for the same PR with a different head_sha
            sqlx::query(
                "UPDATE review_jobs SET status = 'superseded' \
                 WHERE repo_id = $1 AND pr_number = $2 AND head_sha <> $3 \
                   AND status IN ('queued', 'running')",
            )
            .bind(repo_id)
            .bind(pr_number)
            .bind(head_sha)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            let row = sqlx::query(
                "INSERT INTO review_jobs (repo_id, pr_number, head_sha, base_sha) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (repo_id, pr_number, head_sha) DO NOTHING \
                 RETURNING id",
            )
            .bind(repo_id)
            .bind(pr_number)
            .bind(head_sha)
            .bind(base_sha)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            tx.commit()
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;

            match row {
                Some(r) => {
                    let id: Uuid = r.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?;
                    Ok(EnqueueOutcome::Enqueued(id))
                }
                None => Ok(EnqueueOutcome::AlreadyExists),
            }
        })
    }

    fn claim_next_job(&self, lease_secs: i64) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>> {
        Box::pin(async move {
            let lease_until = Utc::now() + Duration::seconds(lease_secs);
            let row = sqlx::query(
                "WITH candidate AS ( \
                   SELECT id FROM review_jobs \
                   WHERE status = 'queued' OR (status = 'running' AND lease_until < now()) \
                   ORDER BY created_at ASC \
                   FOR UPDATE SKIP LOCKED \
                   LIMIT 1 \
                 ) \
                 UPDATE review_jobs j \
                 SET status = 'running', \
                     attempts = j.attempts + 1, \
                     lease_epoch = j.lease_epoch + 1, \
                     lease_until = $1 \
                 FROM candidate c \
                 JOIN repositories r ON r.id = (SELECT repo_id FROM review_jobs WHERE id = c.id) \
                 WHERE j.id = c.id \
                 RETURNING j.id, j.repo_id, r.full_name, r.installation_id, \
                           j.pr_number, j.head_sha, j.base_sha, j.attempts, j.lease_epoch",
            )
            .bind(lease_until)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            match row {
                None => Ok(None),
                Some(r) => Ok(Some(ClaimedJob {
                    id: r.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?,
                    repo_id: r.try_get("repo_id").map_err(|e| StoreError::Db(e.to_string()))?,
                    repo_full_name: r
                        .try_get("full_name")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    installation_id: r
                        .try_get("installation_id")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    pr_number: r
                        .try_get("pr_number")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    head_sha: r
                        .try_get("head_sha")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    base_sha: r
                        .try_get("base_sha")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    attempts: r
                        .try_get("attempts")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    lease_epoch: r
                        .try_get("lease_epoch")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                })),
            }
        })
    }

    fn list_posted_fingerprints(
        &self,
        repo_id: i64,
        pr_number: i32,
    ) -> BoxFuture<'_, Result<HashSet<String>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query(
                "SELECT f.fingerprint FROM findings f \
                 JOIN review_jobs j ON j.id = f.job_id \
                 WHERE j.repo_id = $1 AND j.pr_number = $2 AND f.posted = true",
            )
            .bind(repo_id)
            .bind(pr_number)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            let mut out = HashSet::with_capacity(rows.len());
            for row in rows {
                let fp: String = row
                    .try_get("fingerprint")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                out.insert(fp);
            }
            Ok(out)
        })
    }

    fn finish_job<'a>(
        &'a self,
        completion: JobCompletion<'a>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;

            let hashes_json: Value = serde_json::to_value(completion.prompt_hashes)
                .map_err(|e| StoreError::Db(e.to_string()))?;

            let res = sqlx::query(
                "UPDATE review_jobs \
                 SET status = $1, review_id = $2, input_tokens = $3, output_tokens = $4, \
                     prompt_hashes = $5, error = $6, lease_until = NULL \
                 WHERE id = $7 AND lease_epoch = $8",
            )
            .bind(status_as_str(&completion.status))
            .bind(completion.review_id)
            .bind(completion.usage.input_tokens as i64)
            .bind(completion.usage.output_tokens as i64)
            .bind(hashes_json)
            .bind(completion.error)
            .bind(completion.job_id)
            .bind(completion.lease_epoch)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            if res.rows_affected() == 0 {
                return Err(StoreError::LeaseLost(completion.job_id));
            }

            for rec in completion.findings {
                let f = &rec.finding;
                let body_json =
                    serde_json::to_value(f).map_err(|e| StoreError::Db(e.to_string()))?;
                let category =
                    serde_json::to_value(&f.category).map_err(|e| StoreError::Db(e.to_string()))?;
                let severity =
                    serde_json::to_value(&f.severity).map_err(|e| StoreError::Db(e.to_string()))?;
                let verdict = f
                    .verdict
                    .as_ref()
                    .and_then(|v| serde_json::to_value(v).ok())
                    .and_then(|v| v.as_str().map(str::to_string));
                let outcome =
                    serde_json::to_value(&f.outcome).map_err(|e| StoreError::Db(e.to_string()))?;
                let drop_reason = f
                    .drop_reason
                    .as_ref()
                    .and_then(|d| serde_json::to_value(d).ok())
                    .and_then(|v| v.as_str().map(str::to_string));

                sqlx::query(
                    "INSERT INTO findings \
                     (job_id, reviewer, category, severity, path, start_line, end_line, \
                      anchor_text, body, verdict, score, fingerprint, outcome, drop_reason, posted) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)",
                )
                .bind(completion.job_id)
                .bind(&f.reviewer)
                .bind(category.as_str().unwrap_or("quality"))
                .bind(severity.as_str().unwrap_or("low"))
                .bind(&f.path)
                .bind(f.start_line.map(|n| n as i32))
                .bind(f.end_line.map(|n| n as i32))
                .bind(&f.anchor_text)
                .bind(body_json)
                .bind(verdict)
                .bind(f.score)
                .bind(&f.fingerprint)
                .bind(outcome.as_str().unwrap_or("dropped"))
                .bind(drop_reason)
                .bind(rec.posted)
                .execute(&mut *tx)
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;
            }

            tx.commit()
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn list_jobs<'a>(
        &'a self,
        repo_filter: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query(
                "SELECT j.id, r.full_name, j.pr_number, j.head_sha, j.status, \
                        j.input_tokens, j.output_tokens, j.created_at, \
                        COALESCE(SUM(CASE WHEN f.posted THEN 1 ELSE 0 END), 0) AS posted_cnt, \
                        COALESCE(SUM(CASE WHEN f.outcome = 'dropped' THEN 1 ELSE 0 END), 0) AS dropped_cnt \
                 FROM review_jobs j \
                 JOIN repositories r ON r.id = j.repo_id \
                 LEFT JOIN findings f ON f.job_id = j.id \
                 WHERE ($1::text IS NULL OR r.full_name = $1) \
                 GROUP BY j.id, r.full_name \
                 ORDER BY j.created_at DESC \
                 LIMIT 100",
            )
            .bind(repo_filter)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let status_str: String = row
                    .try_get("status")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let in_tok: i64 = row
                    .try_get("input_tokens")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let out_tok: i64 = row
                    .try_get("output_tokens")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let posted: i64 = row
                    .try_get("posted_cnt")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let dropped: i64 = row
                    .try_get("dropped_cnt")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                out.push(JobSummary {
                    id: row.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?,
                    repo: row
                        .try_get("full_name")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    pr_number: row
                        .try_get("pr_number")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    head_sha: row
                        .try_get("head_sha")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    status: parse_status(&status_str),
                    posted: posted.max(0) as u32,
                    dropped: dropped.max(0) as u32,
                    cost: (in_tok.max(0) as f64 * 0.000001) + (out_tok.max(0) as f64 * 0.000003),
                    created_at: row
                        .try_get("created_at")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                });
            }
            Ok(out)
        })
    }

    fn get_job_detail(&self, job_id: Uuid) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        Box::pin(async move {
            let job_row = sqlx::query(
                "SELECT j.id, r.full_name, j.pr_number, j.head_sha, j.status, \
                        j.input_tokens, j.output_tokens, j.created_at \
                 FROM review_jobs j \
                 JOIN repositories r ON r.id = j.repo_id \
                 WHERE j.id = $1",
            )
            .bind(job_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            let Some(row) = job_row else {
                return Ok(None);
            };

            let f_rows = sqlx::query(
                "SELECT id, body, posted FROM findings WHERE job_id = $1 ORDER BY score DESC",
            )
            .bind(job_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;

            let mut findings = Vec::with_capacity(f_rows.len());
            let mut posted_cnt = 0u32;
            let mut dropped_cnt = 0u32;
            for fr in f_rows {
                let id: Uuid = fr.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?;
                let posted: bool = fr
                    .try_get("posted")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let body_val: Value = fr
                    .try_get("body")
                    .map_err(|e| StoreError::Db(e.to_string()))?;
                let finding: Finding =
                    serde_json::from_value(body_val).map_err(|e| StoreError::Db(e.to_string()))?;
                if posted {
                    posted_cnt += 1;
                }
                if finding.outcome == crate::contracts::Outcome::Dropped {
                    dropped_cnt += 1;
                }
                findings.push(StoredFindingView {
                    id,
                    posted,
                    finding,
                });
            }

            let status_str: String = row
                .try_get("status")
                .map_err(|e| StoreError::Db(e.to_string()))?;
            let in_tok: i64 = row
                .try_get("input_tokens")
                .map_err(|e| StoreError::Db(e.to_string()))?;
            let out_tok: i64 = row
                .try_get("output_tokens")
                .map_err(|e| StoreError::Db(e.to_string()))?;

            Ok(Some(JobDetail {
                job: JobSummary {
                    id: row.try_get("id").map_err(|e| StoreError::Db(e.to_string()))?,
                    repo: row
                        .try_get("full_name")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    pr_number: row
                        .try_get("pr_number")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    head_sha: row
                        .try_get("head_sha")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                    status: parse_status(&status_str),
                    posted: posted_cnt,
                    dropped: dropped_cnt,
                    cost: (in_tok.max(0) as f64 * 0.000001) + (out_tok.max(0) as f64 * 0.000003),
                    created_at: row
                        .try_get("created_at")
                        .map_err(|e| StoreError::Db(e.to_string()))?,
                },
                findings,
            }))
        })
    }

    fn rerun_failed_job(&self, job_id: Uuid) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let row = sqlx::query("SELECT status FROM review_jobs WHERE id = $1")
                .bind(job_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| StoreError::Db(e.to_string()))?;

            let Some(r) = row else {
                return Err(StoreError::NotFound(format!("job {job_id}")));
            };
            let status: String = r.try_get("status").map_err(|e| StoreError::Db(e.to_string()))?;
            if status != "failed" {
                return Err(StoreError::Conflict(format!(
                    "job {job_id} has status '{status}', only 'failed' jobs can be rerun"
                )));
            }

            sqlx::query(
                "UPDATE review_jobs SET status = 'queued', error = NULL, lease_until = NULL \
                 WHERE id = $1 AND status = 'failed'",
            )
            .bind(job_id)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn record_feedback<'a>(
        &'a self,
        finding_id: Uuid,
        verdict: FeedbackVerdict,
        note: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Uuid, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query(
                "INSERT INTO feedback (finding_id, verdict, note) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(finding_id)
            .bind(verdict_as_str(&verdict))
            .bind(note)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| StoreError::Db(e.to_string()))?;
            row.try_get("id").map_err(|e| StoreError::Db(e.to_string()))
        })
    }
}

#[derive(Debug, Clone)]
pub struct InMemoryFindingRow {
    pub id: Uuid,
    pub finding: Finding,
    pub posted: bool,
}

#[derive(Debug, Clone)]
pub struct InMemoryJobRow {
    pub id: Uuid,
    pub repo_id: i64,
    pub pr_number: i32,
    pub head_sha: String,
    pub base_sha: String,
    pub status: JobStatus,
    pub attempts: i32,
    pub lease_epoch: i64,
    pub lease_until: Option<DateTime<Utc>>,
    pub review_id: Option<i64>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub findings: Vec<InMemoryFindingRow>,
}

#[derive(Debug, Default)]
struct InMemoryState {
    deliveries: HashSet<String>,
    repos: HashMap<i64, RepoSummary>,
    jobs: Vec<InMemoryJobRow>,
    feedback: Vec<(Uuid, Uuid, FeedbackVerdict, Option<String>)>,
}

#[derive(Debug, Default, Clone)]
pub struct InMemoryStore {
    state: Arc<Mutex<InMemoryState>>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn jobs_snapshot(&self) -> Vec<InMemoryJobRow> {
        self.state
            .lock()
            .map(|s| s.jobs.clone())
            .unwrap_or_default()
    }

    /// Test helper to simulate a crashed worker whose lease has expired.
    pub fn expire_all_leases(&self) {
        if let Ok(mut s) = self.state.lock() {
            let past = Utc::now() - Duration::seconds(60);
            for job in &mut s.jobs {
                if job.status == JobStatus::Running {
                    job.lease_until = Some(past);
                }
            }
        }
    }
}

impl JobStore for InMemoryStore {
    fn record_delivery<'a>(
        &'a self,
        delivery_id: &'a str,
        _event: &'a str,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        let id = delivery_id.to_string();
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            Ok(guard.deliveries.insert(id))
        })
    }

    fn upsert_repository<'a>(
        &'a self,
        repo: &'a RepoSummary,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        let repo_clone = repo.clone();
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            guard.repos.insert(repo_clone.id, repo_clone);
            Ok(())
        })
    }

    fn delete_repository(&self, repo_id: i64) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            guard.repos.remove(&repo_id);
            guard.jobs.retain(|j| j.repo_id != repo_id);
            Ok(())
        })
    }

    fn list_repositories(&self) -> BoxFuture<'_, Result<Vec<RepoSummary>, StoreError>> {
        Box::pin(async move {
            let guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            Ok(guard.repos.values().cloned().collect())
        })
    }

    fn enqueue_pr_job<'a>(
        &'a self,
        repo_id: i64,
        pr_number: i32,
        head_sha: &'a str,
        base_sha: &'a str,
    ) -> BoxFuture<'a, Result<EnqueueOutcome, StoreError>> {
        let head = head_sha.to_string();
        let base = base_sha.to_string();
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;

            for j in &mut guard.jobs {
                if j.repo_id == repo_id
                    && j.pr_number == pr_number
                    && j.head_sha != head
                    && matches!(j.status, JobStatus::Queued | JobStatus::Running)
                {
                    j.status = JobStatus::Superseded;
                }
            }

            if guard
                .jobs
                .iter()
                .any(|j| j.repo_id == repo_id && j.pr_number == pr_number && j.head_sha == head)
            {
                return Ok(EnqueueOutcome::AlreadyExists);
            }

            let id = Uuid::new_v4();
            guard.jobs.push(InMemoryJobRow {
                id,
                repo_id,
                pr_number,
                head_sha: head,
                base_sha: base,
                status: JobStatus::Queued,
                attempts: 0,
                lease_epoch: 0,
                lease_until: None,
                review_id: None,
                error: None,
                created_at: Utc::now(),
                findings: vec![],
            });
            Ok(EnqueueOutcome::Enqueued(id))
        })
    }

    fn claim_next_job(&self, lease_secs: i64) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let now = Utc::now();
            let pos = guard.jobs.iter().position(|j| {
                j.status == JobStatus::Queued
                    || (j.status == JobStatus::Running
                        && j.lease_until.is_some_and(|until| until < now))
            });
            let Some(idx) = pos else {
                return Ok(None);
            };
            let repo_id = guard.jobs[idx].repo_id;
            let repo = guard
                .repos
                .get(&repo_id)
                .cloned()
                .ok_or_else(|| StoreError::Db(format!("missing repo {repo_id}")))?;

            let job = &mut guard.jobs[idx];
            job.status = JobStatus::Running;
            job.attempts += 1;
            job.lease_epoch += 1;
            job.lease_until = Some(now + Duration::seconds(lease_secs));

            Ok(Some(ClaimedJob {
                id: job.id,
                repo_id: job.repo_id,
                repo_full_name: repo.full_name,
                installation_id: repo.installation_id,
                pr_number: job.pr_number,
                head_sha: job.head_sha.clone(),
                base_sha: job.base_sha.clone(),
                attempts: job.attempts,
                lease_epoch: job.lease_epoch,
            }))
        })
    }

    fn list_posted_fingerprints(
        &self,
        repo_id: i64,
        pr_number: i32,
    ) -> BoxFuture<'_, Result<HashSet<String>, StoreError>> {
        Box::pin(async move {
            let guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let mut fps = HashSet::new();
            for j in &guard.jobs {
                if j.repo_id == repo_id && j.pr_number == pr_number {
                    for f in &j.findings {
                        if f.posted {
                            fps.insert(f.finding.fingerprint.clone());
                        }
                    }
                }
            }
            Ok(fps)
        })
    }

    fn finish_job<'a>(
        &'a self,
        completion: JobCompletion<'a>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        let job_id = completion.job_id;
        let lease_epoch = completion.lease_epoch;
        let status = completion.status;
        let review_id = completion.review_id;
        let findings_owned = completion.findings.to_vec();
        let err_owned = completion.error.map(str::to_string);
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) else {
                return Err(StoreError::LeaseLost(job_id));
            };
            if job.lease_epoch != lease_epoch {
                return Err(StoreError::LeaseLost(job_id));
            }
            job.status = status;
            job.review_id = review_id;
            job.lease_until = None;
            job.error = err_owned;
            job.findings = findings_owned
                .into_iter()
                .map(|r| InMemoryFindingRow {
                    id: Uuid::new_v4(),
                    finding: r.finding,
                    posted: r.posted,
                })
                .collect();
            Ok(())
        })
    }

    fn list_jobs<'a>(
        &'a self,
        repo_filter: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        let filter = repo_filter.map(str::to_string);
        Box::pin(async move {
            let guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let mut out = Vec::new();
            for j in guard.jobs.iter().rev() {
                let repo_name = guard
                    .repos
                    .get(&j.repo_id)
                    .map(|r| r.full_name.clone())
                    .unwrap_or_default();
                if let Some(ref f) = filter {
                    if &repo_name != f {
                        continue;
                    }
                }
                let posted = j.findings.iter().filter(|f| f.posted).count() as u32;
                let dropped = j
                    .findings
                    .iter()
                    .filter(|f| f.finding.outcome == crate::contracts::Outcome::Dropped)
                    .count() as u32;
                out.push(JobSummary {
                    id: j.id,
                    repo: repo_name,
                    pr_number: j.pr_number,
                    head_sha: j.head_sha.clone(),
                    status: j.status.clone(),
                    posted,
                    dropped,
                    cost: 0.0,
                    created_at: j.created_at,
                });
            }
            Ok(out)
        })
    }

    fn get_job_detail(&self, job_id: Uuid) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        Box::pin(async move {
            let guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let Some(j) = guard.jobs.iter().find(|j| j.id == job_id) else {
                return Ok(None);
            };
            let repo_name = guard
                .repos
                .get(&j.repo_id)
                .map(|r| r.full_name.clone())
                .unwrap_or_default();
            let posted = j.findings.iter().filter(|f| f.posted).count() as u32;
            let dropped = j
                .findings
                .iter()
                .filter(|f| f.finding.outcome == crate::contracts::Outcome::Dropped)
                .count() as u32;
            let findings = j
                .findings
                .iter()
                .map(|f| StoredFindingView {
                    id: f.id,
                    posted: f.posted,
                    finding: f.finding.clone(),
                })
                .collect();
            Ok(Some(JobDetail {
                job: JobSummary {
                    id: j.id,
                    repo: repo_name,
                    pr_number: j.pr_number,
                    head_sha: j.head_sha.clone(),
                    status: j.status.clone(),
                    posted,
                    dropped,
                    cost: 0.0,
                    created_at: j.created_at,
                },
                findings,
            }))
        })
    }

    fn rerun_failed_job(&self, job_id: Uuid) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let Some(j) = guard.jobs.iter_mut().find(|j| j.id == job_id) else {
                return Err(StoreError::NotFound(format!("job {job_id}")));
            };
            if j.status != JobStatus::Failed {
                return Err(StoreError::Conflict(format!(
                    "job {job_id} is not failed"
                )));
            }
            j.status = JobStatus::Queued;
            j.error = None;
            j.lease_until = None;
            Ok(())
        })
    }

    fn record_feedback<'a>(
        &'a self,
        finding_id: Uuid,
        verdict: FeedbackVerdict,
        note: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Uuid, StoreError>> {
        let note_owned = note.map(str::to_string);
        Box::pin(async move {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| StoreError::Db("mutex poisoned".to_string()))?;
            let exists = guard
                .jobs
                .iter()
                .any(|j| j.findings.iter().any(|f| f.id == finding_id));
            if !exists {
                return Err(StoreError::NotFound(format!("finding {finding_id}")));
            }
            let id = Uuid::new_v4();
            guard.feedback.push((id, finding_id, verdict, note_owned));
            Ok(id)
        })
    }
}
