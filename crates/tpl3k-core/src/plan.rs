//! The plan of a `sync`: what to write, merge, delete or leave alone, and the new lock.
//! Pure: the CLI shows it (`diff`) or applies it.
//!
//! Each generated file compares three states: the base (the template's rendering at the
//! last sync: its hash in the old lock, its content in the project's cache), the target (the new
//! rendering) and the local file. Changed on both sides, they go through a 3-way merge.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use globset::{Glob, GlobMatcher};
use indexmap::IndexMap;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::Error;
use crate::deep_merge::{self, Lists};
use crate::model::{FileEntry, FileRule, Lock, LockFile, LockLayer, Strategy, TemplateSpec, Tree};

/// The rendered layer: its lock entry, its template and its files.
pub struct Target<'a> {
    pub layer: LockLayer,
    pub spec: &'a TemplateSpec,
    pub tree: &'a Tree,
}

/// What `plan` reads from the project and the cache.
pub struct Inputs<'a> {
    /// The files of `paths` that exist in the project.
    pub local: &'a BTreeMap<String, Vec<u8>>,
    /// Earlier renderings, keyed by hash: the bases.
    pub bases: &'a BTreeMap<String, Vec<u8>>,
    /// `sync --restore <path>`: write again a file deleted locally.
    pub restore: Option<&'a str>,
    /// `sync <name>`: only that layer's files; the others' stay as locked.
    pub layer: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Write {
        path: String,
        content: Vec<u8>,
        executable: bool,
        /// `overwrite` strategy: the local changes are replaced.
        replaces_changes: bool,
    },
    /// Changed on both sides, merged without conflict into the local file.
    Merge {
        path: String,
        content: Vec<u8>,
        executable: bool,
    },
    /// Changed on both sides and overlapping: `content` (with conflict markers, or the
    /// template's version of a binary file) is written to `path`.
    Conflict {
        path: String,
        content: Vec<u8>,
        executable: bool,
        reason: &'static str,
    },
    /// A conflict not fixed yet, or a broken block marker, and the template changed: nothing
    /// written.
    StillOpen {
        path: String,
        reason: &'static str,
    },
    Delete {
        path: String,
    },
    /// An answer changed the file's path: the local file goes there as it is, before the
    /// other action on `path`, if any.
    Move {
        from: String,
        path: String,
    },
    /// The template changed the file's executable bit: set on the local file.
    Chmod {
        path: String,
        executable: bool,
    },
    /// Nothing written, the local file is kept: a warning.
    Skip {
        path: String,
        reason: &'static str,
    },
}

#[derive(Debug)]
pub struct Plan {
    pub actions: Vec<Action>,
    pub lock: Lock,
    /// The files composed from several blocks (`append`): not in any layer's rendering, yet
    /// the bases of the next sync, for the cache.
    pub composed: Vec<Vec<u8>>,
    /// The files whose path an answer changed, new path to old one.
    pub moved: BTreeMap<String, String>,
    /// What the caller shows, the plan going on: an `owner` on an exact path that layer does
    /// not render (#81).
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn has_conflicts(&self) -> bool {
        self.actions
            .iter()
            .any(|a| matches!(a, Action::Conflict { .. } | Action::StillOpen { .. }))
    }
}

impl Plan {
    /// The path of this file at the last sync: another one when an answer changed it.
    pub fn moved_from<'a>(&'a self, path: &'a str) -> &'a str {
        self.moved.get(path).map_or(path, String::as_str)
    }
}

/// The paths whose local content `plan` needs: the generated ones, old and new.
pub fn paths(targets: &[Target], old: &Lock) -> BTreeSet<String> {
    let new = targets.iter().flat_map(|t| t.tree.keys());
    old.files.keys().chain(new).cloned().collect()
}

/// `targets`: the manifest's layers, in its order.
pub fn plan(
    targets: Vec<Target>,
    rules: &IndexMap<String, FileRule>,
    old: &Lock,
    inputs: Inputs,
) -> Result<Plan, Error> {
    let owners = compile(rules, |r| r.owner.as_deref())?;
    let lists = compile(rules, |r| r.lists)?;
    let rules = compile(rules, |r| r.strategy)?;
    let mut warnings = Vec::new();
    let composed = compose(&targets, &owners, &rules, &mut warnings)?;
    // A file an answer moved is planned as if it had always been at its new path.
    let moved = moves(&composed, &targets, &rules, old, &inputs);
    let (mut old, mut local) = (Cow::Borrowed(old), Cow::Borrowed(inputs.local));
    for (path, from) in &moved {
        let file = old.to_mut().files.remove(from).expect("locked");
        old.to_mut().files.insert(path.clone(), file);
        if let Some(content) = inputs.local.get(from) {
            local.to_mut().insert(path.clone(), content.clone());
        }
    }
    let old = &*old;
    let moved_from = inputs.local;
    let inputs = Inputs {
        local: &local,
        ..inputs
    };
    let mut actions = Vec::new();
    let mut restored = false;
    let mut files = BTreeMap::new();

    let mut composed_files = Vec::new();
    for (path, layers) in &composed {
        let names: Vec<String> = layers
            .iter()
            .map(|&i| targets[i].layer.name.clone())
            .collect();
        let target = &targets[layers[0]];
        let rendered = &target.tree[path];
        let strategy = strategy(&rules, Some(target.spec), path, &rendered.source);
        if inputs.layer.is_some_and(|l| !names.iter().any(|n| n == l)) {
            if let Some(locked) = old.files.get(path) {
                if inputs.restore == Some(path)
                    && !inputs.local.contains_key(path)
                    && strategy != Strategy::Ignore
                {
                    return Err(Error::RestoreOtherLayer {
                        path: path.clone(),
                        layer: names[0].clone(),
                    });
                }
                files.insert(path.clone(), locked.clone());
            }
            continue;
        }
        if strategy == Strategy::Ignore {
            continue;
        }
        // append: each layer's block, in the manifest's order.
        let mut parts: Vec<(&str, String)> = Vec::new();
        if strategy == Strategy::Append {
            let locked = old.files.get(path).and_then(|b| inputs.bases.get(&b.hash));
            let locked = locked
                .and_then(|b| split_blocks(&lf(b)))
                .unwrap_or_default();
            for &i in layers {
                let name = targets[i].layer.name.as_str();
                // `sync <name>`: the other layers' blocks stay as locked.
                let kept = inputs
                    .layer
                    .filter(|l| *l != name)
                    .and_then(|_| block(&locked, name));
                let text = match kept {
                    Some(text) => text.to_owned(),
                    None => append_text(path, name, &targets[i].tree[path].content)?,
                };
                parts.push((name, text));
            }
        }
        let composed_content = match strategy {
            Strategy::Append => Some(
                parts
                    .iter()
                    .flat_map(|(n, c)| wrap(n, c).into_bytes())
                    .collect(),
            ),
            Strategy::DeepMerge => {
                let mode = lists_mode(&lists, &targets, layers, path)?;
                let renderings: Vec<_> = layers
                    .iter()
                    .map(|&i| {
                        (
                            targets[i].layer.name.as_str(),
                            targets[i].tree[path].content.as_slice(),
                        )
                    })
                    .collect();
                Some(deep_merge::compose(path, &renderings, mode)?)
            }
            _ => None,
        };
        let blocks;
        let entry = match composed_content {
            Some(content) => {
                blocks = FileEntry {
                    content,
                    ..rendered.clone()
                };
                composed_files.push(blocks.content.clone());
                &blocks
            }
            None => rendered,
        };
        let new = hash(&entry.content);
        let base = old.files.get(path);
        let content = inputs.local.get(path);
        let local = content.map(|c| hash(c));
        if let Some(from) = moved.get(path)
            && moved_from.contains_key(from)
        {
            actions.push(Action::Move {
                from: from.clone(),
                path: path.clone(),
            });
        }
        let write = |replaces_changes| Action::Write {
            path: path.clone(),
            content: entry.content.clone(),
            executable: entry.executable,
            replaces_changes,
        };
        let mut merge = |base: &[u8]| {
            let local = content.expect("local");
            let (action, conflict) = if strategy == Strategy::Append {
                let (action, conflict, kept) = merge_append(path, base, local, entry, &parts);
                if kept {
                    let reason = "a removed layer's block was changed locally: kept";
                    actions.push(Action::Skip {
                        path: path.clone(),
                        reason,
                    });
                }
                (action, conflict)
            } else {
                merge(path, base, local, entry)
            };
            actions.push(action);
            Entry {
                conflict,
                ..Entry::new(&new)
            }
        };
        let recorded = match (base, local.as_ref()) {
            (None, None) => {
                actions.push(write(false));
                Entry::new(&new)
            }
            (None, Some(l)) if *l == new => Entry::new(&new),
            (None, Some(l)) if strategy == Strategy::CreateOnly => Entry::new(l),
            (None, Some(_)) if strategy == Strategy::Overwrite => {
                actions.push(write(true));
                Entry::new(&new)
            }
            // Added locally and by the template: nothing in common.
            (None, Some(_)) => merge(b""),
            (Some(_), None) if inputs.restore == Some(path) => {
                restored = true;
                actions.push(write(false));
                Entry::new(&new)
            }
            (Some(b), None) => {
                if !b.deleted {
                    let reason = "deleted locally: kept deleted (sync --restore brings it back)";
                    actions.push(Action::Skip {
                        path: path.clone(),
                        reason,
                    });
                }
                Entry {
                    deleted: true,
                    ..Entry::new(&b.hash)
                }
            }
            (Some(b), Some(_)) if strategy == Strategy::CreateOnly => Entry::new(&b.hash),
            (Some(_), Some(l)) if *l == new => Entry::new(&new),
            (Some(b), Some(l)) if *l == b.hash => {
                actions.push(write(false));
                Entry::new(&new)
            }
            // Only the local file changed: an open conflict stays open.
            (Some(b), Some(_)) if new == b.hash => Entry {
                conflict: b.conflict,
                ..Entry::new(&new)
            },
            (Some(_), Some(_)) if strategy == Strategy::Overwrite => {
                actions.push(write(true));
                Entry::new(&new)
            }
            // A missing base (cache cleared, another machine) merges as if empty.
            // An open conflict stays open, even if its markers merge cleanly, until the
            // file is the template's version.
            (Some(b), Some(_)) => {
                let merged = merge(inputs.bases.get(&b.hash).map_or(&[][..], |c| c));
                // Markers never nest, and a block without its own is not merged: the file and its
                // lock entry are left as they are, so the sync after the fix merges this version.
                if let Some(Action::Conflict {
                    path: p, reason, ..
                }) = actions.last()
                    && p == path
                    && (*reason == MARKERS || b.conflict && has_markers(content.expect("local")))
                {
                    let reason = if *reason == MARKERS {
                        MARKERS
                    } else {
                        STILL_OPEN
                    };
                    actions.pop();
                    actions.push(Action::StillOpen {
                        path: path.clone(),
                        reason,
                    });
                    let open = LockFile {
                        conflict: true,
                        ..b.clone()
                    };
                    files.insert(path.clone(), open);
                    continue;
                }
                let is_target = matches!(actions.last(),
                        Some(Action::Merge { content, .. }) if lf(content) == lf(&entry.content));
                Entry {
                    conflict: merged.conflict || (b.conflict && !is_target),
                    ..merged
                }
            }
        };
        // append: the blocks must still be whole in the file the sync leaves.
        let recorded = match strategy {
            Strategy::Append if !recorded.conflict && !recorded.deleted => {
                let merged = match actions.last() {
                    Some(Action::Merge {
                        path: p, content, ..
                    }) if p == path => Some(content),
                    Some(Action::Write { path: p, .. }) if p == path => None,
                    _ => content,
                };
                match merged.filter(|m| !blocks_whole(m, &names)).cloned() {
                    Some(result) => {
                        if matches!(actions.last(), Some(Action::Merge { path: p, .. }) if p == path)
                        {
                            actions.pop();
                        }
                        actions.push(Action::Conflict {
                            path: path.clone(),
                            content: result,
                            executable: entry.executable,
                            reason: MARKERS,
                        });
                        Entry {
                            conflict: true,
                            ..recorded
                        }
                    }
                    None => recorded,
                }
            }
            _ => recorded,
        };
        let Entry {
            hash,
            deleted,
            conflict,
        } = recorded;
        // A change of the bit alone is a change too; the local bit is not tracked.
        let bit_changed = base.is_some_and(|b| b.executable != entry.executable);
        let create_only = strategy == Strategy::CreateOnly;
        if bit_changed && !deleted && local.is_some() && !create_only {
            actions.push(Action::Chmod {
                path: path.clone(),
                executable: entry.executable,
            });
        }
        let owners = names;
        let source = entry.source.clone();
        files.insert(
            path.clone(),
            LockFile {
                owners,
                strategy,
                source,
                hash,
                deleted,
                conflict,
                executable: entry.executable,
            },
        );
    }

    // Generated before, not any more: a layer removed, or a file it no longer renders.
    for (path, base) in &old.files {
        if composed.contains_key(path) {
            continue;
        }
        if inputs
            .layer
            .is_some_and(|l| !base.owners.iter().any(|o| o == l))
        {
            files.insert(path.clone(), base.clone());
            continue;
        }
        let Some(content) = inputs.local.get(path) else {
            continue;
        };
        let ignored = strategy(&rules, None, path, "") == Strategy::Ignore;
        if ignored {
            continue;
        }
        // A create-only file that was there before tpl3k has its own content's hash in the
        // lock: only a known rendering of the template can go.
        let create_only = base.strategy == Strategy::CreateOnly;
        let known = !create_only || inputs.bases.contains_key(&base.hash);
        let unchanged = hash(content) == base.hash;
        // append: the unchanged blocks go, the user's lines stay.
        if base.strategy == Strategy::Append
            && hash(content) != base.hash
            && let Some(locked) = inputs.bases.get(&base.hash)
        {
            let none = FileEntry {
                content: Vec::new(),
                executable: base.executable,
                source: base.source.clone(),
            };
            if let (action @ Action::Merge { .. }, false, _) =
                merge_append(path, locked, content, &none, &[])
            {
                actions.push(action);
                continue;
            }
        }
        if known && unchanged {
            actions.push(Action::Delete { path: path.clone() });
        } else {
            let reason = if create_only && unchanged {
                "no longer generated, perhaps yours: kept, no longer tracked, delete it if not needed"
            } else if create_only {
                "no longer generated but yours: kept, no longer tracked, delete it if not needed"
            } else if base.conflict {
                "no longer generated, conflict still open: kept, no longer tracked"
            } else {
                "no longer generated but changed locally: kept, no longer tracked"
            };
            actions.push(Action::Skip {
                path: path.clone(),
                reason,
            });
        }
    }

    if let Some(path) = inputs.restore
        && !restored
    {
        return Err(Error::NothingToRestore(path.to_owned()));
    }
    let locked = |name: &str| old.layers.iter().find(|l| l.name == name).cloned();
    let mut layers: Vec<LockLayer> = targets
        .into_iter()
        .filter_map(|t| match inputs.layer {
            Some(l) if l != t.layer.name => locked(&t.layer.name),
            _ => Some(t.layer),
        })
        .collect();
    if inputs.layer.is_some() {
        // The layers removed from the manifest are not synced either: their files stay.
        let removed = old
            .layers
            .iter()
            .filter(|o| !layers.iter().any(|l| l.name == o.name));
        let removed: Vec<_> = removed.cloned().collect();
        layers.extend(removed);
    }
    Ok(Plan {
        actions,
        lock: Lock {
            version: 1,
            layers,
            files,
        },
        composed: composed_files,
        moved,
        warnings,
    })
}

