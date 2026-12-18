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

/// CTE names named by `WITH [RECURSIVE] name AS (` are query-local aliases,
/// not schema tables. PostgreSQL requires the recursive keyword for the
/// ancestor walks in `tag.rs`, and the scanner's `FROM <name>` rule cannot tell
/// the two apart without this list.
fn cte_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for marker in ["WITH RECURSIVE", "WITH ", "with recursive", "with "] {
        let mut from = 0;
        while let Some(pos) = text[from..].find(marker) {
            let mut rest = &text[from + pos + marker.len()..];
            loop {
                rest = rest.trim_start();
                if rest.starts_with('(') {
                    break; // WITH ( ... ) query modifier, not a CTE list
                }
                let name: String = rest
                    .trim_start_matches(['"', '`'])
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if name.is_empty() {
                    break;
                }
                let after = &rest[name.len()..];
                if let Some(as_at) = after.find(" AS ") {
                    let between = &after[..as_at];
                    if between.trim().is_empty() {
                        out.insert(name.to_ascii_lowercase());
                        rest = &after[as_at + 4..];
                        rest = rest.trim_start();
                        if rest.starts_with('(') {
                            // skip balanced parens of the CTE body
                            let mut depth = 0i32;
                            let mut end = 0;
                            for (i, ch) in rest.char_indices() {
                                match ch {
                                    '(' => depth += 1,
                                    ')' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            end = i + 1;
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if end == 0 {
                                break;
                            }
                            rest = rest[end..].trim_start();
                            if let Some(after_comma) = rest.strip_prefix(',') {
                                rest = after_comma;
                                continue;
                            }
                        }
                    }
                }
                break;
            }
            from = from + pos + marker.len();
        }
    }
    out
}

/// Tables named in real SQL (`FROM`/`INTO`/`UPDATE`/`JOIN <name>`), per file.
fn sql_tables() -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let mut out = std::collections::BTreeMap::new();
    for (file, text) in rust_sources() {
        let ctes = cte_names(&text);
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
                    if !name.is_empty() && !ctes.contains(&name) {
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
        // A set-returning function, not a table. `generate_series` is how the voting
        // pattern series gets its 24 hours including the empty ones (profile.rs).
        "generate_series",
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

// ---------------------------------------------------------------------------
// The same agreement one level down: columns
// ---------------------------------------------------------------------------
//
// The check above shipped a fix for five handlers writing to tables that did not exist. This is
// that failure one level lower, and it is live: the community ban panel selected `cb.id` and
// `cb.banned_by_id` from `community_ban` — a table whose key is `(user_id, community_id)` and
// whose actor column is `initiator_id`, so it has neither — and inserted `banned_by_id`. Both of
// its verbs answered `500 Database error` to a moderator. Nothing noticed, for the same reason as
// before: the tests exercised other surfaces, and a column name is not a table name.
//
// Deliberately narrow, so that only what it can prove is reported:
//
//  * `alias.column` is judged only when the SAME string literal aliases that table with
//    `FROM`/`JOIN`/`UPDATE`, so a word like `u.id` in another context is not a finding.
//  * Bare column names are judged only in `INSERT INTO t (…)` and in `UPDATE t SET c = …`,
//    where the table is explicit and the names are not ambiguous.
//  * A name is skipped when the table is not one the schema declares (a CTE, a `VALUES`
//    list, a function returning a set).

/// Every column the migrations declare, per table.
fn schema_columns() -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let dir = repo_root().join("migrations");
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", dir.display(), e))
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "sql").unwrap_or(false))
        .collect();
    entries.sort();

    let constraints = [
        "PRIMARY", "FOREIGN", "UNIQUE", "CONSTRAINT", "CHECK", "EXCLUDE", "LIKE",
    ];
    let mut out: std::collections::BTreeMap<String, BTreeSet<String>> = Default::default();
    for path in entries {
        let text = std::fs::read_to_string(&path).expect("read migration");
        let mut open: Option<String> = None;
        let mut altered: Option<String> = None;
        for line in text.lines() {
            let l = line.trim();
            let mut created = None;
            for prefix in ["CREATE TABLE IF NOT EXISTS ", "CREATE TABLE "] {
                if let Some(rest) = l.strip_prefix(prefix) {
                    created = Some(table_name_at(rest));
                    break;
                }
            }
            if let Some(name) = created {
                out.entry(name.clone()).or_default();
                open = Some(name);
                continue;
            }
            if let Some(table) = open.clone() {
                if l.starts_with(')') {
                    open = None;
                    continue;
                }
                if l.is_empty() {
                    continue;
                }
                let head = l.split_whitespace().next().unwrap_or("");
                if head.is_empty() || constraints.contains(&head.to_ascii_uppercase().as_str()) {
                    continue;
                }
                let col = head
                    .trim_matches(|c| c == '"' || c == ',' || c == '(')
                    .to_ascii_lowercase();
                if !col.is_empty() {
                    out.get_mut(&table).expect("entry").insert(col);
                }
            }
            // `ALTER TABLE t` … `ADD COLUMN [IF NOT EXISTS] c` — the migration file writes the
            // table and its added columns on separate lines, so the ALTER has to stay open until
            // the statement ends. Without this, every column a later migration adds reads as
            // missing, and the check cries wolf on working code.
            let low = l.to_ascii_lowercase();
            if let Some(pos) = low.find("alter table ") {
                let after = &l[pos + "alter table ".len()..];
                let table = after
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                altered = Some(table);
            }
            if let Some(table) = altered.clone() {
                if let Some(apos) = low.find("add column ") {
                    let mut rest = &l[apos + "add column ".len()..];
                    if rest.to_ascii_lowercase().starts_with("if not exists ") {
                        rest = &rest["if not exists ".len()..];
                    }
                    let col = rest
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')')
                        .to_ascii_lowercase();
                    if !col.is_empty() {
                        out.entry(table.clone()).or_default().insert(col);
                    }
                }
                // A later migration can RENAME a column the base schema declared — the live
                // `read_posts` column is `read_post_id` because migration 013 renamed it — so the
                // net schema is not the base file's, and a check that reads only the base file
                // reports working code as broken.
                if let Some(rpos) = low.find("rename column ") {
                    let after = &l[rpos + "rename column ".len()..];
                    let mut parts = after.split_whitespace();
                    let from = parts
                        .next()
                        .unwrap_or("")
                        .trim_matches('"')
                        .to_ascii_lowercase();
                    let to = parts
                        .nth(1)
                        .unwrap_or("")
                        .trim_matches(|c| c == '"' || c == ';' || c == ',')
                        .to_ascii_lowercase();
                    if !from.is_empty() && !to.is_empty() {
                        if let Some(set) = out.get_mut(&table) {
                            set.remove(&from);
                            set.insert(to);
                        }
                    }
                }
                if l.ends_with(';') {
                    altered = None;
                }
            }
        }
    }
    out
}

