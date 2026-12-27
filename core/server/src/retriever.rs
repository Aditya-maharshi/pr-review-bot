use crate::contracts::{ContextKind, ContextSnippet, DiffFile, ReviewInput};
use crate::embed::{embed_all, EmbedClient};
use crate::index_store::IndexStore;
use crate::indexer::{chunk_file, extract_changed_symbols, CodeChunk, MAX_INDEXABLE_BYTES};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const DEFAULT_TOKEN_BUDGET: usize = 4_000;
const CHARS_PER_TOKEN: usize = 4;

fn is_test_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.contains("/test/")
        || lower.starts_with("test/")
        || lower.ends_with("_test.py")
        || lower.ends_with("_test.rs")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
}

struct ContextAccumulator {
    char_budget: usize,
    used_chars: usize,
    seen_spans: HashSet<(String, u32, u32)>,
    snippets: Vec<ContextSnippet>,
}

impl ContextAccumulator {
    fn new(token_budget: usize) -> Self {
        Self {
            char_budget: token_budget.saturating_mul(CHARS_PER_TOKEN),
            used_chars: 0,
            seen_spans: HashSet::new(),
            snippets: Vec::new(),
        }
    }

    fn has_budget(&self) -> bool {
        self.used_chars < self.char_budget
    }

    fn push(&mut self, snippet: ContextSnippet) -> bool {
        let key = (snippet.path.clone(), snippet.start_line, snippet.end_line);
        if !self.seen_spans.insert(key) {
            return false;
        }
        let cost = snippet.text.len();
        if self.used_chars + cost > self.char_budget && !self.snippets.is_empty() {
            return false;
        }
        self.used_chars += cost;
        self.snippets.push(snippet);
        true
    }
}

/// Hybrid retrieval: definitions and references of changed symbols first, then tests,
/// then vector neighbours, then text search — strictly within `token_budget`.
/// Overlays changed PR head files in memory so stale base-branch chunks are excluded.
pub async fn build_context(
    repo_id: i64,
    files: &[DiffFile],
    base_rules: Option<(&str, &str)>,
    store: &dyn IndexStore,
    embedder: &dyn EmbedClient,
    token_budget: usize,
) -> Result<Vec<ContextSnippet>, String> {
    let mut acc = ContextAccumulator::new(token_budget);

    let changed_paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let symbols = extract_changed_symbols(files);

    // 1. Base-branch review rules (highest priority)
    if let Some((rules_path, rules_text)) = base_rules {
        let line_count = rules_text.lines().count().max(1) as u32;
        acc.push(ContextSnippet {
            path: rules_path.to_string(),
            start_line: 1,
            end_line: line_count,
            kind: ContextKind::Rules,
            text: rules_text.to_string(),
        });
    }

    // Helper to convert non-overlaid chunks into ContextSnippets
    let to_snippet = |chunk: CodeChunk, default_kind: ContextKind| -> Option<ContextSnippet> {
        // Overlay changed files from PR head in memory: skip stale base chunks for changed paths
        if changed_paths.contains(chunk.path.as_str()) {
            return None;
        }
        let kind = if is_test_path(&chunk.path) {
            ContextKind::Test
        } else {
            default_kind
        };
        Some(ContextSnippet {
            path: chunk.path,
            start_line: chunk.start_line,
            end_line: chunk.end_line,
            kind,
            text: chunk.content,
        })
    };

    // 2. Definitions of changed/referenced symbols
    if !symbols.is_empty() {
        let defs = store
            .find_definitions(repo_id, &symbols, 12)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in defs {
            if let Some(s) = to_snippet(chunk, ContextKind::Definition) {
                acc.push(s);
            }
        }

        // 3. References / callers (and related tests)
        let refs = store
            .find_references(repo_id, &symbols, 16)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in refs {
            if let Some(s) = to_snippet(chunk, ContextKind::Reference) {
                acc.push(s);
            }
        }
    }

    // 4. Vector neighbours of the diff summary
    let diff_query: String = files
        .iter()
        .map(|f| format!("{}\n{}", f.path, f.patch))
        .collect::<Vec<_>>()
        .join("\n");
    if !diff_query.trim().is_empty() && acc.has_budget() {
        let truncated: String = diff_query.chars().take(4_000).collect();
        if let Ok(vecs) = embed_all(embedder, &[truncated]).await {
            if let Some(qvec) = vecs.first() {
                if let Ok(neighbors) = store.find_similar(repo_id, qvec, 10).await {
                    for chunk in neighbors {
                        if let Some(s) = to_snippet(chunk, ContextKind::Similar) {
                            acc.push(s);
                        }
                    }
                }
            }
        }
    }

    // 5. Text search fallback
    if !symbols.is_empty() && acc.has_budget() {
        let text_query = symbols.iter().take(8).cloned().collect::<Vec<_>>().join(" ");
        if let Ok(matches) = store.find_text_matches(repo_id, &text_query, 8).await {
            for chunk in matches {
                if let Some(s) = to_snippet(chunk, ContextKind::Similar) {
                    acc.push(s);
                }
            }
        }
    }

    Ok(acc.snippets)
}

const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".venv", "dist", "__pycache__"];

