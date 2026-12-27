# Product
**User:** a developer or small team that wants a few trustworthy review comments, not a wall of noise.

## v1
Review on PR open and update; five reviewer roles plus aggregator; bug, security, performance, architecture, quality and test-gap findings; repo context; inline comments with optional suggested fix; severity and confidence score; dashboard with every finding, including dropped ones; accept/dismiss feedback; eval harness.

## Non-goals
Running code, auto-fixing or committing, GitLab, chat in PR threads, IDE plugin, billing, multiple organisations' logins.

## Targets (goals to test, not promises)
Precision >= 0.75 on the holdout set; no more than 1 comment on a typical clean PR; at most 8 inline comments on any PR. Set a recall target after the baseline is measured.

## Cut order
Dashboard polish, suggested fixes, specialist reviewers that show no gain. Never cut: evaluation, anchor checks, webhook verification.
