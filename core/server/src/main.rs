use axum::{
    routing::{get, post},
    Json, Router,
};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use server::{
    analyzer_client::{AnalyzerClient, HttpAnalyzerClient},
    api::{
        get_eval_results, get_job_by_id, get_jobs, get_repos, post_finding_feedback,
        post_rerun_job, ApiState,
    },
    embed::{EmbedClient, FakeEmbedClient, HttpEmbedClient},
    github::{GitHubClient, RealGitHubClient},
    index_store::{InMemoryIndexStore, PostgresIndexStore},
    retriever::{index_local_repo, snapshot_cases_dir, DEFAULT_TOKEN_BUDGET},
    store::{JobStore, PostgresStore},
    webhook::{handle_github_webhook, WebhookState},
    worker::{process_claimed_job, reconcile_open_prs, RetrievalDeps},
};
use sqlx::postgres::PgPoolOptions;
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "server", about = "PR Review Platform core service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run HTTP API and GitHub webhook server
    Api {
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
    },
    /// Run background review job worker
    Worker {
        #[arg(long, default_value_t = 300)]
        lease_secs: i64,
        #[arg(long, default_value_t = 2)]
        poll_secs: u64,
    },
    /// Snapshot repository context into eval case input.json files
    Snapshot {
        #[arg(long)]
        repo_dir: PathBuf,
        #[arg(long)]
        cases_dir: PathBuf,
        #[arg(long, default_value_t = DEFAULT_TOKEN_BUDGET)]
        token_budget: usize,
        #[arg(long, default_value_t = false)]
        fake_embed: bool,
    },
}

fn build_router(webhook_state: WebhookState, api_state: ApiState) -> Router {
    let webhook_routes = Router::new()
        .route("/webhooks/github", post(handle_github_webhook))
        .with_state(webhook_state);

    let api_routes = Router::new()
        .route("/api/repos", get(get_repos))
        .route("/api/jobs", get(get_jobs))
        .route("/api/jobs/{id}", get(get_job_by_id))
        .route("/api/jobs/{id}/rerun", post(post_rerun_job))
        .route("/api/findings/{id}/feedback", post(post_finding_feedback))
        .route("/api/eval-results", get(get_eval_results))
        .with_state(api_state);

    Router::new()
        .route("/health", get(health))
        .merge(webhook_routes)
        .merge(api_routes)
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn connect_pool() -> Result<sqlx::PgPool, Box<dyn std::error::Error>> {
    let db_url = env::var("DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&db_url)
        .await?;
    Ok(pool)
}

fn build_github_client() -> Result<Arc<dyn GitHubClient>, Box<dyn std::error::Error>> {
    let app_id = env::var("GITHUB_APP_ID")?;
    let pem_path = env::var("GITHUB_PRIVATE_KEY_PATH")?;
    let pem_bytes = std::fs::read(pem_path)?;
    let client = RealGitHubClient::new(app_id, &pem_bytes, None, 30)?;
    Ok(Arc::new(client))
}

fn build_analyzer_client() -> Result<Arc<dyn AnalyzerClient>, Box<dyn std::error::Error>> {
    let url = env::var("ANALYZER_URL").unwrap_or_else(|_| "http://127.0.0.1:8001".to_string());
    let secret = env::var("ANALYZER_SECRET").unwrap_or_default();
    let client = HttpAnalyzerClient::new(url, secret, 120)?;
    Ok(Arc::new(client))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Api { bind } => {
            let pool = connect_pool().await?;
            let store: Arc<dyn JobStore> = Arc::new(PostgresStore::new(pool));
            let webhook_secret = env::var("GITHUB_WEBHOOK_SECRET").unwrap_or_default();
            let admin_token = env::var("ADMIN_TOKEN").unwrap_or_default();
            let eval_results_dir = env::var("EVAL_RESULTS_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("eval/results"));
            let router = build_router(
                WebhookState {
                    store: store.clone(),
                    webhook_secret,
                },
                ApiState {
                    store,
                    admin_token,
                    eval_results_dir,
                },
            );
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(%bind, "core api listening");
            axum::serve(listener, router).await?;
        }
        Command::Worker {
            lease_secs,
            poll_secs,
        } => {
            let pool = connect_pool().await?;
            let store: Arc<dyn JobStore> = Arc::new(PostgresStore::new(pool.clone()));
            let index_store = Arc::new(PostgresIndexStore::new(pool));
            let analyzer_url =
                env::var("ANALYZER_URL").unwrap_or_else(|_| "http://127.0.0.1:8001".to_string());
            let analyzer_secret = env::var("ANALYZER_SECRET").unwrap_or_default();
            let embedder: Arc<dyn EmbedClient> =
                Arc::new(HttpEmbedClient::new(analyzer_url, analyzer_secret, 60)?);
            let retrieval = RetrievalDeps::new(index_store, embedder);
            let github = build_github_client()?;
            let analyzer = build_analyzer_client()?;

            match reconcile_open_prs(store.as_ref(), github.as_ref()).await {
                Ok(n) => tracing::info!(enqueued = n, "startup PR reconciliation complete"),
                Err(err) => tracing::warn!(error = %err, "startup PR reconciliation failed"),
            }

            tracing::info!(lease_secs, poll_secs, "worker loop started");
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("worker shutting down");
                        break;
                    }
                    claimed = store.claim_next_job(lease_secs) => {
                        match claimed {
                            Ok(Some(job)) => {
                                tracing::info!(job_id = %job.id, repo = %job.repo_full_name, pr = job.pr_number, "claimed job");
                                match process_claimed_job(&job, store.clone(), github.clone(), analyzer.clone(), Some(&retrieval)).await {
                                    Ok(status) => tracing::info!(job_id = %job.id, ?status, "job finished"),
                                    Err(err) => tracing::error!(job_id = %job.id, error = %err, "job processing error"),
                                }
                            }
                            Ok(None) => {
                                tokio::time::sleep(Duration::from_secs(poll_secs)).await;
                            }
                            Err(err) => {
                                tracing::error!(error = %err, "claim_next_job failed");
                                tokio::time::sleep(Duration::from_secs(poll_secs)).await;
                            }
                        }
                    }
                }
            }
        }
        Command::Snapshot {
            repo_dir,
            cases_dir,
            token_budget,
            fake_embed,
        } => {
            let store = InMemoryIndexStore::new();
            let embedder: Arc<dyn EmbedClient> = if fake_embed {
                Arc::new(FakeEmbedClient::default())
            } else {
                let url = env::var("ANALYZER_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:8001".to_string());
                let secret = env::var("ANALYZER_SECRET").unwrap_or_default();
                Arc::new(HttpEmbedClient::new(url, secret, 60)?)
            };
            let indexed = index_local_repo(1, &repo_dir, &store, embedder.as_ref()).await?;
            let updated =
                snapshot_cases_dir(1, &cases_dir, &store, embedder.as_ref(), token_budget).await?;
            tracing::info!(indexed, updated, "snapshot complete");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_returns_ok() {
        let Json(body) = health().await;
        assert_eq!(body["status"], "ok");
    }
}
