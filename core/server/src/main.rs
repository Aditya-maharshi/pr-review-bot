use axum::{routing::get, Json, Router};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::net::SocketAddr;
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
    Worker,
    /// Snapshot repository context for evaluation cases
    Snapshot,
}

fn build_router() -> Router {
    Router::new().route("/health", get(health))
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Api { bind } => {
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(%bind, "core api listening");
            axum::serve(listener, build_router()).await?;
        }
        Command::Worker => {
            tracing::info!("worker subcommand scaffolded (implemented in M3)");
        }
        Command::Snapshot => {
            tracing::info!("snapshot subcommand scaffolded (implemented in M4)");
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
