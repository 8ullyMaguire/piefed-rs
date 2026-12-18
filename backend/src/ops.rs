//! Operational maintenance jobs exposed as CLI subcommands, mirroring
//! upstream `app/cli.py` v1.9.8 commands.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use sqlx::PgPool;

use crate::error::AppResult;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PurgeSummary {
    pub remote_rows_cleared: i64,
    pub orphans_found: i64,
    pub removed: i64,
    pub would_remove: Vec<String>,
}

fn collect_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn remove_empty_dirs(root: &Path) {
    fn recurse(root: &Path, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let children: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        for child in children {
            recurse(root, &child);
        }
        if dir != root {
            let empty = std::fs::read_dir(dir)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false);
            if empty {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
    if root.exists() {
        recurse(root, root);
    }
}

fn stored_path_variants(root: &Path, raw: &str) -> Vec<String> {
    let mut out = vec![raw.to_string()];
    let p = Path::new(raw);
    if p.is_absolute() {
        if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().to_string());
        }
    } else {
        // Relative stored paths in this port are `uploads/<name>` while the
        // CLI root is often an absolute path to that same directory.
        out.push(root.join(rel_to_root(root, p)).to_string_lossy().to_string());
        out.push(root.join(p).to_string_lossy().to_string());
    }
    out
}

fn rel_to_root(root: &Path, stored: &Path) -> PathBuf {
    if let Some(name) = root.file_name() {
        if let Ok(rest) = stored.strip_prefix(name) {
            return rest.to_path_buf();
        }
    }
    stored.to_path_buf()
}

/// `purge_remote_image_cache` from upstream `app/cli.py:1571-1607`.
///
/// Clears `path`/`thumbnail_path` on File rows whose `source_url` is a remote
/// URL (one not beginning with the local `server_prefix`), then removes files
/// under `root` that no File row still references. `dry_run` makes no changes
/// and records the would-be removals.
pub async fn purge_remote_image_cache(
    pool: &PgPool,
    root: &Path,
    server_prefix: &str,
    dry_run: bool,
) -> AppResult<PurgeSummary> {
    let mut out = PurgeSummary::default();
    // Upstream patterns: File.source_url.isnot(None), not like (prefix + '%'),
    // and either local path column set.
    let remote_rows: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM file
        WHERE source_url IS NOT NULL
          AND source_url NOT LIKE $1
          AND (path IS NOT NULL OR thumbnail_path IS NOT NULL)
        "#,
    )
    .bind(format!("{server_prefix}%"))
    .fetch_one(pool)
    .await?;
    out.remote_rows_cleared = remote_rows;
    if !dry_run {
        sqlx::query(
            r#"
            UPDATE file
            SET path = NULL, thumbnail_path = NULL
            WHERE source_url IS NOT NULL
              AND source_url NOT LIKE $1
              AND (path IS NOT NULL OR thumbnail_path IS NOT NULL)
            "#,
        )
        .bind(format!("{server_prefix}%"))
        .execute(pool)
        .await?;
    }

    // Every local path still referenced by a File row (path, thumbnail, or a
    // local source_url mapped into root).
    let rows: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        r#"
        SELECT path, thumbnail_path, source_url FROM file
        WHERE path IS NOT NULL OR thumbnail_path IS NOT NULL OR source_url IS NOT NULL
        "#,
    )
    .fetch_all(pool)
    .await?;
    let mut referenced: HashSet<String> = HashSet::new();
    let mut referenced_paths: HashSet<PathBuf> = HashSet::new();
    for (path, thumbnail, source_url) in rows {
        for value in [path.as_deref(), thumbnail.as_deref()].into_iter().flatten() {
            if !value.starts_with("http") {
                for variant in stored_path_variants(root, value) {
                    referenced.insert(variant);
                }
                let p = PathBuf::from(value);
                referenced_paths.insert(p.clone());
                if let Some(rel) = root.file_name().and_then(|_| {
                    Path::new(value)
                        .strip_prefix(root.file_name().unwrap_or_default())
                        .ok()
                }) {
                    referenced_paths.insert(root.join(rel));
                } else {
                    referenced_paths.insert(root.join(&p));
                }
            }
        }
        if let Some(url) = source_url {
            if let Some(rest) = url.strip_prefix(server_prefix) {
                // Upstream: `referenced.add('app/' + source_url[len(prefix):])`.
                referenced.insert(format!("uploads/{}", rest.trim_start_matches('/')));
                referenced.insert(format!("app/{}", rest.trim_start_matches('/')));
                referenced_paths.insert(root.join(rest.trim_start_matches('/')));
                referenced_paths.insert(root.join(format!("uploads/{}", rest.trim_start_matches('/'))));
            }
        }
    }

    let files = collect_files(root)
        .map_err(|e| crate::error::AppError::Internal(anyhow::anyhow!("scan {}: {e}", root.display())))?;
    let mut orphans = Vec::new();
    for file in files {
        let as_string = file.to_string_lossy().to_string();
        let rel = file
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let matched = referenced.contains(&as_string)
            || referenced.contains(&rel)
            || referenced_paths.contains(&file)
            || referenced.iter().any(|r| {
                let rp = Path::new(r);
                rp == file || root.join(rp) == file || rp.ends_with(&rel)
            });
        if !matched {
            orphans.push(file);
        }
    }
    out.orphans_found = orphans.len() as i64;
    for orphan in orphans {
        if dry_run {
            out.would_remove.push(orphan.to_string_lossy().to_string());
        } else {
            std::fs::remove_file(&orphan).map_err(|e| {
                crate::error::AppError::Internal(anyhow::anyhow!("remove {}: {e}", orphan.display()))
            })?;
            out.removed += 1;
        }
    }
    if !dry_run {
        remove_empty_dirs(root);
    }
    Ok(out)
}
