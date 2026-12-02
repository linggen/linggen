//! Locks on whose a row is (`call::who`): one place stamps a row's account,
//! one decides whose rows a call may read. Read from this crate's source,
//! without its test items and comment lines: a second place that sets a
//! row's account, a scope made outside the fitting, or a read of rows that
//! takes no account fails here. Every `Filters` outside tests names its
//! account by construction (`Filters::of`; no default outside tests).
//!
//! Limits: a line is matched by the words below; code that builds one of
//! them from pieces elsewhere would get past it.

use std::path::{Path, PathBuf};

/// Every non-test line of every `.rs` file under `src/`, with its path
/// relative to `src/`.
fn lines() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    for path in files(&src) {
        let rel = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for line in without_test_items(&text) {
            out.push((rel.clone(), line));
        }
    }
    assert!(out.len() > 5000, "scanned {} lines", out.len());
    out
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}

/// The text's lines, trimmed, without the items under `#[cfg(test)]` and
/// without comment lines.
fn without_test_items(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if line == "#[cfg(test)]" {
            i += 1;
            while i < lines.len() && lines[i].trim().starts_with("#[") {
                i += 1;
            }
            let (mut depth, mut opened) = (0i32, false);
            while i < lines.len() {
                let t = lines[i];
                depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
                opened |= t.contains('{');
                i += 1;
                if (opened && depth <= 0) || (!opened && t.trim_end().ends_with(';')) {
                    break;
                }
            }
            continue;
        }
        if !line.starts_with("//") {
            out.push(line.to_string());
        }
        i += 1;
    }
    out
}

/// The lines that put an account on a row, and why each may.
const STAMPS: &[(&str, &str)] = &[
    // The one place a call's row is given its account.
    (
        "call/who.rs",
        "obj.insert(\"account_id\".into(), json!(p.id));",
    ),
    // The add path copies the fitted stamp onto the row it builds.
    ("ops/memory/write.rs", "fact.account_id = account_id;"),
    (
        "ops/memory/write.rs",
        "fact.account_id = r.account_id.filter(|a| !a.trim().is_empty());",
    ),
    // A device's rows moved to the account it signed in to (`restamp`,
    // this machine's home use alone).
    (
        "memory/store.rs",
        "row.account_id = to.map(str::to_string);",
    ),
    // The store opened directly: this machine's home use (`home_use`).
    (
        "cli/mod.rs",
        "fact.account_id = self.stamp.as_ref().map(|p| p.id.clone());",
    ),
];

#[test]
fn one_place_stamps_a_rows_account() {
    for (file, line) in lines() {
        let sets = line.contains(".account_id =") && !line.contains(".account_id ==");
        let inserts = line.contains("\"account_id\"") && line.contains("insert(");
        if sets || inserts {
            assert!(
                STAMPS.contains(&(file.as_str(), line.as_str())),
                "a second place sets a row's account — {file}: {line}"
            );
        }
    }
}

/// The lines that make a scope outside the fitting, and why each may.
const SCOPES: &[(&str, &str)] = &[
    // The host's copy of the whole store before it takes it over.
    (
        "hosted.rs",
        "&Filters::of(crate::memory::AccountScope::Any),",
    ),
    // A device's rows, to move them (`restamp`).
    (
        "memory/store.rs",
        "..Filters::of(AccountScope::Id(from.to_string()))",
    ),
];

/// Whose rows a call reads is decided by the fitting (`call::who`) and
/// read back from the fitted args (`AccountScope::from_args`); nothing else
/// makes a scope.
#[test]
fn one_place_decides_whose_rows_a_call_reads() {
    for (file, line) in lines() {
        if file == "call/who.rs" {
            continue;
        }
        let makes = [
            "AccountScope::Any",
            "AccountScope::Home(",
            "AccountScope::Id(",
        ]
        .iter()
        .any(|w| line.contains(w));
        if makes {
            assert!(
                SCOPES.contains(&(file.as_str(), line.as_str())),
                "a scope made outside the fitting — {file}: {line}"
            );
        }
    }
}

/// The reads of rows that take no `Filters`, and how each keeps to its
/// caller's account.
const UNFILTERED: &[(&str, &str)] = &[
    // By id, then `admits` the fitted scope before anything is answered.
    (
        "ops/memory/read.rs",
        "if let Some(fact) = store.get(&req.id).await? {",
    ),
    (
        "ops/memory/update.rs",
        "if let Some(fact) = store.get(&req.id).await? {",
    ),
    (
        "ops/memory/update.rs",
        "let Some(fact) = store.get(&req.id).await? else {",
    ),
    (
        "ops/memory/admin.rs",
        "let Some(fact) = store.get(&req.id).await? else {",
    ),
    (
        "ops/memory/write.rs",
        "if let Some(row) = store.get(id).await? {",
    ),
    (
        "cli/mod.rs",
        "Ok(store.get(id).await?.filter(|f| self.rows.admits(f)))",
    ),
    // The user-voice guard reads only rows the write already admitted.
    (
        "ops/memory/voice.rs",
        "if let Some(row) = store.get(id).await? {",
    ),
    // The replica protocol: an approved machine's copy of the whole store.
    (
        "ops/sync.rs",
        "if let Some(row) = state.store.get(id).await.map_err(err)? {",
    ),
    (
        "ops/sync.rs",
        "if let Some(row) = state.episodic.get(id).await.map_err(err)? {",
    ),
    // Storage upkeep: table sizes, no row read.
    ("ops/upkeep.rs", "let rows = match store.count().await {"),
    ("hosted.rs", "let ids = store.ids_where(None).await?;"),
    // The accounts listing (this machine's home use alone): ids and counts.
    (
        "ops/memory/admin.rs",
        "for (id, name, n) in store.distinct_accounts().await? {",
    ),
];

/// Every read of rows passes the fitted scope: through `Filters`, or one of
/// the reads above.
#[test]
fn every_read_of_rows_passes_the_fitted_scope() {
    const READS: [&str; 7] = [
        "store.get(",
        "episodic.get(",
        ".count().await",
        "ids_where(None)",
        "distinct_accounts()",
        "core_facts(",
        "count_expired(",
    ];
    for (file, line) in lines() {
        if file == "memory/store.rs" {
            continue;
        }
        if line.starts_with("pub async fn") || line.starts_with("async fn") {
            continue;
        }
        if READS.iter().any(|w| line.contains(w)) && !line.contains("count_expired(&whose)") {
            assert!(
                UNFILTERED.contains(&(file.as_str(), line.as_str())),
                "a read of rows that takes no account — {file}: {line}"
            );
        }
    }
}

/// A body run as given is one fitted already: by an approved machine's
/// host (the route's mark), or by this store before its host's clean-ups.
#[test]
fn only_a_fitted_body_runs_as_given() {
    for (file, line) in lines() {
        if line.contains("Who::Fitted") && file != "call/who.rs" {
            assert_eq!(
                (file.as_str(), line.as_str()),
                ("http/verb.rs", "Some(Forwarded) => Who::Fitted,"),
                "a body run as given outside the fitting"
            );
        }
    }
}
