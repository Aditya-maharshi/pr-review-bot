use crate::contracts::DiffFile;
use std::collections::HashSet;
use std::path::Path;
use tree_sitter::{Node, Parser};

pub const MAX_INDEXABLE_BYTES: usize = 200_000;
const FALLBACK_WINDOW_LINES: usize = 60;
const FALLBACK_OVERLAP_LINES: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct CodeChunk {
    pub path: String,
    pub blob_sha: String,
    pub start_line: u32,
    pub end_line: u32,
    pub symbol: Option<String>,
    pub refs: Vec<String>,
    pub content: String,
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Python,
    TypeScript,
    Tsx,
    Other,
}

fn detect_lang(path: &str) -> Lang {
    let lower = path.to_lowercase();
    if lower.ends_with(".rs") {
        Lang::Rust
    } else if lower.ends_with(".py") {
        Lang::Python
    } else if lower.ends_with(".tsx") {
        Lang::Tsx
    } else if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
        Lang::TypeScript
    } else {
        Lang::Other
    }
}

/// Validate a relative repository path against path traversal or absolute path attacks.
pub fn is_safe_repo_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') {
        return false;
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return false;
    }
    !p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)))
}

/// Chunk a file by syntax (tree-sitter for Rust, Python, TypeScript) or by line window.
pub fn chunk_file(path: &str, blob_sha: &str, content: &str) -> Vec<CodeChunk> {
    if !is_safe_repo_path(path) || content.is_empty() || content.len() > MAX_INDEXABLE_BYTES {
        return vec![];
    }

    let lang = detect_lang(path);
    if lang != Lang::Other {
        let syntax_chunks = chunk_with_tree_sitter(path, blob_sha, content, lang);
        if !syntax_chunks.is_empty() {
            return syntax_chunks;
        }
    }

    chunk_by_line_window(path, blob_sha, content)
}

fn chunk_with_tree_sitter(path: &str, blob_sha: &str, content: &str, lang: Lang) -> Vec<CodeChunk> {
    let mut parser = Parser::new();
    let set_res = match lang {
        Lang::Rust => parser.set_language(&tree_sitter_rust::LANGUAGE.into()),
        Lang::Python => parser.set_language(&tree_sitter_python::LANGUAGE.into()),
        Lang::TypeScript => parser.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        Lang::Tsx => parser.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into()),
        Lang::Other => return vec![],
    };
    if set_res.is_err() {
        return vec![];
    }

    let Some(tree) = parser.parse(content, None) else {
        return vec![];
    };

    let mut chunks = Vec::new();
    collect_syntax_chunks(tree.root_node(), content.as_bytes(), path, blob_sha, lang, &mut chunks);
    chunks
}

fn collect_syntax_chunks(
    node: Node<'_>,
    source: &[u8],
    path: &str,
    blob_sha: &str,
    lang: Lang,
    out: &mut Vec<CodeChunk>,
) {
    let kind = node.kind();
    let is_chunk_node = match lang {
        Lang::Rust => matches!(
            kind,
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "impl_item"
        ),
        Lang::Python => matches!(kind, "function_definition" | "class_definition"),
        Lang::TypeScript | Lang::Tsx => matches!(
            kind,
            "function_declaration"
                | "class_declaration"
                | "method_definition"
                | "interface_declaration"
                | "type_alias_declaration"
        ),
        Lang::Other => false,
    };

    if is_chunk_node {
        if let Ok(text) = node.utf8_text(source) {
            let symbol = extract_node_symbol(node, source, lang);
            let start_line = (node.start_position().row as u32) + 1;
            let end_line = (node.end_position().row as u32) + 1;
            let refs = extract_identifiers(text, symbol.as_deref());
            out.push(CodeChunk {
                path: path.to_string(),
                blob_sha: blob_sha.to_string(),
                start_line,
                end_line,
                symbol,
                refs,
                content: text.to_string(),
                embedding: None,
            });
        }
        // Recurse into class/impl bodies so individual methods are also indexed
        if matches!(kind, "impl_item" | "class_definition" | "class_declaration") {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_syntax_chunks(child, source, path, blob_sha, lang, out);
            }
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_syntax_chunks(child, source, path, blob_sha, lang, out);
    }
}

