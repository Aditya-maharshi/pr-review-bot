use crate::api_types::RepoSummary;
use crate::store::{EnqueueOutcome, JobStore};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::sync::Arc;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct WebhookState {
    pub store: Arc<dyn JobStore>,
    pub webhook_secret: String,
}

/// Verify GitHub's `X-Hub-Signature-256` header over the raw request body in constant time.
pub fn verify_github_signature(secret: &str, raw_body: &[u8], signature_header: Option<&str>) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(header) = signature_header else {
        return false;
    };
    let Some(hex_sig) = header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(provided_bytes) = hex::decode(hex_sig) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(raw_body);
    let expected = mac.finalize().into_bytes();
    provided_bytes.len() == expected.len() && bool::from(provided_bytes.ct_eq(expected.as_slice()))
}

#[derive(Deserialize)]
struct PrEventPayload {
    action: String,
    installation: Option<InstallationIdObj>,
    repository: RepoPayload,
    pull_request: PullRequestPayload,
}

#[derive(Deserialize)]
struct InstallationIdObj {
    id: i64,
}

#[derive(Deserialize)]
struct RepoPayload {
    id: i64,
    full_name: String,
    default_branch: Option<String>,
}

#[derive(Deserialize)]
struct PullRequestPayload {
    number: i32,
    draft: Option<bool>,
    head: ShaRef,
    base: ShaRef,
}

#[derive(Deserialize)]
struct ShaRef {
    sha: String,
}

#[derive(Deserialize)]
struct InstallationEventPayload {
    action: String,
    installation: InstallationIdObj,
    #[serde(default)]
    repositories: Vec<RepoPayload>,
    #[serde(default)]
    repositories_added: Vec<RepoPayload>,
    #[serde(default)]
    repositories_removed: Vec<RepoPayload>,
}

pub async fn handle_github_webhook(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    let sig = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok());
    if !verify_github_signature(&state.webhook_secret, &body, sig) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid signature" })),
        );
    }

    let event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown");
    let delivery_id = headers
        .get("x-github-delivery")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if !delivery_id.is_empty() {
        match state.store.record_delivery(delivery_id, event).await {
            Ok(false) => {
                return (StatusCode::OK, Json(json!({ "status": "duplicate" })));
            }
            Ok(true) => {}
            Err(err) => {
                tracing::error!(error = %err, "failed to record webhook delivery");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "store error" })),
                );
            }
        }
    }

    match event {
        "pull_request" => handle_pull_request(&state, &body).await,
        "installation" | "installation_repositories" => handle_installation(&state, &body).await,
        _ => (StatusCode::OK, Json(json!({ "status": "ignored" }))),
    }
}

async fn handle_pull_request(state: &WebhookState, body: &[u8]) -> (StatusCode, Json<Value>) {
    let Ok(payload) = serde_json::from_slice::<PrEventPayload>(body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid pull_request payload" })),
        );
    };

    if !matches!(
        payload.action.as_str(),
        "opened" | "synchronize" | "reopened" | "ready_for_review"
    ) {
        return (StatusCode::OK, Json(json!({ "status": "ignored" })));
    }

    if payload.pull_request.draft.unwrap_or(false) {
        return (StatusCode::OK, Json(json!({ "status": "ignored_draft" })));
    }

    let installation_id = payload.installation.map(|i| i.id).unwrap_or(0);
    let repo = RepoSummary {
        id: payload.repository.id,
        installation_id,
        full_name: payload.repository.full_name,
        default_branch: payload
            .repository
            .default_branch
            .unwrap_or_else(|| "main".to_string()),
        indexed_sha: None,
    };

    if let Err(err) = state.store.upsert_repository(&repo).await {
        tracing::error!(error = %err, "failed to upsert repository");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "store error" })),
        );
    }

    match state
        .store
        .enqueue_pr_job(
            repo.id,
            payload.pull_request.number,
            &payload.pull_request.head.sha,
            &payload.pull_request.base.sha,
        )
        .await
    {
        Ok(EnqueueOutcome::Enqueued(job_id)) => (
            StatusCode::ACCEPTED,
            Json(json!({ "status": "accepted", "job_id": job_id })),
        ),
        Ok(EnqueueOutcome::AlreadyExists) => {
            (StatusCode::OK, Json(json!({ "status": "duplicate_sha" })))
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to enqueue review job");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "store error" })),
            )
        }
    }
}