/// Incrementally index a local repository directory into `store` (never follows symlinks).
pub async fn index_local_repo(
    repo_id: i64,
    repo_root: &Path,
    store: &dyn IndexStore,
    embedder: &dyn EmbedClient,
) -> Result<usize, String> {
    let existing = store
        .indexed_blob_shas(repo_id)
        .await
        .map_err(|e| e.to_string())?;
    let mut visited_paths = HashSet::new();
    let mut files_indexed = 0usize;

    let mut stack = vec![repo_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            // Security invariant: never follow symlinks
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(entry.path());
                }
                continue;
            }
            if !meta.is_file() || meta.len() as usize > MAX_INDEXABLE_BYTES {
                continue;
            }

            let entry_path = entry.path();
            let Ok(rel) = entry_path.strip_prefix(repo_root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let Ok(bytes) = fs::read(&entry_path) else {
                continue;
            };
            let Ok(content) = String::from_utf8(bytes) else {
                continue;
            };
            let blob_sha = hex::encode(Sha256::digest(content.as_bytes()));
            visited_paths.insert(rel_str.clone());

            if existing.get(&rel_str).map(String::as_str) == Some(blob_sha.as_str()) {
                continue;
            }

            let mut chunks = chunk_file(&rel_str, &blob_sha, &content);
            if chunks.is_empty() {
                continue;
            }

            let texts: Vec<String> = chunks.iter().map(|c| c.content.clone()).collect();
            let embeddings = embed_all(embedder, &texts)
                .await
                .map_err(|e| e.to_string())?;
            for (chunk, emb) in chunks.iter_mut().zip(embeddings) {
                chunk.embedding = Some(emb);
            }

            store
                .replace_file_chunks(repo_id, &rel_str, &chunks)
                .await
                .map_err(|e| e.to_string())?;
            files_indexed += 1;
        }
    }

    let removed: Vec<String> = existing
        .keys()
        .filter(|p| !visited_paths.contains(*p))
        .cloned()
        .collect();
    if !removed.is_empty() {
        store
            .delete_paths(repo_id, &removed)
            .await
            .map_err(|e| e.to_string())?;
    }

    Ok(files_indexed)
}

/// Rewrite `context` in every `input.json` inside `cases_dir` using hybrid retrieval.
/// Never touches `expected.json` or `meta.json`.
pub async fn snapshot_cases_dir(
    repo_id: i64,
    cases_dir: &Path,
    store: &dyn IndexStore,
    embedder: &dyn EmbedClient,
    token_budget: usize,
) -> Result<usize, String> {
    if !cases_dir.is_dir() {
        return Err(format!("cases_dir does not exist: {}", cases_dir.display()));
    }
    let mut updated = 0usize;
    for entry in fs::read_dir(cases_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.path().is_dir() {
            continue;
        }
        let input_path = entry.path().join("input.json");
        if !input_path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(&input_path).map_err(|e| e.to_string())?;
        let mut review_input: ReviewInput =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        review_input.context =
            build_context(repo_id, &review_input.files, None, store, embedder, token_budget)
                .await?;
        let serialized =
            serde_json::to_string_pretty(&review_input).map_err(|e| e.to_string())?;
        fs::write(&input_path, serialized).map_err(|e| e.to_string())?;
        updated += 1;
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embed::FakeEmbedClient;
    use crate::index_store::InMemoryIndexStore;

    #[tokio::test]
    async fn hybrid_retriever_prioritizes_definitions_callers_and_overlays_changed_files() {
        let store = InMemoryIndexStore::new();
        let embedder = FakeEmbedClient::new(16);

        // Index 3 files: a changed file, a helper definition file, and a caller/test file
        let mut def_chunks = chunk_file(
            "src/auth.rs",
            "sha-auth",
            "pub fn verify_session(tok: &str) -> bool { !tok.is_empty() }\n",
        );
        let mut ref_chunks = chunk_file(
            "tests/auth_test.rs",
            "sha-test",
            "fn test_login() { assert!(verify_session(\"ok\")); }\n",
        );
        let mut stale_chunks = chunk_file(
            "src/handler.rs",
            "sha-old",
            "pub fn handle() { verify_session(\"old\"); }\n",
        );

        for list in [&mut def_chunks, &mut ref_chunks, &mut stale_chunks] {
            let texts: Vec<String> = list.iter().map(|c| c.content.clone()).collect();
            let vecs = embed_all(&embedder, &texts).await.unwrap();
            for (c, v) in list.iter_mut().zip(vecs) {
                c.embedding = Some(v);
            }
        }

        store.replace_file_chunks(1, "src/auth.rs", &def_chunks).await.unwrap();
        store.replace_file_chunks(1, "tests/auth_test.rs", &ref_chunks).await.unwrap();
        store.replace_file_chunks(1, "src/handler.rs", &stale_chunks).await.unwrap();

        let pr_files = vec![DiffFile {
            path: "src/handler.rs".to_string(),
            status: "modified".to_string(),
            patch: "@@ -1 +1 @@\n-verify_session(\"old\")\n+verify_session(user_tok)".to_string(),
            new_content: None,
        }];

        let ctx = build_context(
            1,
            &pr_files,
            Some((".pr-review-rules.md", "Never ignore auth checks.")),
            &store,
            &embedder,
            DEFAULT_TOKEN_BUDGET,
        )
        .await
        .unwrap();

        // Rules first, then definition (src/auth.rs), then test caller (tests/auth_test.rs)
        // Stale src/handler.rs must be overlaid (excluded)!
        assert!(ctx.iter().all(|s| s.path != "src/handler.rs"));
        assert_eq!(ctx[0].kind, ContextKind::Rules);
        assert!(ctx.iter().any(|s| s.path == "src/auth.rs" && s.kind == ContextKind::Definition));
        assert!(ctx.iter().any(|s| s.path == "tests/auth_test.rs" && s.kind == ContextKind::Test));
    }
}
