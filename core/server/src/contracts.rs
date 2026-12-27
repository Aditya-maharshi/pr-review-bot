use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextKind {
    Definition,
    Reference,
    Similar,
    Test,
    Rules,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    pub patch: String,
    pub new_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSnippet {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub kind: ContextKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewConfig {
    pub reviewers: Vec<String>,
    pub threshold: f32,
    pub max_comments: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewInput {
    pub case_or_job_id: String,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub head_sha: String,
    pub files: Vec<DiffFile>,
    pub context: Vec<ContextSnippet>,
    pub config: ReviewConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Bug,
    Security,
    Performance,
    Architecture,
    Testing,
    Quality,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Confirmed,
    Uncertain,
    Refuted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Post,
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    Schema,
    AnchorNotFound,
    OutOfScope,
    Duplicate,
    Refuted,
    BelowThreshold,
    Style,
    OverCap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub reviewer: String,
    pub category: Category,
    pub severity: Severity,
    pub path: String,
    pub anchor_text: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub title: String,
    pub explanation: String,
    pub failure_scenario: String,
    pub suggestion: Option<String>,
    pub verdict: Option<Verdict>,
    pub score: f32,
    pub fingerprint: String,
    pub outcome: Outcome,
    pub drop_reason: Option<DropReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub calls: u32,
    #[serde(default)]
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewOutput {
    pub findings: Vec<Finding>,
    pub skipped_files: Vec<SkippedFile>,
    pub usage: Usage,
    pub prompt_hashes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedRequest {
    pub texts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbedResponse {
    pub vectors: Vec<Vec<f32>>,
    pub model: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_input_and_output_round_trip() {
        let input = ReviewInput {
            case_or_job_id: "job-123".to_string(),
            repo: "org/repo".to_string(),
            title: "Fix retry loop".to_string(),
            body: "Avoid infinite loop on 503".to_string(),
            head_sha: "abc123def".to_string(),
            files: vec![DiffFile {
                path: "src/client.rs".to_string(),
                status: "modified".to_string(),
                patch: "@@ -1,3 +1,4 @@\n+retry += 1;".to_string(),
                new_content: Some("fn run() { retry += 1; }".to_string()),
            }],
            context: vec![ContextSnippet {
                path: "src/lib.rs".to_string(),
                start_line: 10,
                end_line: 20,
                kind: ContextKind::Definition,
                text: "const MAX_RETRIES: u32 = 3;".to_string(),
            }],
            config: ReviewConfig {
                reviewers: vec!["general".to_string()],
                threshold: 0.5,
                max_comments: 8,
            },
        };

        let json = serde_json::to_string(&input).unwrap();
        let decoded: ReviewInput = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, input);

        let mut prompt_hashes = BTreeMap::new();
        prompt_hashes.insert("general".to_string(), "sha256:deadbeef".to_string());

        let output = ReviewOutput {
            findings: vec![Finding {
                reviewer: "general".to_string(),
                category: Category::Bug,
                severity: Severity::High,
                path: "src/client.rs".to_string(),
                anchor_text: "retry += 1;".to_string(),
                start_line: Some(2),
                end_line: Some(2),
                title: "Counter increments without bound".to_string(),
                explanation: "No upper bound check is performed.".to_string(),
                failure_scenario: "Transient 503 responses spin forever.".to_string(),
                suggestion: None,
                verdict: Some(Verdict::Confirmed),
                score: 0.85,
                fingerprint: "fp-1".to_string(),
                outcome: Outcome::Post,
                drop_reason: None,
            }],
            skipped_files: vec![SkippedFile {
                path: "Cargo.lock".to_string(),
                reason: "lockfile".to_string(),
            }],
            usage: Usage {
                input_tokens: 120,
                output_tokens: 45,
                calls: 1,
                failures: vec![],
            },
            prompt_hashes,
        };

        let out_json = serde_json::to_string(&output).unwrap();
        let decoded_out: ReviewOutput = serde_json::from_str(&out_json).unwrap();
        assert_eq!(decoded_out, output);
    }

    #[test]
    fn embed_round_trip() {
        let req = EmbedRequest {
            texts: vec!["fn main() {}".to_string()],
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back: EmbedRequest = serde_json::from_str(&req_json).unwrap();
        assert_eq!(req_back, req);

        let resp = EmbedResponse {
            vectors: vec![vec![0.1, 0.2, 0.3]],
            model: "fake-embed-v1".to_string(),
        };
        let resp_json = serde_json::to_string(&resp).unwrap();
        let resp_back: EmbedResponse = serde_json::from_str(&resp_json).unwrap();
        assert_eq!(resp_back, resp);
    }
}
