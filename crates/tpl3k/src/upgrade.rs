//! `outdated` and `upgrade`: newer versions of the Git layers.

use std::path::Path;

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde_json::json;
use tpl3k_core::model::ManifestFile;
use tpl3k_core::resolve::{self, Wanted};

use crate::Format;
use crate::git::{Git, is_git, redact};
use crate::sync::{self, read_lock, write_atomic};

/// Each Git layer: the locked version, the one `upgrade` gives (within the manifest's range)
/// and the one `upgrade --latest` gives. Branch layers compare commits; rev layers never move.
pub fn outdated(manifest_path: &Path, git: Git, format: Format) -> Result<()> {
    let manifest = read_manifest(manifest_path)?;
    let root = sync::root(manifest_path);
    let (_, lock) = read_lock(&root)?;
    let mut rows = Vec::new();
    for layer in manifest.manifest().layers.iter().filter(|l| is_git(&l.src)) {
        // Locked from another source: nothing to compare with.
        let locked = lock
            .layers
            .iter()
            .find(|l| l.name == layer.name() && layer.is_locked_as(l));
        let repo = git.repo(&root, &layer.src)?;
        // --offline: what the last fetch brought.
        if !git.offline {
            repo.fetch()?;
        }
        let short = |c: &str| c[..c.len().min(7)].to_owned();
        let locked_commit = locked.and_then(|l| l.commit.as_deref()).map(short);
        let head = |rev: &str| -> Result<Option<String>> { Ok(Some(short(&repo.commit(rev)?))) };
        let (current, wanted, latest) = match resolve::wanted(layer)? {
            Wanted::Tag(c) => {
                let tags = repo.tags()?;
                let wanted = resolve::pick_tag(&redact(&layer.src), c, &tags)?;
                let latest = resolve::pick_tag(&redact(&layer.src), None, &tags)?;
                if wanted.is_none() && latest.is_none() {
                    // No release tag: the default branch, compared by commit.
                    let head = head("refs/tpl3k/HEAD")?;
                    (locked_commit, head.clone(), head)
                } else {
                    let current = locked.and_then(|l| l.resolved_version.clone());
                    (current, wanted.clone(), resolve::highest(latest, wanted))
                }
            }
            Wanted::Branch(b) => {
                let head = head(&format!("refs/heads/{b}"))?;
                (locked_commit, head.clone(), head)
            }
            Wanted::Rev(_) => continue,
        };
        if current != wanted || current != latest {
            rows.push((layer.name().to_owned(), current, wanted, latest));
        }
    }
    if let Format::Json = format {
        let rows: Vec<_> = rows
            .iter()
            .map(|(name, current, wanted, latest)| {
                json!({ "name": name, "current": current, "wanted": wanted, "latest": latest })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).expect("serializable")
        );
        return Ok(());
    }
    if rows.is_empty() {
        println!("Every layer is up to date.");
    }
    let show = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".to_owned());
    for (name, current, wanted, latest) in &rows {
        let (current, wanted, latest) = (show(current), show(wanted), show(latest));
        println!("{name}: {current} -> {wanted} (latest {latest})");
    }
    Ok(())
}

/// Moves the layer (every Git layer by default) to the newest version the manifest allows,
/// or with `latest` to the newest release, written in the manifest; then syncs it (every
/// layer without `name`). Returns
/// whether conflicts were written.
pub fn upgrade(
    manifest_path: &Path,
    git: Git,
    name: Option<&str>,
    latest: bool,
    no_input: bool,
) -> Result<bool> {
    let mut manifest = read_manifest(manifest_path)?;
    if let Some(name) = name
        && !manifest.manifest().layers.iter().any(|l| l.name() == name)
    {
        bail!("no layer named {name:?} in {}", manifest_path.display());
    }
    let before = manifest.to_string();
    if latest {
        let root = sync::root(manifest_path);
        let mut changed = false;
        for index in 0..manifest.manifest().layers.len() {
            let layer = &manifest.manifest().layers[index];
            if name.is_some_and(|n| n != layer.name()) || !is_git(&layer.src) {
                continue;
            }
            let Wanted::Tag(constraint) = resolve::wanted(layer)? else {
                println!(
                    "{}: follows a branch or a rev, no version to raise",
                    layer.name()
                );
                continue;
            };
            let repo = git.repo(&root, &layer.src)?;
            repo.fetch()?;
            let tags = repo.tags()?;
            let wanted = resolve::pick_tag(&redact(&layer.src), constraint, &tags)?;
            let latest = resolve::pick_tag(&redact(&layer.src), None, &tags)?;
            // Already on the newest release, or past it with a pre-release: nothing to write.
            if resolve::highest(latest.clone(), wanted.clone()) == wanted {
                continue;
            }
            let version = resolve::bump(constraint, &latest.expect("higher than wanted"));
            println!("{}: version = {version:?}", layer.name());
            manifest.set_version(index, &version);
            changed = true;
        }
        if changed {
            write_atomic(manifest_path, manifest.to_string().as_bytes(), false)?;
        }
    }
    let synced = sync::sync(manifest_path, no_input, git, None, name);
    // A failed sync puts the manifest back, in line with the lock; not once it changed the
    // project: then `tpl3k sync` finishes.
    let changed = sync::CHANGED.load(std::sync::atomic::Ordering::Relaxed);
    if synced.is_err() && !changed && manifest.to_string() != before {
        write_atomic(manifest_path, before.as_bytes(), false)?;
    }
    synced
}

fn read_manifest(path: &Path) -> Result<ManifestFile> {
    let text = std::fs::read_to_string(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read {}", path.display()))?;
    Ok(ManifestFile::parse(&text)?)
}
