---
name: eval-integrity
description: Review any change to prompts, filters, thresholds, scoring, retrieval or the eval harness before it is accepted.
---
# Eval integrity review
1. Does any prompt or rule contain something specific to an eval case? Block.
2. Were cases, labels, matching rules or metric code changed together with the behaviour they measure? Block.
3. Are before and after from the same cases, model and run count?
4. Is the difference larger than the spread between repeated runs? If not, say "no measurable change".
5. Did precision, recall, comments on clean PRs, or cost get worse? State each.
Report only; do not fix.