fn extract_node_symbol(node: Node<'_>, source: &[u8], lang: Lang) -> Option<String> {
    if let Some(name_node) = node.child_by_field_name("name") {
        if let Ok(text) = name_node.utf8_text(source) {
            return Some(text.to_string());
        }
    }
    if lang == Lang::Rust && node.kind() == "impl_item" {
        if let Some(ty_node) = node.child_by_field_name("type") {
            if let Ok(text) = ty_node.utf8_text(source) {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn chunk_by_line_window(path: &str, blob_sha: &str, content: &str) -> Vec<CodeChunk> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return vec![];
    }

    let mut chunks = Vec::new();
    let step = FALLBACK_WINDOW_LINES.saturating_sub(FALLBACK_OVERLAP_LINES).max(1);
    let mut start = 0usize;

    while start < lines.len() {
        let end = (start + FALLBACK_WINDOW_LINES).min(lines.len());
        let text = lines[start..end].join("\n");
        let refs = extract_identifiers(&text, None);
        chunks.push(CodeChunk {
            path: path.to_string(),
            blob_sha: blob_sha.to_string(),
            start_line: (start as u32) + 1,
            end_line: end as u32,
            symbol: None,
            refs,
            content: text,
            embedding: None,
        });
        if end == lines.len() {
            break;
        }
        start += step;
    }

    chunks
}

const STOPWORDS: &[&str] = &[
    "self", "Self", "true", "false", "None", "Some", "Result", "Option", "String", "Vec", "pub",
    "fn", "let", "mut", "const", "struct", "enum", "impl", "trait", "match", "return", "async",
    "await", "def", "class", "import", "from", "pass", "elif", "else", "for", "while", "with",
    "try", "except", "raise", "yield", "lambda", "function", "export", "interface", "type",
    "number", "string", "boolean", "void", "null", "undefined", "this", "super", "new",
];

pub fn extract_identifiers(text: &str, exclude_symbol: Option<&str>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut current = String::new();

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            maybe_push_ident(&current, exclude_symbol, &mut seen, &mut out);
            current.clear();
        }
    }
    if !current.is_empty() {
        maybe_push_ident(&current, exclude_symbol, &mut seen, &mut out);
    }

    out.truncate(128);
    out
}

fn maybe_push_ident(
    token: &str,
    exclude_symbol: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if token.len() < 3 || token.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return;
    }
    if exclude_symbol == Some(token) || STOPWORDS.contains(&token) {
        return;
    }
    if seen.insert(token.to_string()) {
        out.push(token.to_string());
    }
}

/// Extract symbols touched or referenced in PR diff hunks.
pub fn extract_changed_symbols(files: &[DiffFile]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for file in files {
        // Parse added/removed lines from patch
        for line in file.patch.lines() {
            if (line.starts_with('+') && !line.starts_with("+++"))
                || (line.starts_with('-') && !line.starts_with("---"))
            {
                for ident in extract_identifiers(&line[1..], None) {
                    if seen.insert(ident.clone()) {
                        out.push(ident);
                    }
                }
            }
        }
        // Also extract top-level symbol names from new_content if provided
        if let Some(ref content) = file.new_content {
            for chunk in chunk_file(&file.path, "head", content) {
                if let Some(sym) = chunk.symbol {
                    if seen.insert(sym.clone()) {
                        out.push(sym);
                    }
                }
            }
        }
    }

    out.truncate(64);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_rust_python_and_typescript_by_syntax() {
        let rust_src = r#"
pub fn compute_total(items: &[i32]) -> i32 {
    helper_sum(items)
}

pub struct Cart {
    pub count: usize,
}
"#;
        let rust_chunks = chunk_file("src/cart.rs", "sha1", rust_src);
        let symbols: Vec<_> = rust_chunks.iter().filter_map(|c| c.symbol.as_deref()).collect();
        assert!(symbols.contains(&"compute_total"));
        assert!(symbols.contains(&"Cart"));
        assert!(rust_chunks[0].refs.contains(&"helper_sum".to_string()));

        let py_src = "def validate_token(raw):\n    return decode_jwt(raw)\n";
        let py_chunks = chunk_file("auth/tokens.py", "sha2", py_src);
        assert_eq!(py_chunks.len(), 1);
        assert_eq!(py_chunks[0].symbol.as_deref(), Some("validate_token"));
        assert!(py_chunks[0].refs.contains(&"decode_jwt".to_string()));

        let ts_src = "export function formatPrice(cents: number): string {\n  return toCurrency(cents);\n}\n";
        let ts_chunks = chunk_file("web/format.ts", "sha3", ts_src);
        assert_eq!(ts_chunks.len(), 1);
        assert_eq!(ts_chunks[0].symbol.as_deref(), Some("formatPrice"));
        assert!(ts_chunks[0].refs.contains(&"toCurrency".to_string()));
    }

    #[test]
    fn rejects_path_traversal_and_falls_back_to_line_windows() {
        assert!(!is_safe_repo_path("../etc/passwd"));
        assert!(!is_safe_repo_path("/abs/path.rs"));
        assert!(chunk_file("../escape.rs", "sha", "fn main() {}").is_empty());

        let md = (1..=130).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let chunks = chunk_file("docs/guide.md", "sha4", &md);
        assert!(chunks.len() >= 2);
        assert_eq!(chunks[0].start_line, 1);
        assert_eq!(chunks[0].end_line, 60);
    }
}