/// The SQL string literals in a file: one statement's worth of text, scoped to itself.
fn sql_strings(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == 'r' && i + 1 < chars.len() && (chars[i + 1] == '"' || chars[i + 1] == '#') {
            let mut hashes = 0;
            let mut j = i + 1;
            while j < chars.len() && chars[j] == '#' {
                hashes += 1;
                j += 1;
            }
            if j < chars.len() && chars[j] == '"' {
                let mut k = j + 1;
                let mut body = String::new();
                loop {
                    if k >= chars.len() {
                        break;
                    }
                    if chars[k] == '"'
                        && k + hashes < chars.len()
                        && chars[k + 1..k + 1 + hashes].iter().all(|c| *c == '#')
                    {
                        break;
                    }
                    body.push(chars[k]);
                    k += 1;
                }
                out.push(body);
                i = k + 1 + hashes;
                continue;
            }
        }
        if chars[i] == '"' {
            let mut k = i + 1;
            let mut body = String::new();
            while k < chars.len() {
                if chars[k] == '\\' && k + 1 < chars.len() {
                    body.push(chars[k + 1]);
                    k += 2;
                    continue;
                }
                if chars[k] == '"' {
                    break;
                }
                body.push(chars[k]);
                k += 1;
            }
            out.push(body);
            i = k + 1;
            continue;
        }
        i += 1;
    }
    out
}

/// The identifier words of a fragment, keeping `alias.column` as one word.
fn sql_words(sql: &str) -> Vec<String> {
    sql.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty() && *w != ".")
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

const NOT_AN_ALIAS: [&str; 26] = [
    "where", "set", "on", "using", "and", "or", "order", "group", "limit", "as", "join", "left",
    "right", "inner", "outer", "cross", "values", "returning", "select", "offset", "union", "do",
    "only", "lateral", "if", "not",
];