async fn handle_installation(state: &WebhookState, body: &[u8]) -> (StatusCode, Json<Value>) {
    let Ok(payload) = serde_json::from_slice::<InstallationEventPayload>(body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid installation payload" })),
        );
    };

    if payload.action == "deleted" {
        for r in &payload.repositories {
            if let Err(err) = state.store.delete_repository(r.id).await {
                tracing::error!(repo_id = r.id, error = %err, "failed to delete repo on uninstall");
            }
        }
        return (StatusCode::OK, Json(json!({ "status": "uninstalled" })));
    }

    for r in &payload.repositories_removed {
        if let Err(err) = state.store.delete_repository(r.id).await {
            tracing::error!(repo_id = r.id, error = %err, "failed to delete removed repo");
        }
    }

    for r in payload
        .repositories
        .iter()
        .chain(payload.repositories_added.iter())
    {
        let summary = RepoSummary {
            id: r.id,
            installation_id: payload.installation.id,
            full_name: r.full_name.clone(),
            default_branch: r
                .default_branch
                .clone()
                .unwrap_or_else(|| "main".to_string()),
            indexed_sha: None,
        };
        if let Err(err) = state.store.upsert_repository(&summary).await {
            tracing::error!(repo_id = r.id, error = %err, "failed to upsert installed repo");
        }
    }

    (StatusCode::OK, Json(json!({ "status": "ok" })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::InMemoryStore;

    fn sign(secret: &str, body: &[u8]) -> String {
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    }

    #[test]
    fn signature_verification_works_and_rejects_bad_mac() {
        let body = br#"{"hello":"world"}"#;
        let good = sign("my-secret", body);
        assert!(verify_github_signature("my-secret", body, Some(&good)));
        assert!(!verify_github_signature("wrong", body, Some(&good)));
        assert!(!verify_github_signature("my-secret", body, Some("sha256=0000")));
        assert!(!verify_github_signature("my-secret", body, None));
        assert!(!verify_github_signature("", body, Some(&good)));
    }

    #[tokio::test]
    async fn webhook_rejects_bad_sig_dedupes_delivery_and_enqueues_pr() {
        let store = Arc::new(InMemoryStore::new());
        let state = WebhookState {
            store: store.clone(),
            webhook_secret: "secret123".to_string(),
        };

        let pr_body = br#"{
            "action": "opened",
            "installation": { "id": 77 },
            "repository": { "id": 1001, "full_name": "acme/repo", "default_branch": "main" },
            "pull_request": {
                "number": 5,
                "draft": false,
                "head": { "sha": "head-aaa" },
                "base": { "sha": "base-000" }
            }
        }"#;

        // 1. Bad signature -> 401
        let (status, _) = handle_github_webhook(
            State(state.clone()),
            HeaderMap::new(),
            Bytes::from_static(pr_body),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 2. Valid signature -> 202 accepted
        let mut headers = HeaderMap::new();
        headers.insert("x-hub-signature-256", sign("secret123", pr_body).parse().unwrap());
        headers.insert("x-github-event", "pull_request".parse().unwrap());
        headers.insert("x-github-delivery", "deliv-1".parse().unwrap());

        let (status, _) = handle_github_webhook(
            State(state.clone()),
            headers.clone(),
            Bytes::from_static(pr_body),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(store.jobs_snapshot().len(), 1);

        // 3. Same delivery id -> 200 duplicate
        let (status, _) = handle_github_webhook(
            State(state.clone()),
            headers,
            Bytes::from_static(pr_body),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(store.jobs_snapshot().len(), 1);
    }
}
