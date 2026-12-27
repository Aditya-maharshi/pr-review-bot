# Architecture
```mermaid
flowchart LR
  G[GitHub] -->|webhook| A[Rust: Axum]
  A --> Q[(PostgreSQL + pgvector)]
  W[Rust worker] --> Q
  W -->|diff, files| G
  W -->|/v1/embed, /v1/review| P[Python analyzer] --> L[LLM]
  W -->|one review| G
  U[React dashboard] --> A
  E[eval harness] --> P
```
| Part | Owns |
|---|---|
| Rust | Webhooks, job queue, GitHub auth, indexing, retrieval, posting, API |
| Python | Reviewers, filtering, verification, scoring. Stateless |
| Postgres | Jobs, findings, feedback, code index |

## Decisions
1. **All review logic sits behind one Python function**, `review(ReviewInput) -> ReviewOutput`. Production and evaluation call the same code, without needing GitHub to test it.
2. **Postgres is the queue** (`SKIP LOCKED` with a lease). No Redis.
3. **Retrieval is hybrid:** definitions and references of changed symbols first, then vector neighbours, then text search, within a token budget. Similarity alone often misses the caller that matters.
4. **Chunk by syntax** with tree-sitter (start with Rust, Python, TypeScript); other files by line window.
5. **Index the base branch incrementally** by file blob sha; overlay changed files from the PR head in memory.
6. **Specialists must earn their place** in an ablation run. Five prompts cost more and can add duplicates and noise.
7. **Test coverage:** v1 flags changed behaviour with no related test change. Real coverage comes later from reports uploaded by the repo's own CI.

## Not now
Redis, agent frameworks, a separate vector database, Kubernetes, fine-tuning.
