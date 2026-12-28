![PR Review Bot — Automated AI Pull-Request Review Platform](./docs/assets/banner.svg)

<p align="center">
  <img src="https://img.shields.io/badge/Rust-Axum%20%2B%20SQLx-161B22?style=flat-square&logo=rust&logoColor=58A6FF&labelColor=0D1117" alt="Rust" />
  <img src="https://img.shields.io/badge/Python-3.12%20FastAPI-161B22?style=flat-square&logo=python&logoColor=58A6FF&labelColor=0D1117" alt="Python" />
  <img src="https://img.shields.io/badge/PostgreSQL-pgvector-161B22?style=flat-square&logo=postgresql&logoColor=BC8CFF&labelColor=0D1117" alt="pgvector" />
  <img src="https://img.shields.io/badge/React-19%20%2B%20Vite-161B22?style=flat-square&logo=react&logoColor=58A6FF&labelColor=0D1117" alt="React" />
</p>

# PR Review Bot

An automated GitHub App pull-request review platform designed to post only high-precision, verified findings, backed by an offline evaluation and threshold-tuning harness.

## Overview

PR Review Bot separates durable GitHub integration and code indexing (Rust) from stateless LLM analysis and verification (Python), with a React dashboard for inspecting jobs, findings, feedback, and evaluation results.

Key engineering properties implemented in the codebase:
- **Durable, crash-recoverable job execution (`core/`):** HMAC-SHA256 webhook verification (`subtle::ConstantTimeEq`), delivery deduplication, PostgreSQL `SKIP LOCKED` leased job queue, startup open-PR reconciliation, and idempotent GitHub review posting via embedded job markers.
- **Hybrid repository context (`core/`):** Tree-sitter symbol indexing (Rust, Python, TypeScript) stored in PostgreSQL with `pgvector` embeddings and full-text search for hybrid retrieval.
- **Base-branch-only configuration (`core/server/src/worker.rs`):** Reads `.pr-review.json` and `.pr-review-rules.md` strictly from `base_sha` rather than untrusted PR head commits.
- **Multi-stage review pipeline (`analyzer/`):** Runs specialist reviewer prompts (`general`, `security`, `architecture`, `performance`, `testing`), applies diff-anchor/scope/deduplication filters, verifies findings, and scores them against a configurable threshold.
- **Evaluation and tuning harness (`eval/`):** Offline runner, finding matcher, LLM judge, ablation support (`E0`–`E5`), and threshold tuner (`eval.harness.tune`).
- **Operations dashboard (`web/`):** React 19 + TypeScript UI for repositories, review jobs, findings, reviewer feedback, failed job reruns, and evaluation reports.

## Architecture

```mermaid
flowchart LR
    GH["GitHub App Webhooks & API"]
    CoreAPI["core (api) — Axum HTTP"]
    PG["PostgreSQL + pgvector"]
    CoreWorker["core (worker) — SKIP LOCKED + Tree-Sitter"]
    Analyzer["analyzer — FastAPI Multi-Specialist Pipeline"]
    LLM["OpenAI-Compatible LLM / Embeddings"]
    Web["web — React 19 Dashboard"]

    GH -- "POST /webhooks/github (HMAC-SHA256)" --> CoreAPI
    CoreAPI -- "Enqueue & Query" --> PG
    Web -- "Bearer Auth /api/*" --> CoreAPI
    CoreWorker -- "Claim Lease + Hybrid Context" --> PG
    CoreWorker -- "Fetch Diffs & Post Review" --> GH
    CoreWorker -- "POST /v1/review & /v1/embed" --> Analyzer
    Analyzer --> LLM
```

## Tech Stack

- **Core Service (`core/`):** Rust, Axum 0.8, SQLx 0.8 (`postgres`, `rustls`), `tree-sitter` 0.24 (`rust`, `python`, `typescript`), `hmac` / `sha2` / `subtle`, `jsonwebtoken`, `reqwest`, `clap`, `tracing`
- **Analyzer & Eval (`analyzer/`, `eval/`):** Python 3.12+, FastAPI, Pydantic v2, HTTPX, Uvicorn, `ruff`, `mypy --strict`, `pytest`
- **Dashboard (`web/`):** React 19, TypeScript 5.7, Vite 6
- **Infrastructure:** PostgreSQL 16 (`pgvector/pgvector:pg16`), Docker Compose, GitHub Actions CI

## Project Structure

```text
.
├── core/
│   ├── server/src/         # Axum API, webhook handler, worker, Postgres store,
│   │                       # GitHub App client, tree-sitter indexer, hybrid retriever
│   └── Dockerfile
├── analyzer/
│   ├── prompts/            # general, security, architecture, performance, testing, verifier
│   ├── src/analyzer/       # FastAPI app, contracts, filters, pipeline, scoring, verifier, LLM clients
│   └── tests/              # pytest unit suites
├── eval/
│   ├── harness/            # runner, matcher, judge, metrics, threshold tuner
│   ├── tools/fetch_case.py # PR case fetcher
│   ├── cases/              # Labelled evaluation cases (human-curated)
│   └── tests/
├── web/                    # React 19 + Vite operations dashboard
├── migrations/0001_init.sql
├── contracts/              # Frozen API and review schema contracts
├── docs/                   # Product, architecture, pipeline, eval, security, milestones, STATUS.md
├── scripts/check.ps1       # Local Windows verification script
├── docker-compose.yml
└── Makefile
```

## Prerequisites

- Rust (stable toolchain with `clippy`)
- Python 3.12+
- Node.js 22+ and `npm`
- Docker & Docker Compose (for PostgreSQL + `pgvector` and full stack)

## Local Setup

1. Copy the environment template and configure credentials:

```bash
cp .env.example .env
```

2. Start PostgreSQL (`pgvector`) or the full stack:

```bash
# Database only (applies migrations/0001_init.sql on first init)
docker compose up -d postgres

# Full stack (postgres, analyzer, core-api, core-worker, web)
docker compose --profile full up --build
```

3. Run services individually during local development:

```bash
# Core API (default 127.0.0.1:8080)
cargo run --manifest-path core/Cargo.toml -- api --bind 127.0.0.1:8080

# Core Worker
cargo run --manifest-path core/Cargo.toml -- worker

# Python Analyzer (port 8001)
cd analyzer && pip install -e ".[dev]" && uvicorn analyzer.app:app --port 8001

# Web Dashboard
cd web && npm ci && npm run dev
```

## Testing and Verification

All CI checks run via `.github/workflows/ci.yml` (and locally via `Makefile` or `scripts/check.ps1`):

```bash
# Rust
cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path core/Cargo.toml --all-targets

# Python analyzer & eval harness
cd analyzer && ruff check src tests && mypy src tests && pytest
ruff check eval/harness eval/tools eval/tests
PYTHONPATH=. mypy --strict eval/harness eval/tools eval/tests
PYTHONPATH=. pytest eval/tests

# Web
cd web && npm ci && npm run typecheck && npm run build
```

## Project Status

- **Code Milestones (M0–M6):** Implemented and passing CI across Rust (`12` tests), Python analyzer & eval (`28` tests), and Web (`tsc --noEmit` + `vite build`). See [docs/STATUS.md](./docs/STATUS.md).
- **Pending Human Gates:**
  - `eval/cases/` is intentionally empty; labelled evaluation cases and holdout runs (`E0`–`E5` ablation and threshold tuning) must be curated and executed by a human operator.
  - End-to-end live GitHub App webhook and crash-recovery verification against a live repository and PostgreSQL instance.

## Internal Documentation

Detailed design and contract documents live in [`docs/`](./docs/) and [`contracts/`](./contracts/).
