# Evaluation

## Cases
`eval/cases/<id>/`: `input.json` (ReviewInput), `expected.json` (`[{path,start_line,end_line,category,severity,description}]`), `meta.json` (source, licence, clean: bool).
- Buggy: a real PR that introduced a bug, found by tracing a later fix commit back to it.
- Clean: merged PRs with no known follow-up fix; expected list empty.
- Start with 30 buggy and 15 clean as the dev set; a separate holdout of at least 30, kept outside the repo.
- External check: public benchmarks such as ReviewBench or Martian's Code Review Bench. Read their licence and method first.

## Matching
Same path, line ranges within 3, and a judge call agrees it is the same issue. One expected item matches one finding. Spot-check 30 judge decisions by hand. An unmatched finding that is actually correct gets added to labels by you after review, for every configuration equally.

## Metrics
Precision, recall, F0.5 (favours precision), comments per PR, comments per clean PR, cost per PR, latency. Run 3 times and report the range. With this few cases, small differences are noise.

## Experiments (one change at a time)
| ID | Configuration |
|---|---|
| E0 | one general reviewer, diff only |
| E1 | + anchor and scope checks |
| E2 | + verifier |
| E3 | + repository context |
| E4a-d | + security / performance / architecture / testing, each alone |
| E5 | threshold tuned on dev |
Keep a step only if precision or recall improves beyond the spread without hurting the other or clean-PR noise much. Publish this table; it is the project's strongest result, including the steps that did not help.

## Output
`eval/results/<timestamp>.json` with git commit, models, prompt hashes, per-case matches and drop reasons.
