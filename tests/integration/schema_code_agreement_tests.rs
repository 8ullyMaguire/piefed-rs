//! The schema and the code must agree — in both directions.
//!
//! `docs/PARITY_MATRIX.md` §5 counted the tables the schema declares and the code does
//! not use. It was right about the method and stale about the numbers (39 against a
//! measurement of 24), because nothing re-derived them: a table gets wired, or a table
//! gets added, and the paragraph does not move.
//!
//! Two failures this file exists to catch, both of which really happened here:
//!
//! 1. **A schema table with no reader and no explanation.** Not a defect — it is how a
//!    port carries the schema for a feature it has not built — but it must be *declared*,
//!    so `docs/UNUSED_TABLES.md` names it with the upstream feature it belongs to.
//! 2. **A table named in SQL that the schema has never had.** That is the one that
//!    shipped: five alpha handlers — hide, mark-as-read, poll vote, post subscribe —
//!    wrote to `post_hide`, `post_read`, `poll_option`, `poll_vote` and
//!    `post_notification_subscription`. Every call failed against the real database while
//!    the port's own routes for the same operations worked, so nothing in the suite
//!    noticed: the tests exercised the other surface.
//!
//! Comments are stripped and string literals are kept, because the tables are named
//! inside SQL strings — and a comment *about* a bad name must not count as a use of it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Every table the migrations create.
fn schema_tables() -> BTreeSet<String> {
    let dir = repo_root().join("migrations");
    let mut out = BTreeSet::new();
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", dir.display(), e))
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "sql").unwrap_or(false))
        .collect();
    entries.sort();
    for path in entries {
        let text = std::fs::read_to_string(&path).expect("read migration");
        for line in text.lines() {
            let l = line.trim_start();
            let mut create = None;
            for prefix in ["CREATE TABLE IF NOT EXISTS ", "CREATE TABLE "] {
                if let Some(r) = l.strip_prefix(prefix) {
                    create = Some(r);
                    break;
                }
            }
            if let Some(rest) = create {
                let name = table_name_at(rest);
                if !name.is_empty() {
                    out.insert(name);
                }
                continue;
            }
            // Migrations apply in filename order, so a DROP is part of the net schema.
            // Without this the parser reported `community_favourite` as still-present
            // after the migration that removes it — a state no database has.
            for prefix in ["DROP TABLE IF EXISTS ", "DROP TABLE "] {
                if let Some(rest) = l.strip_prefix(prefix) {
                    let name = table_name_at(rest);
                    if !name.is_empty() {
                        out.remove(&name);
                    }
                }
            }
        }
    }
    out
}

fn table_name_at(rest: &str) -> String {
    rest.trim_start_matches(['"', '`'])
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Strips `//` and `/* */` comments, keeps string literals (the SQL lives in them).
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut in_string = false;
    let mut in_raw = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_raw {
            out.push(c);
            if c == '"' && i + 1 < bytes.len() && bytes[i + 1] == '#' {
                out.push('#');
                i += 2;
                in_raw = false;
                continue;
            }
            i += 1;
            continue;
        }
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == 'r' && i + 1 < bytes.len() && (bytes[i + 1] == '"' || bytes[i + 1] == '#') {
            in_raw = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < bytes.len() && bytes[i + 1] == '/' {
            while i < bytes.len() && bytes[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < bytes.len() && bytes[i + 1] == '*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == '*' && bytes[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn rust_sources() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![repo_root().join("backend").join("src")];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for e in entries.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                out.push((name, strip_comments(&std::fs::read_to_string(&p).expect("read src"))));
            }
        }
    }
    out.sort();
    out
}

/// Tables named in real SQL (`FROM`/`INTO`/`UPDATE`/`JOIN <name>`), per file.
fn sql_tables() -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let mut out = std::collections::BTreeMap::new();
    for (file, text) in rust_sources() {
        let key = |re: &str| {
            // Deliberately hand-rolled rather than regex: the crate has no regex dep in
            // this target, and the shape is narrow.
            let needles = [format!("{re} "), format!("{re}\n"), format!("{re}\t")];
            let mut found = BTreeSet::new();
            for needle in needles {
                let mut from = 0;
                while let Some(pos) = text[from..].find(&needle) {
                    let at = from + pos + needle.len();
                    // Table names are frequently quoted (`FROM "user"`), so skip the
                    // opening quote before reading the identifier — without this the
                    // scanner stopped on the quote and every quoted table looked unused.
                    let name: String = text[at..]
                        .trim_start_matches(['"', '`', ' '])
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    let name = name.trim_matches('"').to_ascii_lowercase();
                    if !name.is_empty() {
                        found.insert(name);
                    }
                    from = at;
                }
            }
            found
        };
        let mut set = BTreeSet::new();
        for kw in ["FROM", "INTO", "UPDATE", "JOIN", "from", "into", "update", "join"] {
            set.extend(key(kw));
        }
        out.insert(file, set);
    }
    out
}

fn ledger_tables() -> BTreeSet<String> {
    let path = repo_root().join("docs").join("UNUSED_TABLES.md");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", path.display(), e));
    let mut out = BTreeSet::new();
    for line in text.lines() {
        if !line.starts_with('|') {
            continue;
        }
        if let Some(start) = line.find('`') {
            if let Some(end) = line[start + 1..].find('`') {
                out.insert(line[start + 1..start + 1 + end].to_ascii_lowercase());
            }
        }
    }
    out
}

#[test]
fn every_schema_table_is_used_or_declared() {
    let schema = schema_tables();
    assert!(
        schema.len() > 70,
        "read {} tables from the migrations — the parser stopped finding them",
        schema.len()
    );

    let used: BTreeSet<String> = sql_tables().into_values().flatten().collect();
    let declared = ledger_tables();
    assert!(
        declared.len() > 15,
        "the ledger parsed to {} rows — it is the half that carries the reasons",
        declared.len()
    );

    let undeclared: Vec<&String> = schema
        .iter()
        .filter(|t| !used.contains(*t) && !declared.contains(*t))
        .collect();
    assert!(
        undeclared.is_empty(),
        "these tables are in the schema, used by no SQL, and named in no ledger row — \
         give each a reader/writer or a line in docs/UNUSED_TABLES.md saying which \
         upstream feature it is waiting for: {:?}",
        undeclared
    );
}

#[test]
fn every_table_named_in_sql_exists() {
    let schema = schema_tables();
    // Words that follow FROM/INTO/UPDATE/JOIN without being tables.
    let not_tables: BTreeSet<&str> = [
        "select", "where", "set", "values", "only", "lateral", "a", "the", "now", "this",
        "those", "it", "its", "an", "and", "or", "not", "exists", "each", "jsonb",
    ]
    .into_iter()
    .collect();

    let mut broken: Vec<String> = Vec::new();
    for (file, tables) in sql_tables() {
        for t in tables {
            if not_tables.contains(t.as_str()) {
                continue;
            }
            // Only judge names that look like this schema's tables (snake_case, and a
            // word the file uses as a table in a statement). A CTE or an alias is not a
            // table and is not in the schema — this check is deliberately narrow so it
            // reports only what it can prove.
            if t.len() < 3 || !t.contains('_') {
                continue;
            }
            if !schema.contains(&t) {
                broken.push(format!("{}: {}", file, t));
            }
        }
    }
    broken.sort();
    broken.dedup();
    assert!(
        broken.is_empty(),
        "SQL names tables this schema has never had — every call to these fails against \
         the real database: {:?}",
        broken
    );
}