/// After a migration's commands: a file they moved keeps its base. A file of the lock gone,
/// and a file that was not there with the same content, which the new version generates: the
/// lock's entry takes that source, so the plan follows the move as one done by hand. Only when
/// one new file has that content; two gone with it share the source, and `moves` follows
/// neither. `before` and `after`: the project's files, around the
/// commands.
pub fn follow_moves(
    old: &mut Lock,
    targets: &[Target],
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
) {
    let gone: Vec<_> = old
        .files
        .keys()
        .filter(|p| before.contains_key(*p) && !after.contains_key(*p))
        .cloned()
        .collect();
    let new: Vec<_> = after
        .iter()
        .filter(|(p, _)| !before.contains_key(*p) && !old.files.contains_key(*p))
        .collect();
    for from in gone {
        let content = &before[&from];
        let same = |c: &Vec<u8>| c == content;
        let [(to, _)] = new.iter().filter(|(_, c)| same(c)).collect::<Vec<_>>()[..] else {
            continue;
        };
        // Only the layers that generated it: another layer's file is another file.
        let owners = &old.files[&from].owners;
        let source = targets
            .iter()
            .filter(|t| owners.contains(&t.layer.name))
            .find_map(|t| t.tree.get(*to))
            .map(|e| e.source.clone());
        if let (Some(source), Some(file)) = (source, old.files.get_mut(&from)) {
            file.source = source;
        }
    }
}

/// The generated files whose path an answer changed, new path to old one: the same layers and
/// the same source in the template, one path gone and one new. An unchanged file is not
/// there: deleting it and writing the new one is enough.
fn moves(
    composed: &BTreeMap<String, Vec<usize>>,
    targets: &[Target],
    rules: &[(&str, GlobMatcher, Strategy)],
    old: &Lock,
    inputs: &Inputs,
) -> BTreeMap<String, String> {
    let mut gone: BTreeMap<(&[String], &str), Vec<&String>> = BTreeMap::new();
    for (path, file) in &old.files {
        if !composed.contains_key(path) && strategy(rules, None, path, "") != Strategy::Ignore {
            let key = (&file.owners[..], file.source.as_str());
            gone.entry(key).or_default().push(path);
        }
    }
    let mut moves = BTreeMap::new();
    for (path, layers) in composed {
        let names: Vec<String> = layers
            .iter()
            .map(|&i| targets[i].layer.name.clone())
            .collect();
        let target = &targets[layers[0]];
        let source = target.tree[path].source.as_str();
        if old.files.contains_key(path)
            || inputs.layer.is_some_and(|l| !names.iter().any(|n| n == l))
            || strategy(rules, Some(target.spec), path, source) == Strategy::Ignore
        {
            continue;
        }
        // One file seen under both names: macOS and Windows ignore the case. Whatever its
        // source: deleting the old name would delete the new one.
        let there = inputs.local.get(path);
        let same_file = |from: &String| {
            inputs.local.get(from) == there && from.to_lowercase() == path.to_lowercase()
        };
        if there.is_some()
            && let Some(from) = gone.values().flatten().find(|from| same_file(from))
        {
            if !moves.values().any(|f| f == *from) {
                moves.insert(path.clone(), (*from).clone());
            }
            continue;
        }
        let Some([from]) = gone.get(&(&names[..], source)).map(Vec::as_slice) else {
            continue;
        };
        // Another item in a loop's list is another file, not a new name.
        if target.spec.is_loop(source) || moves.values().any(|f| f == *from) {
            continue;
        }
        let file = &old.files[*from];
        let follows = match (inputs.local.get(*from), there) {
            (Some(mine), None) => {
                // Open without markers: a `.tpl3k-new` may be next to it, to resolve there.
                let no_markers = file.strategy != Strategy::Append && !has_markers(mine);
                let changed = hash(mine) != file.hash || file.strategy == Strategy::CreateOnly;
                changed && !(file.conflict && no_markers)
            }
            (Some(_), Some(_)) => false,
            // Deleted: it stays so. Already at the new path: moved by the user.
            (None, None) => true,
            (None, Some(there)) => {
                let base = inputs.bases.get(&file.hash);
                !file.deleted && base.is_some_and(|b| related(b, there))
            }
        };
        if follows {
            moves.insert(path.clone(), (*from).clone());
        }
    }
    moves
}

/// Whether `file` can come from `base`: the same, or a line in common.
fn related(base: &[u8], file: &[u8]) -> bool {
    let (base, text) = (lf(base), lf(file));
    let lines: BTreeSet<&str> = base.lines().filter(|l| !l.trim().is_empty()).collect();
    base == text || text.lines().any(|l| lines.contains(l))
}

/// A layer's block of an append file, between its markers (docs/design.md, #68).
fn wrap(name: &str, inner: &str) -> String {
    let newline = if inner.is_empty() || inner.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("# >>> tpl3k:{name}{MANAGED}\n{inner}{newline}# <<< tpl3k:{name}\n")
}

const MANAGED: &str = " (managed, do not edit inside)";

/// A layer's rendering of an append file, as text: UTF-8, without markers of its own.
fn append_text(path: &str, layer: &str, content: &[u8]) -> Result<String, Error> {
    let text = std::str::from_utf8(content).map_err(|_| {
        Error::InvalidTemplate(format!(
            "{path} (layer {layer:?}): an append file must be UTF-8"
        ))
    })?;
    let marker = |l: &str| l.starts_with("# >>> tpl3k:") || l.starts_with("# <<< tpl3k:");
    if text.lines().any(marker) {
        return Err(Error::InvalidTemplate(format!(
            "{path} (layer {layer:?}): a line starts like a tpl3k block marker"
        )));
    }
    Ok(text.replace("\r\n", "\n"))
}

/// The inside of `name`'s block among `parts`.
fn block<'a>(parts: &'a [Segment], name: &str) -> Option<&'a str> {
    parts.iter().find_map(|p| match p {
        Segment::Block(n, inner) if n == name => Some(inner.as_str()),
        _ => None,
    })
}

/// A part of an append file: the user's lines, or a layer's block (its name, its inside).
enum Segment {
    Text(String),
    Block(String, String),
}

