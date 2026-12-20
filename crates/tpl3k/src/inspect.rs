//! `status`, `diff` and `check`: they read the project, they write nothing.

use std::path::Path;

use miette::Result;
use tpl3k_core::plan::{self, Action, State};

use crate::Format;
use crate::git::Git;
use crate::sync::{self, prepare, read_local, read_lock};

pub fn status(manifest: &Path, format: Format) -> Result<()> {
    let root = sync::root(manifest);
    let (_, mut lock) = read_lock(&root)?;
    let (_, why) = sync::close_fixed(&root, &mut lock)?;
    let local = read_local(&root, lock.files.keys().cloned())?;
    let files = plan::status(&lock, &local);
    if let Format::Json = format {
        println!(
            "{}",
            serde_json::to_string_pretty(&files).expect("serializable")
        );
        return Ok(());
    }
    for f in files.iter().filter(|f| f.state != State::Unchanged) {
        let state = format!("{:?}", f.state).to_lowercase();
        // Why a conflict stays open: what is left to fix.
        let open = why
            .get(&f.path)
            .map(|w| format!(": {w}"))
            .unwrap_or_default();
        println!("{state:<9} {} ({}){open}", f.path, f.owners.join(", "));
    }
    let unchanged = files.iter().filter(|f| f.state == State::Unchanged).count();
    println!("{} generated files, {unchanged} unchanged.", files.len());
    Ok(())
}

/// The unified diff of what a sync would write or delete, for `path` or every file; then the
/// commands it would run (migrations, hooks).
pub fn diff(manifest: &Path, git: Git, path: Option<&str>) -> Result<()> {
    // A question asked in a terminal, as a sync asks it; nothing written.
    let prepared = prepare(manifest, git, false, None, None, false)?;
    let empty = Vec::new();
    for action in &prepared.plan.actions {
        let (p, new) = match action {
            Action::Write { path, content, .. }
            | Action::Merge { path, content, .. }
            | Action::Conflict { path, content, .. } => (path, content),
            Action::Delete { path } => (path, &empty),
            Action::Chmod {
                path: p,
                executable,
            } => {
                // Not a patch line: the local bit is not tracked, so there is no old mode.
                if path.is_none_or(|wanted| wanted == p) {
                    println!("chmod {p} ({}x)", if *executable { "+" } else { "-" });
                }
                continue;
            }
            Action::Move { from, path: p } => {
                if path.is_none_or(|wanted| wanted == p || wanted == from) {
                    println!("move {from} -> {p}");
                }
                continue;
            }
            // What the sync keeps, and why: no patch.
            Action::Skip { path: p, .. } | Action::StillOpen { path: p, .. } => {
                if path.is_none_or(|wanted| wanted == p) {
                    sync::print_action(action);
                }
                continue;
            }
        };
        // A binary conflict writes `<path>.tpl3k-new`: asked for `<path>`, it is shown too.
        // A moved file answers to both its paths.
        let from = prepared.plan.moved_from(p);
        let shown =
            |wanted: &str| p == wanted || from == wanted || *p == format!("{wanted}.tpl3k-new");
        if path.is_some_and(|wanted| !shown(wanted)) {
            continue;
        }
        // Not at the old path: already moved by the user.
        let from = if prepared.local.contains_key(from) {
            from
        } else {
            p
        };
        let old = prepared.local.get(from).unwrap_or(&empty);
        match (std::str::from_utf8(old), std::str::from_utf8(new)) {
            (Ok(old), Ok(new)) => {
                let mut options = diffy::DiffOptions::new();
                options
                    .set_original_filename(format!("a/{from}"))
                    .set_modified_filename(format!("b/{p}"));
                print!("{}", options.create_patch(old, new));
            }
            _ => println!("Binary files a/{from} and b/{p} differ"),
        }
    }
    if path.is_none() {
        for p in &prepared.resolved {
            println!("resolved  {p}");
        }
        for run in prepared.before.iter().chain(&prepared.after) {
            println!("command   {}, {}: {}", run.layer, run.what, run.command);
        }
    }
    Ok(())
}

/// Returns whether the project drifted from its templates or has an open conflict.
pub fn check(manifest: &Path, git: Git, format: Format) -> Result<bool> {
    let prepared = prepare(manifest, git, true, None, None, false)?;
    // Skips write nothing: what they change is in the lock.
    let mut drift: Vec<&str> = prepared
        .plan
        .actions
        .iter()
        .filter_map(written_path)
        .collect();
    // A write and a chmod of one file follow each other.
    drift.dedup();
    if prepared.lock_changes() {
        drift.push(sync::LOCK);
    }
    let conflicts: Vec<&str> = prepared
        .plan
        .lock
        .files
        .iter()
        .filter(|(_, f)| f.conflict)
        .map(|(p, _)| p.as_str())
        .collect();
    if let Format::Json = format {
        let report = serde_json::json!({ "drift": drift, "conflicts": conflicts });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serializable")
        );
    } else {
        drift.iter().for_each(|p| println!("drift     {p}"));
        conflicts.iter().for_each(|p| println!("conflict  {p}"));
        if drift.is_empty() && conflicts.is_empty() {
            println!("In line with the templates.");
        }
    }
    Ok(!drift.is_empty() || !conflicts.is_empty())
}

fn written_path(action: &Action) -> Option<&str> {
    match action {
        Action::Write { path, .. }
        | Action::Merge { path, .. }
        | Action::Conflict { path, .. }
        | Action::Delete { path }
        | Action::Move { path, .. }
        | Action::Chmod { path, .. } => Some(path),
        Action::Skip { .. } | Action::StillOpen { .. } => None,
    }
}
