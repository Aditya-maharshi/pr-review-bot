use crate::indexer::CodeChunk;
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum IndexStoreError {
    #[error("index database error: {0}")]
    Db(String),
}

pub trait IndexStore: Send + Sync {
    /// Return map of path -> blob_sha currently indexed for incremental base-branch updates.
    fn indexed_blob_shas(
        &self,
        repo_id: i64,
    ) -> BoxFuture<'_, Result<HashMap<String, String>, IndexStoreError>>;

    /// Replace chunks for a single file path.
    fn replace_file_chunks<'a>(
        &'a self,
        repo_id: i64,
        path: &'a str,
        chunks: &'a [CodeChunk],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>>;

    /// Delete chunks for removed paths.
    fn delete_paths<'a>(
        &'a self,
        repo_id: i64,
        paths: &'a [String],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>>;

    fn find_definitions<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>>;

    fn find_references<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>>;

    fn find_similar<'a>(
        &'a self,
        repo_id: i64,
        query_embedding: &'a [f32],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>>;

    fn find_text_matches<'a>(
        &'a self,
        repo_id: i64,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>>;
}

fn format_pgvector(vec: &[f32]) -> String {
    let inner: Vec<String> = vec.iter().map(|v| format!("{v:.6}")).collect();
    format!("[{}]", inner.join(","))
}

pub struct PostgresIndexStore {
    pool: PgPool,
}

impl PostgresIndexStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn row_to_chunk(row: &sqlx::postgres::PgRow) -> Result<CodeChunk, IndexStoreError> {
    Ok(CodeChunk {
        path: row.try_get("path").map_err(|e| IndexStoreError::Db(e.to_string()))?,
        blob_sha: row
            .try_get("blob_sha")
            .map_err(|e| IndexStoreError::Db(e.to_string()))?,
        start_line: row
            .try_get::<i32, _>("start_line")
            .map_err(|e| IndexStoreError::Db(e.to_string()))? as u32,
        end_line: row
            .try_get::<i32, _>("end_line")
            .map_err(|e| IndexStoreError::Db(e.to_string()))? as u32,
        symbol: row
            .try_get("symbol")
            .map_err(|e| IndexStoreError::Db(e.to_string()))?,
        refs: row
            .try_get("refs")
            .map_err(|e| IndexStoreError::Db(e.to_string()))?,
        content: row
            .try_get("content")
            .map_err(|e| IndexStoreError::Db(e.to_string()))?,
        embedding: None,
    })
}

impl IndexStore for PostgresIndexStore {
    fn indexed_blob_shas(
        &self,
        repo_id: i64,
    ) -> BoxFuture<'_, Result<HashMap<String, String>, IndexStoreError>> {
        Box::pin(async move {
            let rows = sqlx::query(
                "SELECT DISTINCT path, blob_sha FROM code_chunks WHERE repo_id = $1",
            )
            .bind(repo_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| IndexStoreError::Db(e.to_string()))?;

            let mut map = HashMap::with_capacity(rows.len());
            for row in rows {
                let path: String = row
                    .try_get("path")
                    .map_err(|e| IndexStoreError::Db(e.to_string()))?;
                let sha: String = row
                    .try_get("blob_sha")
                    .map_err(|e| IndexStoreError::Db(e.to_string()))?;
                map.insert(path, sha);
            }
            Ok(map)
        })
    }

    fn replace_file_chunks<'a>(
        &'a self,
        repo_id: i64,
        path: &'a str,
        chunks: &'a [CodeChunk],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|e| IndexStoreError::Db(e.to_string()))?;

            sqlx::query("DELETE FROM code_chunks WHERE repo_id = $1 AND path = $2")
                .bind(repo_id)
                .bind(path)
                .execute(&mut *tx)
                .await
                .map_err(|e| IndexStoreError::Db(e.to_string()))?;

            for chunk in chunks {
                let vec_str = chunk.embedding.as_deref().map(format_pgvector);
                sqlx::query(
                    "INSERT INTO code_chunks \
                     (repo_id, path, blob_sha, start_line, end_line, symbol, refs, content, embedding) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::vector)",
                )
                .bind(repo_id)
                .bind(&chunk.path)
                .bind(&chunk.blob_sha)
                .bind(chunk.start_line as i32)
                .bind(chunk.end_line as i32)
                .bind(&chunk.symbol)
                .bind(&chunk.refs)
                .bind(&chunk.content)
                .bind(vec_str)
                .execute(&mut *tx)
                .await
                .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            }

            tx.commit()
                .await
                .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn delete_paths<'a>(
        &'a self,
        repo_id: i64,
        paths: &'a [String],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>> {
        Box::pin(async move {
            if paths.is_empty() {
                return Ok(());
            }
            sqlx::query("DELETE FROM code_chunks WHERE repo_id = $1 AND path = ANY($2)")
                .bind(repo_id)
                .bind(paths)
                .execute(&self.pool)
                .await
                .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            Ok(())
        })
    }

    fn find_definitions<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        Box::pin(async move {
            if symbols.is_empty() || limit == 0 {
                return Ok(vec![]);
            }
            let rows = sqlx::query(
                "SELECT path, blob_sha, start_line, end_line, symbol, refs, content \
                 FROM code_chunks \
                 WHERE repo_id = $1 AND symbol = ANY($2) \
                 LIMIT $3",
            )
            .bind(repo_id)
            .bind(symbols)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            rows.iter().map(row_to_chunk).collect()
        })
    }

    fn find_references<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        Box::pin(async move {
            if symbols.is_empty() || limit == 0 {
                return Ok(vec![]);
            }
            let rows = sqlx::query(
                "SELECT path, blob_sha, start_line, end_line, symbol, refs, content \
                 FROM code_chunks \
                 WHERE repo_id = $1 AND refs && $2 \
                 LIMIT $3",
            )
            .bind(repo_id)
            .bind(symbols)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            rows.iter().map(row_to_chunk).collect()
        })
    }

    fn find_similar<'a>(
        &'a self,
        repo_id: i64,
        query_embedding: &'a [f32],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        Box::pin(async move {
            if query_embedding.is_empty() || limit == 0 {
                return Ok(vec![]);
            }
            let vec_str = format_pgvector(query_embedding);
            let rows = sqlx::query(
                "SELECT path, blob_sha, start_line, end_line, symbol, refs, content \
                 FROM code_chunks \
                 WHERE repo_id = $1 AND embedding IS NOT NULL \
                 ORDER BY embedding <=> $2::vector \
                 LIMIT $3",
            )
            .bind(repo_id)
            .bind(vec_str)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            rows.iter().map(row_to_chunk).collect()
        })
    }

    fn find_text_matches<'a>(
        &'a self,
        repo_id: i64,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        Box::pin(async move {
            if query.trim().is_empty() || limit == 0 {
                return Ok(vec![]);
            }
            let rows = sqlx::query(
                "SELECT path, blob_sha, start_line, end_line, symbol, refs, content \
                 FROM code_chunks \
                 WHERE repo_id = $1 AND search @@ plainto_tsquery('simple', $2) \
                 LIMIT $3",
            )
            .bind(repo_id)
            .bind(query)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| IndexStoreError::Db(e.to_string()))?;
            rows.iter().map(row_to_chunk).collect()
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct InMemoryIndexStore {
    chunks: Arc<Mutex<HashMap<i64, Vec<CodeChunk>>>>,
}

impl InMemoryIndexStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}

