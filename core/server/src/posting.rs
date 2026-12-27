use crate::contracts::{Category, DiffFile, Finding, Outcome, Severity};
use crate::github::InlineComment;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub fn job_marker(job_id: Uuid) -> String {
    format!("<!-- prr:{job_id} -->")
}

/// Extract all valid RIGHT-side line numbers per file path from unified diff patches.
pub fn valid_diff_lines(files: &[DiffFile]) -> HashMap<String, HashSet<u32>> {
    let mut map = HashMap::new();
    for file in files {
        let mut lines = HashSet::new();
        let mut cur_right: Option<u32> = None;

        for raw in file.patch.lines() {
            if let Some(rest) = raw.strip_prefix("@@ ") {
                if let Some(plus_part) = rest.split(" +").nth(1) {
                    let num_str = plus_part
                        .split([',', ' '])
                        .next()
                        .unwrap_or("");
                    if let Ok(start) = num_str.parse::<u32>() {
                        cur_right = Some(start);
                        continue;
                    }
                }
            }
            let Some(line_no) = cur_right else {
                continue;
            };
            if raw.starts_with("\\ No newline") || (raw.starts_with('-') && !raw.starts_with("---")) {
                continue;
            }
            if (raw.starts_with('+') && !raw.starts_with("+++")) || raw.starts_with(' ') {
                lines.insert(line_no);
                cur_right = Some(line_no.saturating_add(1));
            }
        }
        map.insert(file.path.clone(), lines);
    }
    map
}

fn severity_label(s: &Severity) -> &'static str {
    match s {
        Severity::Critical => "critical",
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}

fn category_label(c: &Category) -> &'static str {
    match c {
        Category::Bug => "bug",
        Category::Security => "security",
        Category::Performance => "performance",
        Category::Architecture => "architecture",
        Category::Testing => "testing",
        Category::Quality => "quality",
    }
}

/// Show "high / medium" in GitHub, never a raw percentage (docs/03-review-pipeline.md).
pub fn confidence_label(score: f32) -> &'static str {
    if score >= 0.75 {
        "high"
    } else if score >= 0.50 {
        "medium"
    } else {
        "low"
    }
}

pub fn format_inline_comment_body(finding: &Finding) -> String {
    let mut body = format!(
        "**[{} | {} | confidence: {}]** {}\n\n{}\n\n**Failure scenario:** {}",
        severity_label(&finding.severity),
        category_label(&finding.category),
        confidence_label(finding.score),
        finding.title,
        finding.explanation,
        finding.failure_scenario,
    );
    if let Some(suggestion) = finding.suggestion.as_deref().map(str::trim) {
        if !suggestion.is_empty() && finding.start_line.is_some() {
            body.push_str("\n\n```suggestion\n");
            body.push_str(suggestion);
            body.push_str("\n```");
        }
    }
    body
}

/// Build validated inline comments from postable findings, filtering out any
/// fingerprint already posted on this PR and any line not present on the RIGHT side of the diff.
/// Returns (inline_comments, posted_finding_indices).
pub fn build_validated_comments(
    findings: &[Finding],
    files: &[DiffFile],
    already_posted_fps: &HashSet<String>,
) -> (Vec<InlineComment>, HashSet<usize>) {
    let diff_lines = valid_diff_lines(files);
    let mut comments = Vec::new();
    let mut posted_indices = HashSet::new();
    let mut seen_fps = already_posted_fps.clone();

    for (idx, finding) in findings.iter().enumerate() {
        if finding.outcome != Outcome::Post {
            continue;
        }
        if !seen_fps.insert(finding.fingerprint.clone()) {
            continue;
        }
        let Some(line) = finding.end_line.or(finding.start_line) else {
            continue;
        };
        let Some(valid_set) = diff_lines.get(&finding.path) else {
            continue;
        };
        if !valid_set.contains(&line) {
            continue;
        }
        comments.push(InlineComment {
            path: finding.path.clone(),
            line,
            side: "RIGHT",
            body: format_inline_comment_body(finding),
        });
        posted_indices.insert(idx);
    }

    (comments, posted_indices)
}

pub fn format_review_summary_body(job_id: Uuid, comment_count: usize) -> String {
    format!(
        "Automated review completed with {} inline comment(s).\n\n{}",
        comment_count,
        job_marker(job_id)
    )
}
