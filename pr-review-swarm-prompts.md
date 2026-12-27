# Prompts
New conversation per milestone. Swarms and eval runs both burn money or quota; keep them small.

## M0 (no swarm)
```
Read AGENTS.md, docs/, contracts/ and migrations/. Do M0 only: Cargo workspace,
analyzer/ and web/ skeletons, Compose (Postgres with pgvector), Makefile, CI,
Pydantic and Rust types from contracts/review.md, fake LLM and embedder.
Show the plan and wait.
```

## Header for M1 to M6
```
/swarm Do milestone <ID> from docs/06-milestones.md. Read AGENTS.md first.
At most 3 workers and 1 verifier, each editing worker in its own git worktree.
Each brief states files owned, files off limits, docs, done criteria.
Only the coordinator edits contracts, migrations and root files.
The verifier runs make check, uses the eval-integrity skill, and pastes real output.
No worker may write eval labels. Post the split and wait for my OK.
```

## Splits
**M1:** @harness: runner and metrics. @matcher: matching and judge. @baseline: single reviewer and `eval/tools/fetch_case.py` (diff and files into input.json, expected left empty).
**M2:** @filters: anchor, scope, dedupe. @verifier-pass: disprove call. @scoring: rank, cap, calibration table.
**M3:** @webhook: verify, dedupe, queue. @github: auth, fetch, post, reconcile. @worker: job lifecycle.
**M4:** @indexer: tree-sitter and symbols. @embed: `/v1/embed` and pgvector. @retrieve: context builder and `snapshot` command that rewrites case inputs.
**M5:** one specialist per worker, max 3 at once; coordinator runs experiments one at a time.
**M6:** @api, @web, @ops.

## Improving accuracy
```
Here is a dev-set result file. Group false positives and misses by cause.
Propose ONE general change, predict which metric moves, then run it against the same cases.
Do not mention any case's specifics in a prompt or rule. Report the result even if worse.
```

## Gate audit (new single agent)
```
Audit milestone <ID>. You did not write it. Find stubs, mock-only tests, leakage from
eval cases into prompts, and invariant violations. Change nothing.
```
