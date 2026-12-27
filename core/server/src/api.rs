use crate::api_types::FeedbackRequest;
use crate::store::{JobStore, StoreError};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone)]
pub struct ApiState {
    pub store: Arc<dyn JobStore>,
    pub admin_token: String,
    pub eval_results_dir: PathBuf,
}

fn authorize(headers: &HeaderMap, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(raw) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    provided.len() == expected_token.len()
        && bool::from(provided.as_bytes().ct_eq(expected_token.as_bytes()))
}

fn unauthorized() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "unauthorized" })),
    )
}

#[derive(Deserialize)]
pub struct JobsQuery {
    pub repo: Option<String>,
}

pub async fn get_repos(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    match state.store.list_repositories().await {
        Ok(repos) => (StatusCode::OK, Json(json!(repos))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

pub async fn get_jobs(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Query(query): Query<JobsQuery>,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    let repo_filter = query
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match state.store.list_jobs(repo_filter).await {
        Ok(jobs) => (StatusCode::OK, Json(json!(jobs))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

pub async fn get_job_by_id(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    match state.store.get_job_detail(id).await {
        Ok(Some(detail)) => (StatusCode::OK, Json(json!(detail))),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "job not found" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

pub async fn post_rerun_job(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    match state.store.rerun_failed_job(id).await {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(json!({ "status": "queued", "job_id": id })),
        ),
        Err(StoreError::NotFound(_)) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "job not found" })),
        ),
        Err(StoreError::Conflict(msg)) => (StatusCode::CONFLICT, Json(json!({ "error": msg }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

pub async fn post_finding_feedback(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<FeedbackRequest>,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    match state
        .store
        .record_feedback(id, payload.verdict, payload.note.as_deref())
        .await
    {
        Ok(feedback_id) => (
            StatusCode::CREATED,
            Json(json!({ "id": feedback_id, "finding_id": id })),
        ),
        Err(StoreError::NotFound(_)) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "finding not found" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

pub async fn get_eval_results(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !authorize(&headers, &state.admin_token) {
        return unauthorized();
    }
    let mut reports = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&state.eval_results_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    reports.push(val);
                }
            }
        }
    }
    (StatusCode::OK, Json(json!(reports)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_types::{FeedbackVerdict, JobStatus, RepoSummary};
    use crate::contracts::{Category, Finding, Outcome, Severity, Usage};
    use crate::store::{EnqueueOutcome, InMemoryStore, JobCompletion, StoredFindingRecord};
    use std::collections::BTreeMap;

    fn auth_headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        h
    }

    #[tokio::test]
    async fn api_enforces_bearer_auth_rerun_conflict_and_feedback() {
        let store = Arc::new(InMemoryStore::new());
        store
            .upsert_repository(&RepoSummary {
                id: 1,
                installation_id: 10,
                full_name: "acme/app".to_string(),
                default_branch: "main".to_string(),
                indexed_sha: Some("sha0".to_string()),
            })
            .await
            .unwrap();

        let EnqueueOutcome::Enqueued(job_id) = store
            .enqueue_pr_job(1, 3, "head1", "base0")
            .await
            .unwrap()
        else {
            panic!("expected enqueued");
        };
        let claimed = store.claim_next_job(60).await.unwrap().unwrap();
        let finding = Finding {
            reviewer: "general".to_string(),
            category: Category::Bug,
            severity: Severity::High,
            path: "src/a.rs".to_string(),
            anchor_text: "x = 0".to_string(),
            start_line: Some(1),
            end_line: Some(1),
            title: "Bug".to_string(),
            explanation: "Bad".to_string(),
            failure_scenario: "Fails".to_string(),
            suggestion: None,
            verdict: None,
            score: 0.8,
            fingerprint: "fp1".to_string(),
            outcome: Outcome::Post,
            drop_reason: None,
        };
        store
            .finish_job(JobCompletion {
                job_id: claimed.id,
                lease_epoch: claimed.lease_epoch,
                status: JobStatus::Failed,
                review_id: None,
                usage: &Usage::default(),
                prompt_hashes: &BTreeMap::new(),
                findings: &[StoredFindingRecord {
                    finding,
                    posted: false,
                }],
                error: Some("timeout"),
            })
            .await
            .unwrap();

        let state = ApiState {
            store: store.clone(),
            admin_token: "admin-secret".to_string(),
            eval_results_dir: PathBuf::from("eval/results"),
        };

        // 1. Missing token -> 401
        let (st, _) = get_repos(State(state.clone()), HeaderMap::new()).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // 2. GET /api/repos -> 200
        let (st, Json(repos)) = get_repos(State(state.clone()), auth_headers("admin-secret")).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(repos.as_array().unwrap().len(), 1);

        // 3. GET /api/jobs/{id} -> 200 with finding id
        let (st, Json(detail)) = get_job_by_id(
            State(state.clone()),
            auth_headers("admin-secret"),
            Path(job_id),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let finding_id: Uuid = detail["findings"][0]["id"].as_str().unwrap().parse().unwrap();

        // 4. POST /api/findings/{id}/feedback -> 201
        let (st, _) = post_finding_feedback(
            State(state.clone()),
            auth_headers("admin-secret"),
            Path(finding_id),
            Json(FeedbackRequest {
                verdict: FeedbackVerdict::Correct,
                note: Some("Good catch".to_string()),
            }),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        // 5. POST /api/jobs/{id}/rerun on failed job -> 202
        let (st, _) = post_rerun_job(
            State(state.clone()),
            auth_headers("admin-secret"),
            Path(job_id),
        )
        .await;
        assert_eq!(st, StatusCode::ACCEPTED);

        // 6. Second rerun when already queued -> 409 Conflict
        let (st, _) = post_rerun_job(
            State(state.clone()),
            auth_headers("admin-secret"),
            Path(job_id),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
    }
}
