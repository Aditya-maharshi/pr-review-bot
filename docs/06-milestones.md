# Milestones
| ID | Delivers | Mode | Gate (you verify) |
|---|---|---|---|
| M0 | Scaffold, schema, contract types, fake LLM | single | `make check` |
| M1 | Eval harness, case fetch tool, E0 baseline | swarm | you label cases; `make eval` produces a baseline |
| M2 | Anchor, scope, dedupe, verifier, scoring (E1, E2) | swarm | ablation table with 3 runs each |
| M3 | GitHub App: webhook, queue, diff, post | swarm | real review on test repo; kill worker mid-job, one review only |
| M4 | Indexing and retrieval (E3) | swarm | measured effect recorded, kept or removed |
| M5 | Specialists and threshold (E4, E5) | swarm | each kept or removed on evidence; holdout run by you |
| M6 | Dashboard, feedback, deploy | swarm | install on a real repo of yours |

M1 before any GitHub work: without a measurement you cannot tell if later changes help.
