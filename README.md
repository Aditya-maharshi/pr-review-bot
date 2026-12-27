# PR Review Platform: build pack for Antigravity /swarm

A GitHub App that reviews pull requests and posts only findings it can defend, with accuracy measured on labelled cases.

| File | Contents |
|---|---|
| `AGENTS.md` | Rules for every agent |
| `docs/01-product.md` | Scope and targets |
| `docs/02-architecture.md` | Components and decisions |
| `docs/03-review-pipeline.md` | How a finding earns its way to GitHub |
| `docs/04-evaluation.md` | The core. Read all of it yourself |
| `docs/05-github-and-security.md` | App permissions, webhooks, hostile input |
| `docs/06-milestones.md` | Build order and gates |
| `docs/07-swarm-prompts.md` | Copy-paste prompts |
| `contracts/`, `migrations/` | Frozen interfaces and schema |

## Before the first prompt
1. Install Rust, Python 3.12+, Node 22+, Docker.
2. Copy everything, including `.agents/`, into an empty repo. `git init`, commit.
3. `cp .env.example .env`. Check the embedding dimension in `migrations/0001_init.sql` matches your embedding model before first migrate.
4. From M3: create a GitHub App, a test repo, and a webhook tunnel.
5. Run the prompts in `docs/07-swarm-prompts.md` in order.

## Your job
- Label the evaluation cases by hand. An agent that writes the answers and takes the test proves nothing.
- Keep the holdout set outside this repo and run it yourself.