impl IndexStore for InMemoryIndexStore {
    fn indexed_blob_shas(
        &self,
        repo_id: i64,
    ) -> BoxFuture<'_, Result<HashMap<String, String>, IndexStoreError>> {
        Box::pin(async move {
            let guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let mut map = HashMap::new();
            if let Some(list) = guard.get(&repo_id) {
                for c in list {
                    map.insert(c.path.clone(), c.blob_sha.clone());
                }
            }
            Ok(map)
        })
    }

    fn replace_file_chunks<'a>(
        &'a self,
        repo_id: i64,
        path: &'a str,
        chunks: &'a [CodeChunk],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>> {
        let path_owned = path.to_string();
        let chunks_owned = chunks.to_vec();
        Box::pin(async move {
            let mut guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let entry = guard.entry(repo_id).or_default();
            entry.retain(|c| c.path != path_owned);
            entry.extend(chunks_owned);
            Ok(())
        })
    }

    fn delete_paths<'a>(
        &'a self,
        repo_id: i64,
        paths: &'a [String],
    ) -> BoxFuture<'a, Result<(), IndexStoreError>> {
        let to_remove: HashSet<String> = paths.iter().cloned().collect();
        Box::pin(async move {
            let mut guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            if let Some(entry) = guard.get_mut(&repo_id) {
                entry.retain(|c| !to_remove.contains(&c.path));
            }
            Ok(())
        })
    }

    fn find_definitions<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        let sym_set: HashSet<String> = symbols.iter().cloned().collect();
        Box::pin(async move {
            let guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let mut out = Vec::new();
            if let Some(list) = guard.get(&repo_id) {
                for c in list {
                    if let Some(ref s) = c.symbol {
                        if sym_set.contains(s) {
                            out.push(c.clone());
                            if out.len() >= limit {
                                break;
                            }
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    fn find_references<'a>(
        &'a self,
        repo_id: i64,
        symbols: &'a [String],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        let sym_set: HashSet<String> = symbols.iter().cloned().collect();
        Box::pin(async move {
            let guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let mut out = Vec::new();
            if let Some(list) = guard.get(&repo_id) {
                for c in list {
                    if c.refs.iter().any(|r| sym_set.contains(r)) {
                        out.push(c.clone());
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    fn find_similar<'a>(
        &'a self,
        repo_id: i64,
        query_embedding: &'a [f32],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        let query = query_embedding.to_vec();
        Box::pin(async move {
            let guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let mut scored: Vec<(f32, CodeChunk)> = guard
                .get(&repo_id)
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    c.embedding
                        .as_deref()
                        .map(|emb| (cosine_similarity(&query, emb), c.clone()))
                })
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            Ok(scored.into_iter().take(limit).map(|(_, c)| c).collect())
        })
    }

    fn find_text_matches<'a>(
        &'a self,
        repo_id: i64,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<CodeChunk>, IndexStoreError>> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| t.len() >= 3)
            .collect();
        Box::pin(async move {
            let guard = self
                .chunks
                .lock()
                .map_err(|_| IndexStoreError::Db("mutex poisoned".to_string()))?;
            let mut out = Vec::new();
            if let Some(list) = guard.get(&repo_id) {
                for c in list {
                    let lower = c.content.to_lowercase();
                    if tokens.iter().any(|t| lower.contains(t)) {
                        out.push(c.clone());
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
            Ok(out)
        })
    }
}