/// The composed content (`append`, `deep-merge`) the lock's `file` records, from its owners'
/// renderings at the last sync, in the lock's order; none when its hash is not the lock's.
pub fn rebuild_composed(
    path: &str,
    file: &LockFile,
    renderings: &[(&str, &[u8])],
) -> Option<Vec<u8>> {
    let locked = |content: &Vec<u8>| hash(content) == file.hash;
    match file.strategy {
        Strategy::Append => {
            let blocks = renderings
                .iter()
                .map(|(name, c)| Some(wrap(name, &append_text(path, name, c).ok()?)));
            Some(blocks.collect::<Option<String>>()?.into_bytes()).filter(locked)
        }
        // The lock does not say how the lists were joined: its hash does.
        Strategy::DeepMerge => [Lists::Replace, Lists::Extend, Lists::Union]
            .into_iter()
            .filter_map(|mode| deep_merge::compose(path, renderings, mode).ok())
            .find(locked),
        _ => None,
    }
}

/// An append file's parts; none when a marker is missing, out of place or repeated.
fn split_blocks(text: &str) -> Option<Vec<Segment>> {
    let mut out = Vec::new();
    let mut open: Option<(String, String)> = None;
    let mut seen = BTreeSet::new();
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end();
        if let Some(rest) = bare.strip_prefix("# >>> tpl3k:") {
            let name = rest.strip_suffix(MANAGED).unwrap_or(rest).to_owned();
            if open.is_some() || !seen.insert(name.clone()) {
                return None;
            }
            open = Some((name, String::new()));
        } else if let Some(name) = bare.strip_prefix("# <<< tpl3k:") {
            let (opened, inner) = open.take()?;
            if opened != name {
                return None;
            }
            out.push(Segment::Block(opened, inner));
        } else if let Some((_, inner)) = &mut open {
            inner.push_str(line);
        } else if let Some(Segment::Text(text)) = out.last_mut() {
            text.push_str(line);
        } else {
            out.push(Segment::Text(line.to_owned()));
        }
    }
    open.is_none().then_some(out)
}

/// Whether each layer's block is in `content`, whole.
fn blocks_whole(content: &[u8], names: &[String]) -> bool {
    split_blocks(&lf(content)).is_some_and(|parts| {
        let has = |n: &String| {
            parts
                .iter()
                .any(|p| matches!(p, Segment::Block(b, _) if b == n))
        };
        names.iter().all(has)
    })
}

/// A file not followed until now may hold a layer's lines already, without markers: they
/// become its block where they are, rather than being there twice.
fn claim_blocks(parts: &mut Vec<Segment>, blocks: &[(&str, String)]) {
    let ended = |s: &str| format!("{}\n", s.strip_suffix('\n').unwrap_or(s));
    for (name, content) in blocks {
        if content.trim().is_empty() || block(parts, name).is_some() {
            continue;
        }
        let lines = ended(content);
        let found = parts.iter().enumerate().find_map(|(i, part)| {
            let Segment::Text(text) = part else {
                return None;
            };
            let text = ended(text);
            let at = text
                .match_indices(&lines)
                .map(|(at, _)| at)
                .find(|&at| at == 0 || text[..at].ends_with('\n'))?;
            let (before, after) = (text[..at].to_owned(), text[at + lines.len()..].to_owned());
            Some((i, before, after))
        });
        if let Some((i, before, after)) = found {
            let claimed = Segment::Block((*name).to_owned(), content.clone());
            parts.splice(
                i..=i,
                [Segment::Text(before), claimed, Segment::Text(after)],
            );
        }
    }
}

/// append's merge, when the file changed on both sides. The user's lines outside the blocks
/// stay as they are; each block is merged with its own base; a new layer's block goes after
/// the last block (or at the end); a removed layer's block is dropped when unchanged, else
/// kept (`true` last). A marker broken in the local file: a conflict, the file left as is.
fn merge_append(
    path: &str,
    base: &[u8],
    local: &[u8],
    target: &FileEntry,
    blocks: &[(&str, String)],
) -> (Action, bool, bool) {
    let based = split_blocks(&lf(base)).unwrap_or_default();
    // Merged before (the template moved the file to append): the whole file, once.
    if !base.is_empty() && !based.iter().any(|p| matches!(p, Segment::Block(..))) {
        let (action, conflict) = merge(path, base, local, target);
        return (action, conflict, false);
    }
    let base_of = |name: &str| block(&based, name);
    let mut parsed = split_blocks(&lf(local));
    if let (true, Some(parts)) = (base.is_empty(), &mut parsed) {
        claim_blocks(parts, blocks);
    }
    let parts = parsed.as_deref().unwrap_or_default();
    let present: Vec<&str> = parts
        .iter()
        .filter_map(|p| match p {
            Segment::Block(n, _) => Some(n.as_str()),
            Segment::Text(_) => None,
        })
        .collect();
    // A marker broken, or the block of a layer still here deleted: never undone silently.
    let deleted = blocks
        .iter()
        .any(|(n, _)| !present.contains(n) && base_of(n).is_some());
    if parsed.is_none() || deleted {
        let action = Action::Conflict {
            path: path.to_owned(),
            content: local.to_vec(),
            executable: target.executable,
            reason: MARKERS,
        };
        return (action, true, false);
    }
    let added = |out: &mut String| {
        for (name, content) in blocks.iter().filter(|(n, _)| !present.contains(n)) {
            out.push_str(&wrap(name, content));
        }
    };
    let last = parts.iter().rposition(|p| matches!(p, Segment::Block(..)));
    let (mut out, mut conflict, mut kept) = (String::new(), false, false);
    for (i, part) in parts.iter().enumerate() {
        match part {
            Segment::Text(text) => out.push_str(text),
            Segment::Block(name, mine) => match blocks.iter().find(|(n, _)| n == name) {
                Some((_, theirs)) => {
                    let theirs = theirs.clone();
                    let old = base_of(name);
                    let inner = if old == Some(mine) || *mine == theirs {
                        theirs
                    } else if old == Some(theirs.as_str()) {
                        mine.clone()
                    } else {
                        let entry = FileEntry {
                            content: theirs.into_bytes(),
                            ..target.clone()
                        };
                        let old = old.unwrap_or_default().as_bytes();
                        let (action, c) = merge(path, old, mine.as_bytes(), &entry);
                        conflict |= c;
                        match action {
                            Action::Merge { content, .. } | Action::Conflict { content, .. } => {
                                String::from_utf8(content).expect("merged text")
                            }
                            _ => unreachable!("merge gives a merge or a conflict"),
                        }
                    };
                    out.push_str(&wrap(name, &inner));
                }
                None if base_of(name) == Some(mine) => {}
                // Kept at an earlier sync: the user's now.
                None if base_of(name).is_none() => out.push_str(&wrap(name, mine)),
                None => {
                    kept = true;
                    out.push_str(&wrap(name, mine));
                }
            },
        }
        if Some(i) == last {
            added(&mut out);
        }
    }
    if last.is_none() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        added(&mut out);
    }
    let crlf = local.windows(2).any(|w| w == b"\r\n");
    let content = if crlf { out.replace('\n', "\r\n") } else { out }.into_bytes();
    let (path, executable) = (path.to_owned(), target.executable);
    let action = if conflict {
        let reason = "a block changed locally and in the template: conflict markers written";
        Action::Conflict {
            path,
            content,
            executable,
            reason,
        }
    } else {
        Action::Merge {
            path,
            content,
            executable,
        }
    };
    (action, conflict, kept)
}

const MARKERS: &str = "a tpl3k block marker is missing or broken: fix it, then tpl3k sync";

/// A file's line in the new lock.
#[derive(Default)]
struct Entry {
    hash: String,
    deleted: bool,
    conflict: bool,
}

impl Entry {
    fn new(hash: &str) -> Self {
        Self {
            hash: hash.to_owned(),
            ..Self::default()
        }
    }
}

/// The 3-way merge of a file changed on both sides, and whether it is a conflict. Text is
/// merged with LF line endings, then given back the local file's (CRLF or LF). A binary file
/// is not merged: the local one is kept, the template's is written next to it.
fn merge(path: &str, base: &[u8], local: &[u8], target: &FileEntry) -> (Action, bool) {
    let text = |b: &[u8]| std::str::from_utf8(b).ok().map(|s| s.replace("\r\n", "\n"));
    let (Some(base), Some(ours), Some(theirs)) = (text(base), text(local), text(&target.content))
    else {
        let reason =
            "binary file changed locally and in the template: the template's version is next to it";
        let action = Action::Conflict {
            path: format!("{path}.tpl3k-new"),
            content: target.content.clone(),
            executable: target.executable,
            reason,
        };
        return (action, true);
    };
    let crlf = local.windows(2).any(|w| w == b"\r\n");
    let restore = |s: String| if crlf { s.replace('\n', "\r\n") } else { s }.into_bytes();
    let mut options = diffy::MergeOptions::new();
    options
        .set_conflict_style(diffy::ConflictStyle::Merge)
        .set_incomplete_hunk_style(diffy::IncompleteHunkStyle::Git);
    match options.merge(&base, &ours, &theirs) {
        Ok(merged) => (
            Action::Merge {
                path: path.to_owned(),
                content: restore(merged),
                executable: target.executable,
            },
            false,
        ),
        Err(conflicted) => {
            let labelled: String = conflicted
                .split_inclusive('\n')
                .map(|line| match line {
                    "<<<<<<< ours\n" => "<<<<<<< local\n",
                    ">>>>>>> theirs\n" => ">>>>>>> template\n",
                    _ => line,
                })
                .collect();
            let reason = "changed locally and in the template: conflict markers written";
            let action = Action::Conflict {
                path: path.to_owned(),
                content: restore(labelled),
                executable: target.executable,
                reason,
            };
            (action, true)
        }
    }
}

pub fn hash(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// A generated file, as `status` shows it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct FileStatus {
    pub path: String,
    pub owners: Vec<String>,
    pub state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Unchanged,
    Changed,
    Deleted,
    Conflict,
}

/// The state of each file of the lock; `local` holds those that exist in the project.
pub fn status(lock: &Lock, local: &BTreeMap<String, Vec<u8>>) -> Vec<FileStatus> {
    let state = |path: &str, file: &LockFile| match local.get(path) {
        _ if file.conflict => State::Conflict,
        None => State::Deleted,
        Some(c) if hash(c) == file.hash => State::Unchanged,
        Some(_) => State::Changed,
    };
    let status = |(path, file): (&String, &LockFile)| FileStatus {
        path: path.clone(),
        owners: file.owners.clone(),
        state: state(path, file),
    };
    lock.files.iter().map(status).collect()
}

/// Closes the conflict on `path` once its markers are gone and, for a binary file, once
/// `<path>.tpl3k-new` is (`new_file_left`): when the lock is read, no command for it.
pub fn resolve(
    lock: &mut Lock,
    path: &str,
    local: Option<&[u8]>,
    new_file_left: bool,
) -> Result<(), Error> {
    let fail = |reason| {
        Err(Error::CannotResolve {
            path: path.to_owned(),
            reason,
        })
    };
    let Some(file) = lock.files.get_mut(path).filter(|f| f.conflict) else {
        return fail("no open conflict");
    };
    let Some(local) = local else {
        return fail("the file is gone: `tpl3k sync --restore` writes the template's version");
    };
    if has_markers(local) {
        return fail("conflict markers are still in the file");
    }
    if file.strategy == Strategy::Append && !blocks_whole(local, &file.owners) {
        return fail(MARKERS);
    }
    if new_file_left {
        return fail("the template's version (.tpl3k-new) is still there: delete it once used");
    }
    file.conflict = false;
    Ok(())
}