/// `alias.column`, where the same literal declares the alias, must exist on that table.
#[test]
fn every_alias_qualified_column_exists_on_its_table() {
    let columns = schema_columns();
    let mut broken: Vec<String> = Vec::new();
    for (file, text) in rust_sources() {
        for sql in sql_strings(&text) {
            let words = sql_words(&sql);
            let mut aliases: std::collections::BTreeMap<String, String> = Default::default();
            for (i, w) in words.iter().enumerate() {
                if !(w == "from" || w == "join" || w == "update") {
                    continue;
                }
                let mut j = i + 1;
                while j < words.len() && NOT_AN_ALIAS.contains(&words[j].as_str()) {
                    j += 1;
                }
                let table = match words.get(j) {
                    Some(t) => t.clone(),
                    None => continue,
                };
                if !columns.contains_key(&table) {
                    continue; // a CTE, a set-returning call, a `VALUES` list
                }
                let k = j + 1;
                let alias = match words.get(k) {
                    Some(c) if c == "as" => words.get(k + 1).cloned(),
                    Some(c) => Some(c.clone()),
                    None => None,
                };
                if let Some(a) = alias {
                    if !NOT_AN_ALIAS.contains(&a.as_str()) && !a.starts_with('$') {
                        aliases.insert(a, table);
                    }
                }
            }
            if aliases.is_empty() {
                continue;
            }
            for w in &words {
                let (a, c) = match w.split_once('.') {
                    Some(pair) => pair,
                    None => continue,
                };
                let table = match aliases.get(a) {
                    Some(t) => t,
                    None => continue,
                };
                if c.is_empty() {
                    continue;
                }
                let known = columns.get(table).expect("table came from the map");
                if !known.contains(c) {
                    broken.push(format!(
                        "{}: `{}.{}` — {} has no column `{}`",
                        file, a, c, table, c
                    ));
                }
            }
        }
    }
    broken.sort();
    broken.dedup();
    assert!(
        broken.is_empty(),
        "SQL reads columns these tables do not have, so every call to these statements fails \
         against the real database: {:#?}",
        broken
    );
}

/// Bare column names in `INSERT INTO t (…)` and `UPDATE t SET c = …` must exist on `t`.
#[test]
fn every_column_written_by_an_insert_or_update_exists_on_its_table() {
    let columns = schema_columns();
    let mut broken: Vec<String> = Vec::new();
    for (file, text) in rust_sources() {
        for sql in sql_strings(&text) {
            let low = sql.to_ascii_lowercase();
            for (verb, key) in [("insert into ", "insert into "), ("update ", "update ")] {
                let _ = verb;
                let mut from = 0usize;
                while let Some(pos) = low[from..].find(key) {
                    let at = from + pos;
                    let tail = &sql[at + key.len()..];
                    let tail_low = &low[at + key.len()..];
                    let name_end = tail_low
                        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .unwrap_or(tail.len());
                    let table = tail[..name_end].to_ascii_lowercase();
                    from = at + key.len() + name_end.max(1);
                    let known = match columns.get(&table) {
                        Some(k) => k,
                        None => continue,
                    };
                    let rest = &tail[name_end..];
                    if key.starts_with("insert") {
                        // The parenthesised column list, if this INSERT has one.
                        let open = match rest.find('(') {
                            Some(p) => p,
                            None => continue,
                        };
                        let close = match rest[open..].find(')') {
                            Some(p) => open + p,
                            None => continue,
                        };
                        for raw in rest[open + 1..close].split(',') {
                            let col = raw
                                .split_whitespace()
                                .next()
                                .unwrap_or("")
                                .trim_matches('"')
                                .to_ascii_lowercase();
                            if !col.is_empty() && !known.contains(&col) {
                                broken.push(format!(
                                    "{}: INSERT INTO {} names column `{}`",
                                    file, table, col
                                ));
                            }
                        }
                    } else {
                        // `UPDATE t SET a = …, b = …` — the assignment targets, up to WHERE or
                        // RETURNING. Commas inside parentheses belong to an expression, not to the
                        // assignment list, and only a plain identifier can be a column name.
                        let rest_low = rest.to_ascii_lowercase();
                        let set_at = match rest_low.find(" set ") {
                            Some(p) => p + 5,
                            None => continue,
                        };
                        let body: Vec<char> = rest[set_at..].chars().collect();
                        let mut pieces: Vec<String> = Vec::new();
                        let mut cur = String::new();
                        let mut depth = 0i32;
                        let mut i2 = 0usize;
                        while i2 < body.len() {
                            let c = body[i2];
                            if c == '(' {
                                depth += 1;
                            } else if c == ')' {
                                depth -= 1;
                            } else if depth == 0 && c == ',' {
                                pieces.push(std::mem::take(&mut cur));
                                i2 += 1;
                                continue;
                            }
                            if depth == 0 {
                                let tail: String = body[i2..(i2 + 9).min(body.len())]
                                    .iter()
                                    .collect();
                                let tail = tail.to_ascii_lowercase();
                                if tail.starts_with("where") || tail.starts_with("returning") {
                                    break;
                                }
                            }
                            cur.push(c);
                            i2 += 1;
                        }
                        pieces.push(cur);
                        for p in pieces {
                            let name = p
                                .split('=')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .trim_matches('"')
                                .to_ascii_lowercase();
                            let name = name.split_whitespace().next().unwrap_or("").to_string();
                            let plain = !name.is_empty()
                                && name
                                    .chars()
                                    .all(|c| c.is_ascii_alphanumeric() || c == '_');
                            if plain && !known.contains(&name) {
                                broken.push(format!(
                                    "{}: UPDATE {} sets column `{}`",
                                    file, table, name
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    broken.sort();
    broken.dedup();
    assert!(
        broken.is_empty(),
        "SQL writes columns these tables do not have — every call fails against the real \
         database: {:#?}",
        broken
    );
}