const STILL_OPEN: &str =
    "still in conflict, left as it is: the template's new changes come once its markers are gone";

/// `=======` alone is also a Markdown heading underline: the outer markers decide.
fn has_markers(content: &[u8]) -> bool {
    let marker = |l: &str| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> ");
    String::from_utf8_lossy(content).lines().any(marker)
}

/// Text with LF line endings, to compare files whatever their line endings.
fn lf(content: &[u8]) -> String {
    String::from_utf8_lossy(content).replace("\r\n", "\n")
}

/// The `[files]` rules that set `field`, in order: their glob, its matcher and the value.
fn compile<'r, T>(
    rules: &'r IndexMap<String, FileRule>,
    field: impl Fn(&'r FileRule) -> Option<T>,
) -> Result<Vec<(&'r str, GlobMatcher, T)>, Error> {
    rules
        .iter()
        .filter_map(|(glob, rule)| field(rule).map(|v| (glob, v)))
        .map(|(glob, v)| {
            let matcher = Glob::new(glob)
                .map_err(|source| Error::Glob {
                    glob: glob.clone(),
                    source,
                })?
                .compile_matcher();
            Ok((glob.as_str(), matcher, v))
        })
        .collect()
}

/// Each rendered path and the layers that write it, in order: the only one that renders it,
/// the one the project's last matching `owner` names, or every one when all give it `append`
/// or all `deep-merge` (docs/design.md, #67). `warnings`: an exact path's `owner` that does not
/// render it, though only one layer does (its `when` may be false, #81).
fn compose(
    targets: &[Target],
    owners: &[(&str, GlobMatcher, &str)],
    rules: &[(&str, GlobMatcher, Strategy)],
    warnings: &mut Vec<String>,
) -> Result<BTreeMap<String, Vec<usize>>, Error> {
    let name = |i: usize| targets[i].layer.name.clone();
    let owner_error = |glob: &str, owner: &str, reason| Error::Owner {
        glob: glob.to_owned(),
        owner: owner.to_owned(),
        reason,
    };
    let unknown = owners
        .iter()
        .find(|(_, _, o)| !targets.iter().any(|t| t.layer.name == *o));
    if let Some((glob, _, owner)) = unknown {
        return Err(owner_error(glob, owner, "no such layer".to_owned()));
    }
    let mut renderers: BTreeMap<&String, Vec<usize>> = BTreeMap::new();
    for (i, target) in targets.iter().enumerate() {
        for path in target.tree.keys() {
            renderers.entry(path).or_default().push(i);
        }
    }
    // A path named exactly that no layer renders: a typo, or every `when` false.
    for (glob, _, owner) in owners {
        let exact = !glob.contains(['*', '?', '[', '{']);
        let ignored = strategy(rules, None, glob, "") == Strategy::Ignore;
        if exact && !ignored && !renderers.keys().any(|p| p == glob) {
            warnings.push(format!(
                "[files.{glob:?}] owner = {owner:?}: no layer renders {glob}"
            ));
        }
    }
    renderers
        .into_iter()
        .map(|(path, layers)| {
            let ignored = strategy(rules, None, path, "") == Strategy::Ignore;
            let mut rule = owners.iter().rev().find(|(_, m, _)| m.is_match(path));
            // A path named exactly that its owner does not render (its `when` false): said, then
            // as if no owner (#81).
            if let Some((glob, _, owner)) = rule
                && glob == path
                && !layers.iter().any(|&i| targets[i].layer.name == *owner)
            {
                if !ignored {
                    let others: Vec<_> = layers.iter().map(|&i| name(i)).collect();
                    warnings.push(format!(
                        "[files.{glob:?}] owner = {owner:?}: {owner} does not render {path}, {} \
                         does",
                        others.join(" and ")
                    ));
                }
                rule = None;
            }
            let of = |i: usize| {
                let source = &targets[i].tree[path].source;
                strategy(rules, Some(targets[i].spec), path, source)
            };
            let mismatch = layers.iter().find(|&&i| of(i) != of(layers[0]));
            let writers = match rule {
                // A glob settles only the paths several layers render; a path named exactly is
                // its owner's.
                Some((glob, _, owner)) if layers.len() > 1 || glob == path => layers
                    .iter()
                    .copied()
                    .find(|&i| targets[i].layer.name == *owner)
                    .map(|i| vec![i])
                    .ok_or_else(|| owner_error(glob, owner, format!("it does not render {path}"))),
                // Ignored by the project: nobody writes it.
                _ if ignored => Ok(vec![layers[0]]),
                _ if layers.len() == 1 => Ok(layers),
                _ if let Some(&other) = mismatch => Err(Error::StrategyMismatch {
                    path: path.clone(),
                    first: name(layers[0]),
                    second: name(other),
                }),
                _ if matches!(of(layers[0]), Strategy::Append | Strategy::DeepMerge) => Ok(layers),
                _ => Err(Error::LayerCollision {
                    path: path.clone(),
                    first: name(layers[0]),
                    second: name(layers[1]),
                }),
            }?;
            Ok((path.clone(), writers))
        })
        .collect()
}

/// deep-merge's list mode: the project's last matching rule, else the layers' templates,
/// which must agree, else `replace` (docs/design.md, #69).
fn lists_mode(
    project: &[(&str, GlobMatcher, Lists)],
    targets: &[Target],
    layers: &[usize],
    path: &str,
) -> Result<Lists, Error> {
    if let Some((_, _, mode)) = project.iter().rev().find(|(_, m, _)| m.is_match(path)) {
        return Ok(*mode);
    }
    let of = |i: usize| {
        let source = &targets[i].tree[path].source;
        let mode = targets[i].spec.rule(path, source, |r| r.lists);
        mode.unwrap_or_default()
    };
    match layers.iter().find(|&&i| of(i) != of(layers[0])) {
        Some(&other) => Err(Error::ListsMismatch {
            path: path.to_owned(),
            first: targets[layers[0]].layer.name.clone(),
            second: targets[other].layer.name.clone(),
        }),
        None => Ok(of(layers[0])),
    }
}

/// The project's last matching `[files]` rule, else the template's, else `merge`.
fn strategy(
    rules: &[(&str, GlobMatcher, Strategy)],
    spec: Option<&TemplateSpec>,
    path: &str,
    source: &str,
) -> Strategy {
    let project = rules
        .iter()
        .rev()
        .find(|(_, m, _)| m.is_match(path))
        .map(|(_, _, s)| *s);
    let template = || spec?.rule(path, source, |r| r.strategy);
    project.or_else(template).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::{prop, prop_assert, prop_assert_eq, proptest};
    use proptest::strategy::Strategy as _;

    fn spec(files: &str) -> TemplateSpec {
        TemplateSpec::parse(&format!("[template]\nname = \"t\"\n{files}")).unwrap()
    }

    fn tree(files: &[(&str, &str)]) -> Tree {
        files
            .iter()
            .map(|(p, c)| {
                let entry = FileEntry {
                    content: c.as_bytes().to_vec(),
                    executable: false,
                    source: p.to_string(),
                };
                (p.to_string(), entry)
            })
            .collect()
    }

    fn rules(text: &str) -> IndexMap<String, FileRule> {
        let manifest: crate::model::Manifest = toml::from_str(text).unwrap();
        manifest.files
    }

    /// A project on disk and the CLI's cache, in memory.
    #[derive(Default)]
    struct World {
        files: BTreeMap<String, Vec<u8>>,
        bases: BTreeMap<String, Vec<u8>>,
        lock: Lock,
    }

    impl World {
        fn with(files: &[(&str, &str)]) -> Self {
            let files = files
                .iter()
                .map(|(p, c)| (p.to_string(), c.as_bytes().to_vec()))
                .collect();
            Self {
                files,
                ..Self::default()
            }
        }

        fn set(&mut self, path: &str, content: &str) {
            self.files.insert(path.into(), content.as_bytes().to_vec());
        }

        fn text(&self, path: &str) -> String {
            String::from_utf8(self.files[path].clone()).unwrap()
        }

        fn try_sync(
            &mut self,
            spec: &TemplateSpec,
            t: &Tree,
            rules: &IndexMap<String, FileRule>,
            restore: Option<&str>,
        ) -> Result<Plan, Error> {
            self.sync_layers(spec, &[("t", t)], rules, restore, None)
        }

        /// Layers of one template, in order; `only`: `sync <name>`.
        fn sync_layers(
            &mut self,
            spec: &TemplateSpec,
            layers: &[(&str, &Tree)],
            rules: &IndexMap<String, FileRule>,
            restore: Option<&str>,
            only: Option<&str>,
        ) -> Result<Plan, Error> {
            let targets = layers
                .iter()
                .map(|(name, tree)| Target {
                    layer: LockLayer {
                        name: (*name).into(),
                        src: format!("../{name}"),
                        resolved_version: None,
                        commit: None,
                        path: None,
                        answers: toml::Table::new(),
                        exports: toml::Table::new(),
                    },
                    spec,
                    tree,
                })
                .collect();
            let inputs = Inputs {
                local: &self.files,
                bases: &self.bases,
                restore,
                layer: only,
            };
            let p = plan(targets, rules, &self.lock, inputs)?;
            // What the CLI does: apply, cache the renderings, keep the lock.
            for action in &p.actions {
                match action {
                    Action::Write { path, content, .. }
                    | Action::Merge { path, content, .. }
                    | Action::Conflict { path, content, .. } => {
                        self.files.insert(path.clone(), content.clone());
                    }
                    Action::Delete { path } => {
                        self.files.remove(path);
                    }
                    Action::Move { from, path } => {
                        let content = self.files.remove(from).unwrap();
                        self.files.insert(path.clone(), content);
                    }
                    Action::Skip { .. } | Action::StillOpen { .. } | Action::Chmod { .. } => {}
                }
            }
            let rendered = layers.iter().flat_map(|(_, t)| t.values());
            for content in rendered.map(|e| &e.content).chain(&p.composed) {
                self.bases.insert(hash(content), content.clone());
            }
            self.lock = p.lock.clone();
            Ok(p)
        }

        fn sync(
            &mut self,
            spec: &TemplateSpec,
            t: &Tree,
            rules: &IndexMap<String, FileRule>,
        ) -> Vec<String> {
            let p = self.try_sync(spec, t, rules, None).unwrap();
            kinds(&p)
        }
    }

    fn kinds(p: &Plan) -> Vec<String> {
        p.actions
            .iter()
            .map(|a| match a {
                Action::Write {
                    path,
                    replaces_changes: false,
                    ..
                } => format!("write {path}"),
                Action::Write { path, .. } => format!("overwrite {path}"),
                Action::Merge { path, .. } => format!("merge {path}"),
                Action::Conflict { path, .. } => format!("conflict {path}"),
                Action::StillOpen { path, .. } => format!("open {path}"),
                Action::Delete { path } => format!("delete {path}"),
                Action::Move { from, path } => format!("move {from} {path}"),
                Action::Skip { path, .. } => format!("skip {path}"),
                Action::Chmod { path, executable } => format!("chmod {path} {executable}"),
            })
            .collect()
    }

    /// One file rendered at `path` from the source `s/{{ n }}`.
    fn at(path: &str, content: &str) -> Tree {
        let mut t = tree(&[(path, content)]);
        t.get_mut(path).unwrap().source = "s/{{ n }}".into();
        t
    }

    #[test]
    fn a_file_a_migration_moved_keeps_its_base() {
        let s = spec("");
        let rules = IndexMap::new();
        let mut w = World::default();
        w.sync(
            &s,
            &tree(&[("app.py", "a\nb\nc\n"), ("other", "x\n")]),
            &rules,
        );
        w.set("app.py", "mine\nb\nc\n");
        // The command: `mv app.py main.py`.
        let before = w.files.clone();
        let content = w.files.remove("app.py").unwrap();
        w.files.insert("main.py".into(), content);
        let new = tree(&[("main.py", "a\nb\nnew\n"), ("other", "x\n")]);
        let layer = LockLayer {
            name: "t".into(),
            src: "../t".into(),
            resolved_version: None,
            commit: None,
            path: None,
            answers: toml::Table::new(),
            exports: toml::Table::new(),
        };
        let targets = [Target {
            layer,
            spec: &s,
            tree: &new,
        }];
        let mut lock = w.lock.clone();
        follow_moves(&mut lock, &targets, &before, &w.files.clone());
        assert_eq!(lock.files["app.py"].source, "main.py");
        w.lock = lock;
        w.sync(&s, &new, &rules);
        assert_eq!(w.text("main.py"), "mine\nb\nnew\n");
        assert!(!w.files.contains_key("app.py"));
    }

    #[test]
    fn a_changed_file_follows_its_new_path() {
        let (s, r) = (spec(""), IndexMap::new());
        let v1 = "x = old\n\n\n\nend\n";
        let v2 = "x = new\n\n\n\nend\n";
        let start = |local: Option<&str>| {
            let mut w = World::default();
            w.sync(&s, &at("old", v1), &r);
            match local {
                Some(text) => w.set("old", text),
                None => _ = w.files.remove("old"),
            }
            w
        };
        let mine = format!("{v1}mine\n");

        // Merged at the new path; then nothing more to do.
        let mut w = start(Some(&mine));
        assert_eq!(
            w.sync(&s, &at("new", v2), &r),
            ["move old new", "merge new"]
        );
        assert_eq!(w.text("new"), format!("{v2}mine\n"));
        assert!(!w.files.contains_key("old") && !w.lock.files.contains_key("old"));
        assert!(w.sync(&s, &at("new", v2), &r).is_empty());

        // The same content in the template: moved only. Overlapping: a conflict there.
        let mut w = start(Some(&mine));
        assert_eq!(w.sync(&s, &at("new", v1), &r), ["move old new"]);
        assert_eq!(w.text("new"), mine);
        let mut w = start(Some("x = mine\n\n\n\nend\n"));
        assert_eq!(
            w.sync(&s, &at("new", v2), &r),
            ["move old new", "conflict new"]
        );
        // Moved again with its markers: still open.
        let p = w.try_sync(&s, &at("newer", v2), &r, None).unwrap();
        assert_eq!(kinds(&p), ["move new newer"]);
        assert!(w.lock.files["newer"].conflict);

        // Unchanged: as before.
        let mut w = start(Some(v1));
        assert_eq!(w.sync(&s, &at("new", v2), &r), ["write new", "delete old"]);

        // Deleted: stays deleted, and can be restored.
        let mut w = start(None);
        assert_eq!(w.sync(&s, &at("new", v2), &r), ["skip new"]);
        let p = w.try_sync(&s, &at("new", v2), &r, Some("new")).unwrap();
        assert_eq!(kinds(&p), ["write new"]);

        // Already moved by the user (or by an interrupted sync).
        let mut w = start(None);
        w.set("new", &mine);
        assert_eq!(w.sync(&s, &at("new", v2), &r), ["merge new"]);
        assert_eq!(w.text("new"), format!("{v2}mine\n"));

        // The user's own file there, nothing in common: shown, not taken for the moved one.
        let mut w = start(None);
        w.set("new", "other\n");
        assert_eq!(w.sync(&s, &at("new", v1), &r), ["conflict new"]);

        // A conflict without markers (a binary, its `.tpl3k-new` next to it): not moved.
        let mut w = start(Some("text now\n"));
        w.lock.files.get_mut("old").unwrap().conflict = true;
        assert_eq!(w.sync(&s, &at("new", v1), &r), ["write new", "skip old"]);

        // Another file there: never replaced, the old one kept.
        let mut w = start(Some(&mine));
        w.set("new", "other\n");
        assert_eq!(w.sync(&s, &at("new", v2), &r), ["conflict new", "skip old"]);
        assert_eq!(w.text("old"), mine);

        // Only the case changes: macOS and Windows show one file under both names.
        let mut w = start(Some(v1));
        w.set("OLD", v1);
        assert_eq!(
            w.sync(&s, &at("OLD", v2), &r),
            ["move old OLD", "write OLD"]
        );
    }

    #[test]
    fn template_globs_match_the_generated_path() {
        let s = spec(
            "[files.\"d/*\"]\nstrategy = \"create-only\"\n\
             [files.\"s/{{ n }}\"]\nlists = \"union\"\n\
             [files.\"d/b\"]\nstrategy = \"overwrite\"\n",
        );
        let of = |path: &str, source: &str| strategy(&[], Some(&s), path, source);
        assert_eq!(
            of("d/a", "d/{% if x %}a{% endif %}.j2"),
            Strategy::CreateOnly
        );
        // The last match that sets a strategy: one with `lists` alone does not hide it.
        assert_eq!(of("d/b", "d/b"), Strategy::Overwrite);
        assert_eq!(of("d/c", "s/{{ n }}"), Strategy::CreateOnly);
        assert_eq!(of("e/a", "e/a"), Strategy::Merge);
        // The project's rules win.
        let r = rules("[files.\"d/a\"]\nstrategy = \"merge\"\n");
        let r = compile(&r, |r| r.strategy).unwrap();
        assert_eq!(strategy(&r, Some(&s), "d/a", "d/a"), Strategy::Merge);
    }

    #[test]
    fn a_create_only_file_no_longer_generated() {
        let s = spec("[files.k]\nstrategy = \"create-only\"\n");
        let (r, v1, gone) = (IndexMap::new(), tree(&[("k", "1\n")]), tree(&[]));

        // Never changed, even when the template has since: deleted.
        let mut w = World::default();
        w.sync(&s, &v1, &r);
        w.sync(&s, &tree(&[("k", "2\n")]), &r);
        assert_eq!(w.text("k"), "1\n");
        assert_eq!(w.sync(&s, &gone, &r), ["delete k"]);

        // Changed: kept, and said once.
        let mut w = World::default();
        w.sync(&s, &v1, &r);
        w.set("k", "mine\n");
        assert_eq!(w.sync(&s, &gone, &r), ["skip k"]);
        assert_eq!(w.text("k"), "mine\n");
        assert!(w.sync(&s, &gone, &r).is_empty());

        // There before tpl3k, never changed since: the user's, kept.
        let mut w = World::with(&[("k", "mine\n")]);
        w.sync(&s, &v1, &r);
        assert_eq!(w.sync(&s, &gone, &r), ["skip k"]);
        assert_eq!(w.text("k"), "mine\n");

        // Its rendering not known any more (a fresh clone): kept.
        let mut w = World::default();
        w.sync(&s, &v1, &r);
        w.bases.clear();
        assert_eq!(w.sync(&s, &gone, &r), ["skip k"]);
        assert_eq!(w.text("k"), "1\n");
    }

    #[test]
    fn the_template_changes_the_case_of_a_name() {
        // macOS and Windows show the one file under both names.
        let (r, v1, v2) = (
            IndexMap::new(),
            tree(&[("Readme", "1\n")]),
            tree(&[("README", "1\n")]),
        );
        for rule in ["", "[files.X]\nstrategy = \"create-only\"\n"] {
            let (s1, s2) = (
                spec(&rule.replace('X', "Readme")),
                spec(&rule.replace('X', "README")),
            );
            let mut w = World::default();
            w.sync(&s1, &v1, &r);
            w.set("README", "1\n");
            assert_eq!(w.sync(&s2, &v2, &r), ["move Readme README"], "{rule}");
            assert!(w.lock.files.contains_key("README") && w.lock.files.len() == 1);
        }
    }

    #[test]
    fn moves_by_strategy_and_layer() {
        let r = IndexMap::new();
        // create-only: the user's file, moved even unchanged. append: its blocks too.
        let s = spec("[files.\"s/{{ n }}\"]\nstrategy = \"create-only\"\n");
        let mut w = World::default();
        w.sync(&s, &at("old", "1\n"), &r);
        assert_eq!(w.sync(&s, &at("new", "2\n"), &r), ["move old new"]);
        assert_eq!(w.text("new"), "1\n");

        let s = spec("[files.\"s/{{ n }}\"]\nstrategy = \"append\"\n");
        let mut w = World::default();
        w.sync(&s, &at("old", "1\n"), &r);
        w.set("old", &format!("mine\n{}", w.text("old")));
        assert_eq!(
            w.sync(&s, &at("new", "2\n"), &r),
            ["move old new", "merge new"]
        );
        assert_eq!(w.text("new"), format!("mine\n{}", wrap("t", "2\n")));

        // A loop's item replaced by another, the new path ignored, another layer synced
        // (`sync <name>`) or another layer's file: not a move.
        let s = spec("");
        let looped = spec("[files.\"s/{{ n }}\"]\nfor = \"n in l\"\n");
        let ignored = rules("[files.new]\nstrategy = \"ignore\"\n");
        let (old, new, none) = (at("old", "1\n"), at("new", "1\n"), tree(&[]));
        let cases = [
            (&looped, &r, [("a", &new), ("b", &none)], None),
            (&s, &ignored, [("a", &new), ("b", &none)], None),
            (&s, &r, [("a", &new), ("b", &none)], Some("b")),
            (&s, &r, [("a", &none), ("b", &new)], None),
        ];
        for (i, (s, rules, layers, only)) in cases.into_iter().enumerate() {
            let mut w = World::default();
            w.sync_layers(s, &[("a", &old), ("b", &none)], &r, None, None)
                .unwrap();
            w.set("old", "mine\n");
            w.sync_layers(s, &layers, rules, None, only).unwrap();
            assert_eq!(w.text("old"), "mine\n", "case {i}");
        }
    }

    #[test]
    fn follows_the_decision_table() {
        let (s, r) = (spec(""), IndexMap::new());
        let mut w = World::default();
        let v1 = tree(&[
            ("a", "1\n"),
            ("b", "1\n"),
            ("c", "1\n"),
            ("d", "1\n"),
            ("e", "1\n"),
        ]);
        assert_eq!(
            w.sync(&s, &v1, &r),
            ["write a", "write b", "write c", "write d", "write e"]
        );
        assert_eq!(w.lock.files["a"].hash, hash(b"1\n"));

        // b changed locally only, c locally and in the template, d deleted locally,
        // e changed locally to the new content, a changed in the template only.
        w.set("b", "local\n");
        w.set("c", "local\n");
        w.files.remove("d");
        w.set("e", "2\n");
        let v2 = tree(&[
            ("a", "2\n"),
            ("b", "1\n"),
            ("c", "2\n"),
            ("d", "1\n"),
            ("e", "2\n"),
        ]);
        assert_eq!(w.sync(&s, &v2, &r), ["write a", "conflict c", "skip d"]);
        assert_eq!(w.text("b"), "local\n");
        assert_eq!(
            w.text("c"),
            "<<<<<<< local\nlocal\n=======\n2\n>>>>>>> template\n"
        );
        assert!(w.lock.files["c"].conflict);
        assert_eq!(
            w.lock.files["c"].hash,
            hash(b"2\n"),
            "the next base: the template's rendering"
        );
        assert!(w.lock.files["d"].deleted);

        // Again: nothing; the conflict stays open, the deletion is not reported twice.
        let lock = w.lock.clone();
        assert!(w.sync(&s, &v2, &r).is_empty());
        assert_eq!(w.lock, lock);

        // --restore writes d again; a path that is not deleted cannot be restored.
        let p = w.try_sync(&s, &v2, &r, Some("d")).unwrap();
        assert_eq!(kinds(&p), ["write d"]);
        assert!(!w.lock.files["d"].deleted);
        let p = w.try_sync(&s, &v2, &r, Some("a"));
        assert!(matches!(p, Err(Error::NothingToRestore(_))));

        // `sync o --restore`: a deleted file of another layer is named with its layer.
        w.files.remove("d");
        let o = tree(&[("o", "1\n")]);
        for (path, other) in [("d", true), ("a", false)] {
            match w.sync_layers(&s, &[("t", &v2), ("o", &o)], &r, Some(path), Some("o")) {
                Err(Error::RestoreOtherLayer { layer, .. }) => assert!(other && layer == "t"),
                Err(Error::NothingToRestore(_)) => assert!(!other),
                p => panic!("{path}: {p:?}"),
            }
        }
        // Ignored since: its own layer would not restore it either.
        let ignored = rules("[files.d]\nstrategy = \"ignore\"\n");
        let layers = [("t", &v2), ("o", &o)];
        let p = w.sync_layers(&s, &layers, &ignored, Some("d"), Some("o"));
        assert!(matches!(p, Err(Error::NothingToRestore(_))));
        w.try_sync(&s, &v2, &r, Some("d")).unwrap();

        // b and c no longer generated: changed locally, kept; a unchanged, deleted.
        let v3 = tree(&[("d", "1\n"), ("e", "2\n")]);
        assert_eq!(w.sync(&s, &v3, &r), ["delete a", "skip b", "skip c"]);
        assert_eq!(w.lock.files.keys().collect::<Vec<_>>(), ["d", "e"]);
    }

    #[test]
    fn merges_text_and_keeps_binaries() {
        let (s, r) = (spec(""), IndexMap::new());
        let mut w = World::default();
        let v1 = tree(&[("t", "a\nb\nc\nd\n"), ("crlf", "a\nb\nc\n"), ("bin", "x")]);
        w.sync(&s, &v1, &r);

        // Changes far apart merge; a CRLF local file keeps its line endings.
        w.set("t", "A\nb\nc\nd\n");
        w.set("crlf", "a\r\nb\r\nc\r\nlocal\r\n");
        w.files.insert("bin".into(), vec![0xff, 1]);
        let v2 = tree(&[("t", "a\nb\nc\nD\n"), ("crlf", "A\nb\nc\n"), ("bin", "y")]);
        assert_eq!(
            w.sync(&s, &v2, &r),
            ["conflict bin.tpl3k-new", "merge crlf", "merge t"]
        );
        assert_eq!(w.text("t"), "A\nb\nc\nD\n");
        assert_eq!(w.text("crlf"), "A\r\nb\r\nc\r\nlocal\r\n");
        assert_eq!(w.files["bin"], [0xff, 1], "the local binary is kept");
        assert_eq!(w.text("bin.tpl3k-new"), "y");
        assert!(w.lock.files["bin"].conflict && !w.lock.files["t"].conflict);

        // An open conflict stays open when its markers merge cleanly with a new version.
        w.set(
            "t",
            "<<<<<<< local\nA\n=======\na\n>>>>>>> template\nb\nc\nD\n",
        );
        w.lock.files.get_mut("t").unwrap().conflict = true;
        let v2b = tree(&[("t", "a\nb\nc\nD2\n"), ("crlf", "A\nb\nc\n"), ("bin", "y")]);
        assert_eq!(w.sync(&s, &v2b, &r), ["merge t"]);
        assert!(w.lock.files["t"].conflict);
        w.sync(&s, &v2, &r);

        // A missing base (another machine) merges as if empty: a conflict.
        w.bases.clear();
        w.set("t", "A\nb\nc\nD\nlocal\n");
        let v3 = tree(&[("t", "a\nb\nc\nd\n"), ("crlf", "A\nb\nc\n"), ("bin", "y")]);
        assert_eq!(w.sync(&s, &v3, &r), ["conflict t"]);
        assert!(w.text("t").starts_with("<<<<<<< local\n"));
    }

    #[test]
    fn conflict_markers_never_nest() {
        let s = spec("[files.i]\nstrategy = \"append\"\n");
        let r = IndexMap::new();
        let mut w = World::default();
        let version = |v: &str| tree(&[("i", v), ("t", &format!("a\n{v}b\n"))]);
        w.sync(&s, &version("1\n"), &r);
        for path in ["i", "t"] {
            let mine = w.text(path).replace("1\n", "mine\n");
            w.set(path, &mine);
        }
        assert_eq!(
            w.sync(&s, &version("2\n"), &r),
            ["conflict i", "conflict t"]
        );
        let open = (w.text("i"), w.text("t"));

        // Still open: said again, left as it is, however many times.
        for _ in 0..2 {
            assert_eq!(w.sync(&s, &version("3\n"), &r), ["open i", "open t"]);
            assert_eq!((w.text("i"), w.text("t")), open);
            assert!(w.lock.files["t"].conflict && w.lock.files["i"].conflict);
        }

        // A layer added to `i` meanwhile: its block is not there, so the lock does not say so.
        let layers = version("3\n");
        let other = tree(&[("i", "other\n")]);
        let p = w
            .sync_layers(&s, &[("t", &layers), ("o", &other)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["open i", "open t"]);
        assert_eq!(w.lock.files["i"].owners, ["t"]);

        // Fixed and resolved: the version left aside comes, against the right base.
        for path in ["i", "t"] {
            let text = w.text(path);
            let (before, rest) = text.split_once("<<<<<<< local\n").unwrap();
            let after = rest.split_once(">>>>>>> template\n").unwrap().1;
            let fixed = format!("{before}2\n{after}");
            w.set(path, &fixed);
            resolve(&mut w.lock, path, Some(fixed.as_bytes()), false).unwrap();
        }
        assert_eq!(w.sync(&s, &version("3\n"), &r), ["write i", "write t"]);
        assert_eq!(w.text("t"), "a\n3\nb\n");
        assert!(!w.lock.files["t"].conflict && !w.lock.files["i"].conflict);
    }

    #[test]
    fn a_broken_block_does_not_lose_the_templates_change() {
        let s = spec("[files.i]\nstrategy = \"append\"\n");
        let r = IndexMap::new();
        let mut w = World::default();
        w.sync(&s, &tree(&[("i", "1\n")]), &r);
        let whole = w.text("i");
        w.set("i", &whole.replace("# <<< tpl3k:", "# tpl3k:"));
        let v2 = tree(&[("i", "2\n")]);
        assert_eq!(w.sync(&s, &v2, &r), ["open i"]);
        assert!(w.lock.files["i"].conflict);

        w.set("i", &whole);
        resolve(&mut w.lock, "i", Some(whole.as_bytes()), false).unwrap();
        assert_eq!(w.sync(&s, &v2, &r), ["write i"]);
        assert!(w.text("i").contains("\n2\n"));
    }

    #[test]
    fn strategies_and_project_rules() {
        let s =
            spec("[files.o]\nstrategy = \"overwrite\"\n[files.k]\nstrategy = \"create-only\"\n");
        let r = rules(
            "[files.\"i*\"]\nstrategy = \"ignore\"\n[files.\"*2\"]\nstrategy = \"overwrite\"\n",
        );
        let mut w = World::with(&[("k", "mine\n"), ("m", "mine\n"), ("x2", "mine\n")]);
        let v1 = tree(&[
            ("o", "1\n"),
            ("k", "1\n"),
            ("m", "1\n"),
            ("i1", "1\n"),
            ("i2", "1\n"),
            ("x2", "1\n"),
        ]);
        // k exists: adopted as is; m exists and differs: added by both, a conflict; i1
        // ignored; i2: the last matching rule wins, overwrite; x2 exists, overwrite: replaced.
        assert_eq!(
            w.sync(&s, &v1, &r),
            ["write i2", "conflict m", "write o", "overwrite x2"]
        );
        assert_eq!(w.text("k"), "mine\n");
        assert_eq!(
            w.text("m"),
            "<<<<<<< local\nmine\n=======\n1\n>>>>>>> template\n"
        );
        assert!(!w.lock.files.contains_key("i1"));

        w.set("o", "local\n");
        w.set("k", "local\n");
        let v2 = tree(&[
            ("o", "2\n"),
            ("k", "2\n"),
            ("m", "1\n"),
            ("i1", "2\n"),
            ("i2", "1\n"),
            ("x2", "1\n"),
        ]);
        assert_eq!(w.sync(&s, &v2, &r), ["overwrite o"]);
        assert_eq!(w.text("o"), "2\n");
        let mut v3 = v2.clone();
        v3.get_mut("k").unwrap().executable = true;
        assert!(
            w.sync(&s, &v3, &r).is_empty(),
            "create-only: no chmod either"
        );
        assert_eq!(w.text("k"), "local\n", "create-only: never updated");
    }

    #[test]
    fn status_and_resolve() {
        let (s, r) = (spec(""), IndexMap::new());
        let mut w = World::default();
        let v1 = tree(&[("a", "1\n"), ("b", "1\n"), ("c", "1\n"), ("d", "1\n")]);
        w.sync(&s, &v1, &r);
        w.set("b", "local\n");
        w.files.remove("c");
        w.set("d", "local\n");
        w.sync(
            &s,
            &tree(&[("a", "1\n"), ("b", "1\n"), ("c", "1\n"), ("d", "2\n")]),
            &r,
        );
        let states: Vec<_> = status(&w.lock, &w.files)
            .into_iter()
            .map(|f| (f.path, f.state))
            .collect();
        let expected = [
            ("a", State::Unchanged),
            ("b", State::Changed),
            ("c", State::Deleted),
            ("d", State::Conflict),
        ];
        assert_eq!(states, expected.map(|(p, s)| (p.to_owned(), s)));

        let refused = |lock: &mut Lock, path, local: &str, new_file_left| {
            let err = resolve(lock, path, Some(local.as_bytes()), new_file_left).unwrap_err();
            assert!(matches!(err, Error::CannotResolve { .. }), "{err}");
        };
        refused(&mut w.lock, "a", "1\n", false);
        let markers = w.text("d");
        refused(&mut w.lock, "d", &markers, false);
        refused(&mut w.lock, "d", "fixed\r\n>>>>>>> template\r\n", false);
        let err = resolve(&mut w.lock, "d", None, false).unwrap_err();
        assert!(matches!(err, Error::CannotResolve { .. }), "{err}");
        refused(&mut w.lock, "d", "fixed\n", true);
        resolve(&mut w.lock, "d", Some(b"fixed\n"), false).unwrap();
        assert!(!w.lock.files["d"].conflict);
    }

    #[test]
    fn a_conflict_closes_when_the_merge_gives_the_template() {
        let (s, r) = (spec(""), IndexMap::new());
        let mut w = World::with(&[("f", "local\r\n")]);
        w.sync(&s, &tree(&[("f", "a\n")]), &r);
        assert!(w.lock.files["f"].conflict);
        // Fixed by hand to the next version, in CRLF: the next sync closes it.
        w.set("f", "b\r\n");
        assert_eq!(w.sync(&s, &tree(&[("f", "b\n")]), &r), ["merge f"]);
        assert!(!w.lock.files["f"].conflict);
    }

    #[test]
    fn follows_the_executable_bit() {
        let (s, r) = (spec(""), IndexMap::new());
        let mut w = World::default();
        let exec = |files: &[(&str, &str)], x: bool| {
            let mut t = tree(files);
            t.values_mut().for_each(|e| e.executable = x);
            t
        };
        w.sync(&s, &exec(&[("a", "1\n"), ("d", "1\n")], false), &r);
        assert!(!w.lock.files["a"].executable);
        // The bit alone: chmod, recorded; a file deleted locally stays deleted.
        w.files.remove("d");
        let v2 = exec(&[("a", "1\n"), ("d", "1\n")], true);
        assert_eq!(w.sync(&s, &v2, &r), ["chmod a true", "skip d"]);
        assert!(w.lock.files["a"].executable);
        assert!(w.sync(&s, &v2, &r).is_empty());
        // The bit and the content: the write, then the chmod that can take the bit off.
        let v3 = exec(&[("a", "2\n"), ("d", "1\n")], false);
        assert_eq!(w.sync(&s, &v3, &r), ["write a", "chmod a false"]);
    }

    #[test]
    fn layers_compose_and_the_project_settles_collisions() {
        let s = spec("");
        let mut w = World::default();
        let base = tree(&[("a", "1\n"), ("shared", "base\n")]);
        let py = tree(&[("b", "1\n"), ("shared", "py\n")]);
        let layers = [("base", &base), ("py", &py)];
        let sync = |w: &mut World, text: &str| w.sync_layers(&s, &layers, &rules(text), None, None);

        // Two layers on one path: an error naming both, before any write.
        let err = sync(&mut w, "").unwrap_err();
        assert!(
            matches!(&err, Error::LayerCollision { path, first, second }
                if path == "shared" && first == "base" && second == "py"),
            "{err}"
        );
        assert!(w.files.is_empty());
        // An owner that is not a layer.
        let err = sync(&mut w, "[files.shared]\nowner = \"nope\"\n").unwrap_err();
        assert!(matches!(err, Error::Owner { .. }), "{err}");
        // On an exact path only another layer renders (its `when` false): a warning, that layer
        // writes it (#81).
        let both = "[files.shared]\nowner = \"py\"\n[files.a]\nowner = \"py\"\n";
        let p = sync(&mut w, both).unwrap();
        assert_eq!(
            p.warnings,
            ["[files.\"a\"] owner = \"py\": py does not render a, base does"]
        );
        // A typo in the path, said too; ignored by the project, not.
        let typo = "[files.shared]\nowner = \"py\"\n[files.nope]\nowner = \"py\"\n";
        let p = sync(&mut w, typo).unwrap();
        assert_eq!(
            p.warnings,
            ["[files.\"nope\"] owner = \"py\": no layer renders nope"]
        );
        let ignored =
            "[files.shared]\nowner = \"py\"\n[files.a]\nowner = \"py\"\nstrategy = \"ignore\"\n";
        assert!(sync(&mut w, ignored).unwrap().warnings.is_empty());
        assert_eq!(p.lock.files["a"].owners, ["base"]);
        w = World::default();

        // A path the project ignores is no collision.
        let p = sync(&mut w, "[files.shared]\nstrategy = \"ignore\"\n").unwrap();
        assert_eq!(kinds(&p), ["write a", "write b"]);
        w = World::default();

        // A glob settles only the paths several layers render.
        let p = sync(&mut w, "[files.\"*\"]\nowner = \"py\"\n").unwrap();
        assert_eq!(kinds(&p), ["write a", "write b", "write shared"]);
        assert_eq!(w.text("shared"), "py\n");
        let owners = |w: &World, p: &str| w.lock.files[p].owners.clone();
        assert_eq!(
            (owners(&w, "a"), owners(&w, "shared")),
            (vec!["base".into()], vec!["py".into()])
        );
        let names: Vec<_> = w.lock.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["base", "py"]);

        // `sync <name>`: only that layer's files; the others' stay as locked.
        let rules_py = rules("[files.shared]\nowner = \"py\"\n");
        let base2 = tree(&[("a", "2\n"), ("shared", "base\n")]);
        let py2 = tree(&[("b", "2\n"), ("shared", "py\n")]);
        let lock = w.lock.clone();
        let layers2 = [("base", &base2), ("py", &py2)];
        let p = w
            .sync_layers(&s, &layers2, &rules_py, None, Some("base"))
            .unwrap();
        assert_eq!(kinds(&p), ["write a"]);
        assert_eq!(w.lock.files["b"], lock.files["b"]);
        assert_eq!(w.lock.layers, lock.layers);

        // A layer removed: its files changed locally kept, the others deleted; a path
        // another layer renders goes to that one.
        w.set("b", "local\n");
        let only_base = [("base", &base2)];
        let p = w
            .sync_layers(&s, &only_base, &IndexMap::new(), None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["write shared", "skip b"]);
        assert_eq!(w.text("shared"), "base\n");
        assert_eq!(owners(&w, "shared"), ["base"]);
        assert_eq!(w.lock.files.keys().collect::<Vec<_>>(), ["a", "shared"]);
        assert_eq!(w.lock.layers.len(), 1);
    }

    #[test]
    fn append_composes_blocks_and_keeps_them_whole() {
        let s = spec("[files.\".gitignore\"]\nstrategy = \"append\"\n");
        let r = IndexMap::new();
        let mut w = World::default();
        let base = tree(&[(".gitignore", "target/\n")]);
        let py = tree(&[(".gitignore", "__pycache__/")]);
        let p = w
            .sync_layers(&s, &[("base", &base), ("py", &py)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["write .gitignore"]);
        let blocks = "# >>> tpl3k:base (managed, do not edit inside)\ntarget/\n# <<< tpl3k:base\n\
                      # >>> tpl3k:py (managed, do not edit inside)\n__pycache__/\n# <<< tpl3k:py\n";
        assert_eq!(w.text(".gitignore"), blocks);
        assert_eq!(w.lock.files[".gitignore"].owners, ["base", "py"]);

        // A line of the user's, outside the blocks, stays; a block's change is merged in.
        w.set(".gitignore", &format!("{blocks}local\n"));
        let py2 = tree(&[(".gitignore", "__pycache__/\n.venv/\n")]);
        let p = w
            .sync_layers(&s, &[("base", &base), ("py", &py2)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["merge .gitignore"]);
        let text = w.text(".gitignore");
        assert!(text.contains(".venv/\n# <<< tpl3k:py\nlocal\n"), "{text}");

        // A marker deleted: a conflict, the file left as it is.
        let broken = text.replace("# <<< tpl3k:py\n", "");
        w.set(".gitignore", &broken);
        let p = w
            .sync_layers(&s, &[("base", &base), ("py", &py2)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["conflict .gitignore"]);
        assert_eq!(w.text(".gitignore"), broken);
        assert!(w.lock.files[".gitignore"].conflict);

        // A layer removed: its unchanged block goes, the user's line stays.
        let mut w = World::default();
        w.sync_layers(&s, &[("base", &base), ("py", &py)], &r, None, None)
            .unwrap();
        w.set(".gitignore", &format!("{blocks}local\n"));
        let p = w
            .sync_layers(&s, &[("base", &base)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["merge .gitignore"]);
        let only_base =
            "# >>> tpl3k:base (managed, do not edit inside)\ntarget/\n# <<< tpl3k:base\nlocal\n";
        assert_eq!(w.text(".gitignore"), only_base);
        assert_eq!(w.lock.files[".gitignore"].owners, ["base"]);

        // A layer added: its block after the last one, the user's line still after it.
        let p = w
            .sync_layers(&s, &[("base", &base), ("py", &py)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["merge .gitignore"]);
        assert_eq!(w.text(".gitignore"), format!("{blocks}local\n"));

        // A removed layer's block changed locally: kept, and said.
        let edited = format!("{blocks}local\n").replace("__pycache__/\n", "mine\n");
        w.set(".gitignore", &edited);
        let p = w
            .sync_layers(&s, &[("base", &base)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["skip .gitignore", "merge .gitignore"]);
        assert!(w.text(".gitignore").contains("mine\n# <<< tpl3k:py\n"));

        // A .gitignore already there, without blocks: the blocks go at its end.
        let mut w = World::with(&[(".gitignore", "mine")]);
        w.sync_layers(&s, &[("base", &base)], &r, None, None)
            .unwrap();
        assert!(w.text(".gitignore").starts_with("mine\n# >>> tpl3k:base"));
    }

    #[test]
    fn append_edge_cases() {
        let s = spec("[files.g]\nstrategy = \"append\"\n");
        let r = IndexMap::new();
        let (a1, a2) = (tree(&[("g", "a\n")]), tree(&[("g", "a2\n")]));
        let b1 = tree(&[("g", "b\n")]);

        // A name with a space; `sync "my b"` leaves base's block as locked.
        let mut w = World::default();
        let both = [("base", &a1), ("my b", &b1)];
        w.sync_layers(&s, &both, &r, None, None).unwrap();
        assert!(
            w.sync_layers(&s, &both, &r, None, None)
                .unwrap()
                .actions
                .is_empty()
        );
        let p = w
            .sync_layers(&s, &[("base", &a2), ("my b", &b1)], &r, None, Some("my b"))
            .unwrap();
        assert!(p.actions.is_empty(), "{:?}", kinds(&p));

        // A block of a layer still here deleted: a conflict, even when its template changed;
        // Not closed until the block is back.
        let only_b = w
            .text("g")
            .lines()
            .skip(3)
            .map(|l| format!("{l}\n"))
            .collect::<String>();
        w.set("g", &only_b);
        let p = w
            .sync_layers(&s, &[("base", &a2), ("my b", &b1)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["open g"]);
        assert_eq!(w.text("g"), only_b);
        let err = resolve(&mut w.lock, "g", Some(only_b.as_bytes()), false).unwrap_err();
        assert!(matches!(err, Error::CannotResolve { .. }), "{err}");

        // The last layer stops rendering it: its unchanged block goes, the user's line stays.
        let mut w = World::default();
        w.sync_layers(&s, &[("base", &a1)], &r, None, None).unwrap();
        let text = format!("{}local\n", w.text("g"));
        w.set("g", &text);
        let p = w
            .sync_layers(&s, &[("base", &tree(&[]))], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["merge g"]);
        assert_eq!(w.text("g"), "local\n");
        assert!(!w.lock.files.contains_key("g"));

        // A file merged before, moved to append: merged once as a whole, no line twice.
        let mut w = World::default();
        w.sync(&spec(""), &a1, &r);
        w.set("g", "a\nlocal\n");
        w.sync_layers(&s, &[("base", &a1)], &r, None, None).unwrap();
        let text = w.text("g");
        assert_eq!(text.matches("a\n").count(), 1, "{text}");
        assert!(text.contains("local\n"), "{text}");

        // Not followed until now, with a layer's lines in it: marked in place, not added twice.
        let two = tree(&[("g", "a\nb\n")]);
        let wrapped = wrap("base", "a\nb\n");
        for (local, expected) in [
            ("a\nb\n", wrapped.clone()),
            ("a\nb", wrapped.clone()),
            ("mine\na\nb\nmore\n", format!("mine\n{wrapped}more\n")),
            // Not whole lines, or not all of them: the user's.
            ("xa\nb\n", format!("xa\nb\n{wrapped}")),
            ("a\n", format!("a\n{wrapped}")),
        ] {
            let mut w = World::default();
            w.set("g", local);
            let layers = [("base", &two)];
            w.sync_layers(&s, &layers, &r, None, None).unwrap();
            assert_eq!(w.text("g"), expected, "{local:?}");
            let p = w.sync_layers(&s, &layers, &r, None, None).unwrap();
            assert!(p.actions.is_empty(), "{:?}", kinds(&p));
        }

        // A template's own marker line, or bytes that are not UTF-8: refused.
        let mut w = World::default();
        for bad in [tree(&[("g", "# <<< tpl3k:x\n")]), {
            let mut t = tree(&[("g", "")]);
            t.get_mut("g").unwrap().content = vec![0xff];
            t
        }] {
            let err = w
                .sync_layers(&s, &[("base", &bad)], &r, None, None)
                .unwrap_err();
            assert!(matches!(err, Error::InvalidTemplate(_)), "{err}");
        }
    }

    #[test]
    fn deep_merge_composes_then_merges_with_the_local_file() {
        let s = spec("[files.\"p.toml\"]\nstrategy = \"deep-merge\"\nlists = \"union\"\n");
        let r = IndexMap::new();
        let mut w = World::default();
        let base = tree(&[("p.toml", "[tool.a]\nx = 1\nl = [\"a\"]\n")]);
        let py = tree(&[("p.toml", "[tool.b]\ny = 2\n\n[tool.a]\nl = [\"b\"]\n")]);
        let p = w
            .sync_layers(&s, &[("base", &base), ("py", &py)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["write p.toml"]);
        let composed = "[tool.a]\nx = 1\nl = [\"a\", \"b\"]\n\n[tool.b]\ny = 2\n";
        assert_eq!(w.text("p.toml"), composed);
        assert_eq!(w.lock.files["p.toml"].owners, ["base", "py"]);

        // A local line and a template change far apart: merged as text.
        w.set("p.toml", &format!("{composed}\n[tool.mine]\nz = 3\n"));
        let base2 = tree(&[("p.toml", "[tool.a]\nx = 2\nl = [\"a\"]\n")]);
        let p = w
            .sync_layers(&s, &[("base", &base2), ("py", &py)], &r, None, None)
            .unwrap();
        assert_eq!(kinds(&p), ["merge p.toml"]);
        let text = w.text("p.toml");
        assert!(
            text.contains("x = 2\n") && text.contains("[tool.mine]"),
            "{text}"
        );

        // Layers whose templates give different list modes: an error, unless the project sets one.
        let union = spec("[files.\"f.json\"]\nstrategy = \"deep-merge\"\nlists = \"union\"\n");
        let plain = spec("[files.\"f.json\"]\nstrategy = \"deep-merge\"\n");
        let f = tree(&[("f.json", "{}")]);
        let target = |name: &str, spec| Target {
            layer: LockLayer {
                name: name.into(),
                src: format!("../{name}"),
                resolved_version: None,
                commit: None,
                path: None,
                answers: toml::Table::new(),
                exports: toml::Table::new(),
            },
            spec,
            tree: &f,
        };
        let empty = BTreeMap::new();
        let run = |text: &str| {
            let inputs = Inputs {
                local: &empty,
                bases: &empty,
                restore: None,
                layer: None,
            };
            let targets = vec![target("a", &union), target("b", &plain)];
            plan(targets, &rules(text), &Lock::default(), inputs)
        };
        let strategy = "[files.\"f.json\"]\nstrategy = \"deep-merge\"\n";
        let err = run(strategy).unwrap_err();
        assert!(matches!(err, Error::ListsMismatch { .. }), "{err}");
        assert!(run(&format!("{strategy}lists = \"extend\"\n")).is_ok());
    }

    #[test]
    fn rebuilds_a_shared_base_only_with_the_locks_hash() {
        let s = spec(
            "[files.i]\nstrategy = \"append\"\n\
             [files.\"p.toml\"]\nstrategy = \"deep-merge\"\nlists = \"union\"\n",
        );
        let mut w = World::default();
        let base = tree(&[("i", "a"), ("p.toml", "l = [1, 2]\n")]);
        let py = tree(&[("i", "b\n"), ("p.toml", "l = [2, 3]\n")]);
        w.sync_layers(
            &s,
            &[("base", &base), ("py", &py)],
            &IndexMap::new(),
            None,
            None,
        )
        .unwrap();
        for path in ["i", "p.toml"] {
            let file = &w.lock.files[path];
            let of = |t: &Tree| t[path].content.clone();
            let (a, b) = (of(&base), of(&py));
            let rebuilt = rebuild_composed(path, file, &[("base", &a), ("py", &b)]);
            assert_eq!(rebuilt.as_ref(), w.bases.get(&file.hash), "{path}");
            assert!(rebuilt.is_some(), "{path}");
            // Another rendering than the locked one: no base rather than a wrong one.
            assert_eq!(
                rebuild_composed(path, file, &[("base", &a), ("py", &a)]),
                None,
                "{path}"
            );
        }
    }

    #[test]
    fn layers_must_agree_on_a_shared_strategy() {
        let (append, merge) = (spec("[files.f]\nstrategy = \"append\"\n"), spec(""));
        let f = tree(&[("f", "x\n")]);
        let target = |name: &str, spec| Target {
            layer: LockLayer {
                name: name.into(),
                src: format!("../{name}"),
                resolved_version: None,
                commit: None,
                path: None,
                answers: toml::Table::new(),
                exports: toml::Table::new(),
            },
            spec,
            tree: &f,
        };
        let empty = BTreeMap::new();
        let run = |text: &str| {
            let inputs = Inputs {
                local: &empty,
                bases: &empty,
                restore: None,
                layer: None,
            };
            let targets = vec![target("a", &append), target("b", &merge)];
            plan(targets, &rules(text), &Lock::default(), inputs)
        };
        let err = run("").unwrap_err();
        assert!(matches!(err, Error::StrategyMismatch { .. }), "{err}");
        // The project sets one for both: shared.
        let p = run("[files.f]\nstrategy = \"append\"\n").unwrap();
        assert_eq!(p.lock.files["f"].owners, ["a", "b"]);
    }

    #[test]
    fn rejects_bad_globs() {
        let r = rules("[files.\"[\"]\nstrategy = \"ignore\"\n");
        let empty = BTreeMap::new();
        let inputs = Inputs {
            local: &empty,
            bases: &empty,
            restore: None,
            layer: None,
        };
        assert!(matches!(
            plan(Vec::new(), &r, &Lock::default(), inputs),
            Err(Error::Glob { .. })
        ));
    }

    const PATHS: [&str; 4] = ["a", "b", "c/d", "c/e"];

    fn files_strategy() -> impl proptest::strategy::Strategy<Value = Vec<(String, String)>> {
        let path = prop::sample::select(PATHS.to_vec()).prop_map(String::from);
        prop::collection::vec((path, "([xyz]\n){0,4}"), 0..5)
    }

    fn as_tree(v: &[(String, String)]) -> Tree {
        let pairs: Vec<_> = v.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
        tree(&pairs)
    }

    proptest! {
        /// Whatever the template versions and the local edits, a second sync in a row
        /// leaves the files and the lock as they are. It may only say again that a file is
        /// still in conflict (a version left aside, #100).
        #[test]
        fn a_second_sync_changes_nothing(
            v1 in files_strategy(),
            v2 in files_strategy(),
            before in files_strategy(),
            edits in files_strategy(),
            removed in prop::collection::vec(prop::sample::select(PATHS.to_vec()), 0..3),
        ) {
            let (s, r) = (spec(""), IndexMap::new());
            let mut w = World::default();
            for (p, c) in &before {
                w.set(p, c);
            }
            w.sync(&s, &as_tree(&v1), &r);
            for (p, c) in &edits {
                w.set(p, c);
            }
            for p in &removed {
                w.files.remove(*p);
            }
            w.sync(&s, &as_tree(&v2), &r);
            let (lock, files) = (w.lock.clone(), w.files.clone());
            let third = w.sync(&s, &as_tree(&v2), &r);
            let still_open = |a: &String| {
                a.strip_prefix("open ").is_some_and(|p| lock.files[p].conflict)
            };
            prop_assert!(third.iter().all(still_open), "{:?}", third);
            prop_assert_eq!(&w.files, &files);
            prop_assert_eq!(&w.lock, &lock);
        }

        /// With `merge`, a line the user added is still in the file after a sync, merged
        /// or inside conflict markers.
        #[test]
        fn no_local_change_is_lost(
            v1 in "([xyz]\n){0,6}",
            local in "([xyzL]\n){0,6}",
            v2 in "([xyzT]\n){0,6}",
        ) {
            let (s, r) = (spec(""), IndexMap::new());
            let mut w = World::default();
            w.sync(&s, &tree(&[("f", &v1)]), &r);
            w.set("f", &local);
            w.sync(&s, &tree(&[("f", &v2)]), &r);
            let after = w.text("f");
            for line in local.lines().filter(|l| !v1.lines().any(|b| b == *l)) {
                prop_assert!(after.lines().any(|a| a == line), "{line:?} lost: {after:?}");
            }
        }
    }
}
