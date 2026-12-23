//! `tpl3k sync`: renders the manifest's layers, plans against the lock and the project, then
//! applies the plan. `apply` is the only code that writes into the project.

use std::collections::BTreeMap;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use tpl3k_core::model::{Layer, Lock, LockLayer, ManifestFile, Question, Tree};
use tpl3k_core::plan::{self, Action, Inputs, Plan, Target};
use tpl3k_core::{Error, render, resolve};

use crate::git::{Git, is_git};
use crate::template;

/// The user cancelled the questions: nothing was written.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}
impl miette::Diagnostic for Cancelled {}

/// A secret in the manifest or an `--answer`: `init` then writes no manifest that holds it.
#[derive(Debug)]
pub struct SecretGiven(String);

impl std::fmt::Display for SecretGiven {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (name, var) = (&self.0, Question::secret_var(&self.0));
        write!(
            f,
            "{name:?} is a secret: not in the manifest nor an --answer, which it keeps; \
             set {var}, or answer it in a terminal"
        )
    }
}

impl std::error::Error for SecretGiven {}
impl miette::Diagnostic for SecretGiven {}

/// Everything a sync works from, and its plan: `sync` applies it, `diff` and `check` only
/// read it.
pub struct Prepared {
    manifest: ManifestFile,
    pub root: PathBuf,
    old_text: Option<String>,
    /// Each layer's new rendering, and the answers given at its prompts or in the screen (`None`: removed).
    rendered: Vec<(Tree, Asked)>,
    /// The project's files that the plan looks at.
    pub local: BTreeMap<String, Vec<u8>>,
    pub plan: Plan,
    /// The migrations' `before` commands: run by `prepare` when asked, else only listed.
    pub before: Vec<Run>,
    /// The migrations' `after` commands, then the hooks: run once the files are written.
    pub after: Vec<Run>,
    /// The templates' messages, printed at the end.
    messages: Vec<String>,
    /// The conflicts fixed by hand since the last sync, closed (`close_fixed`).
    pub resolved: Vec<String>,
    /// By layer name: its secret answers, never stored, for its bases rebuilt and kept out of
    /// the cache.
    secrets: BTreeMap<String, toml::Table>,
    /// The files a secret changes, by path: their real hash, and the one the lock shows (#242).
    hidden: Hidden,
}

/// By path: a file's real hash, and the hash the lock (committed) shows instead, of the file
/// rendered with a stand-in for its secrets: nothing to guess a weak secret from (#242).
type Hidden = BTreeMap<String, (String, String)>;

/// Where a project keeps its `Hidden` hashes: the cache, which Git ignores.
const HIDDEN: &str = ".tpl3k/cache/hidden.toml";

fn read_hidden(root: &Path) -> Hidden {
    // Missing: a fresh clone; its files that hold a secret are known again from their
    // template (`prepare`), else count as changed locally.
    let path = root.join(HIDDEN);
    let text = match fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.unwrap_or_else(|e| {
            eprintln!("warning: cannot read {}: {e}", path.display());
            String::new()
        }),
    };
    let table: toml::Table = toml::from_str(&text).unwrap_or_else(|e| {
        eprintln!("warning: cannot read {}: {e}", path.display());
        toml::Table::new()
    });
    let pair = |(path, v): (String, toml::Value)| {
        let [real, shown] = v.as_array()?.as_slice() else {
            return None;
        };
        Some((
            path,
            (real.as_str()?.to_owned(), shown.as_str()?.to_owned()),
        ))
    };
    table.into_iter().filter_map(pair).collect()
}

/// The lock as written: a hidden file's real hash replaced by the one it shows.
fn shown(lock: &Lock, hidden: &Hidden) -> Lock {
    let mut lock = lock.clone();
    for (path, file) in &mut lock.files {
        if let Some((_, shown)) = hidden.get(path).filter(|(real, _)| *real == file.hash) {
            file.hash.clone_from(shown);
        }
    }
    lock
}

/// Set once a sync changed the project, a migration's command or a written file: a command
/// that edited the manifest keeps it then, so that `tpl3k sync` can finish.
// ponytail: one flag for the process, which runs one command.
pub static CHANGED: AtomicBool = AtomicBool::new(false);

/// A command a template runs: a migration's or a hook.
pub struct Run {
    pub layer: String,
    pub src: String,
    /// The template's folder in `src`.
    pub path: Option<String>,
    /// What it is, for the messages: `migration 2.0.0, before`, `hook`.
    pub what: String,
    pub command: String,
    pub env: Vec<(&'static str, String)>,
}

impl Prepared {
    /// Whether the lock would change.
    pub fn lock_changes(&self) -> bool {
        let empty = self.plan.lock.layers.is_empty() && self.plan.lock.files.is_empty();
        let text = shown(&self.plan.lock, &self.hidden).to_string();
        self.old_text.as_deref() != Some(text.as_str()) && !(self.old_text.is_none() && empty)
    }
    /// The answers given at the prompts or in the screen, by layer index; not those put back
    /// to their default, removed from the manifest.
    pub fn asked(&self) -> impl Iterator<Item = (usize, &String, &toml::Value)> {
        let layers = self.rendered.iter().enumerate();
        layers.flat_map(|(i, (_, asked))| {
            let set = asked.iter().filter(|(_, _, removed)| !removed);
            set.map(move |(n, v, _)| (i, n, v))
        })
    }
}

/// A layer's answers for the manifest; `true`: one put back to its default, removed.
type Asked = Vec<(String, toml::Value, bool)>;

/// The manifest and the lock, from the project's root.
pub const MANIFEST: &str = ".tpl3k/project.toml";
pub const LOCK: &str = ".tpl3k/project.lock";
/// The secrets answered in this run, by layer: a second sync in it (`init` in a folder chosen
/// on the screen) does not ask them again. Never written.
static ANSWERED: std::sync::Mutex<BTreeMap<String, toml::Table>> =
    std::sync::Mutex::new(BTreeMap::new());

/// A layer's secrets known without asking (#166): `TPL3K_SECRET_<NAME>`, else answered in this
/// run. Never stored.
fn known_secrets(spec: &tpl3k_core::model::TemplateSpec, layer: &str) -> toml::Table {
    let answered = ANSWERED.lock().expect("not poisoned");
    let answered = answered.get(layer);
    let secrets = spec.questions.iter().filter(|(_, q)| q.secret);
    let value = |name: &String| match std::env::var(Question::secret_var(name)) {
        Ok(value) => Some(value.into()),
        Err(_) => answered?.get(name).cloned(),
    };
    secrets
        .filter_map(|(name, _)| Some((name.clone(), value(name)?)))
        .collect()
}

/// A folder's real path, also when it is not created yet (`init`): its first existing
/// parent's, then the rest.
pub fn real(dir: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(dir).ok()?;
    dir.ancestors().find_map(|parent| {
        let rest = dir.strip_prefix(parent).ok()?;
        let real = parent.canonicalize().ok()?;
        // Windows' `\\?\C:\…`, which Git reads as a host: `C:\…`.
        let text = real.to_string_lossy();
        let real = match text.strip_prefix(r"\\?\") {
            Some(drive) if !drive.starts_with("UNC") => PathBuf::from(drive),
            _ => real,
        };
        Some(real.join(rest))
    })
}

/// A local source, stored from the project's root, as a real path: the part that exists
/// resolved by the system (links), the `..` of the rest taken away by hand, as the root may not
/// exist yet (`init`).
pub fn local_source(root: &Path, src: &str) -> PathBuf {
    let joined = root.join(src);
    let full = real(&joined).unwrap_or(joined);
    let mut path = PathBuf::new();
    for part in full.components() {
        match part {
            std::path::Component::ParentDir => drop(path.pop()),
            std::path::Component::CurDir => {}
            part => path.push(part),
        }
    }
    path
}

/// A local layer's template: its source, and its folder there, not through a link (Git would
/// not read one).
pub fn template_folder(root: &Path, layer: &Layer) -> Result<PathBuf> {
    let source = local_source(root, &layer.src);
    let Some(path) = &layer.path else {
        return Ok(source);
    };
    let dir = source.join(path);
    if real(&dir).is_some_and(|real| real != dir) {
        return Err(template::not_a_folder(&dir.display().to_string()));
    }
    Ok(dir)
}

/// The project's root: the folder above the manifest's `.tpl3k/`.
pub fn root(manifest_path: &Path) -> PathBuf {
    match manifest_path.parent().and_then(Path::parent) {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// `.tpl3k/.gitignore`: Git ignores the local folders, without a line in the project's
/// .gitignore; the manifest and the lock stay committed.
pub fn ignore_local(root: &Path) -> Result<()> {
    let ignore = root.join(".tpl3k/.gitignore");
    // `*` was the rule before the manifest and the lock moved in.
    let old = fs::read(&ignore).ok();
    if old.is_none() || old.as_deref() == Some(b"*\n") {
        write_atomic(&ignore, b"/cache/\n", false)?;
    }
    Ok(())
}

/// The lock's text and content; none yet: empty.
pub fn read_lock(root: &Path) -> Result<(Option<String>, Lock)> {
    let lock_path = root.join(LOCK);
    let text = match fs::read_to_string(&lock_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(e)
                .into_diagnostic()
                .wrap_err_with(|| format!("cannot read {}", lock_path.display()));
        }
    };
    let mut lock: Lock = text
        .as_deref()
        .map(Lock::parse)
        .transpose()?
        .unwrap_or_default();
    // A hidden file's real hash, known on this machine.
    let hidden = read_hidden(root);
    for (path, file) in &mut lock.files {
        if let Some((real, _)) = hidden.get(path).filter(|(_, shown)| *shown == file.hash) {
            file.hash.clone_from(real);
        }
    }
    Ok((text, lock))
}

/// Closes each conflict fixed by hand (no markers left, no `.tpl3k-new`): no `resolve` step
/// (#237). Returns those closed, and why each other one stays open.
pub fn close_fixed(
    root: &Path,
    lock: &mut Lock,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let open = lock.files.iter().filter(|(_, f)| f.conflict);
    let open: Vec<String> = open.map(|(path, _)| path.clone()).collect();
    let local = read_local(root, open.iter().cloned())?;
    let (mut closed, mut why) = (Vec::new(), BTreeMap::new());
    for path in open {
        let left = root.join(format!("{path}.tpl3k-new")).exists();
        let content = local.get(&path).map(Vec::as_slice);
        match tpl3k_core::plan::resolve(lock, &path, content, left) {
            Ok(()) => closed.push(path),
            Err(tpl3k_core::Error::CannotResolve { reason, .. }) => {
                why.insert(path, reason.to_owned());
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok((closed, why))
}

/// The project's files among `paths`, those that exist.
pub fn read_local(
    root: &Path,
    paths: impl IntoIterator<Item = String>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut local = BTreeMap::new();
    for path in paths {
        let file = root.join(&path);
        if file.is_file() {
            let content = fs::read(&file)
                .into_diagnostic()
                .wrap_err_with(|| format!("cannot read {}", file.display()))?;
            local.insert(path, content);
        }
    }
    Ok(local)
}

/// Renders the manifest's layers and plans against the lock and the project. Writes nothing
/// in the project, but for the migrations' `before` commands when `run`; a Git layer may fetch
/// into `.tpl3k/git/`. `only`: `sync <name>`.
pub fn prepare(
    manifest_path: &Path,
    git: Git,
    no_input: bool,
    restore: Option<&str>,
    only: Option<&str>,
    run: bool,
) -> Result<Prepared> {
    let text = fs::read_to_string(manifest_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read {}", manifest_path.display()))?;
    let manifest = ManifestFile::parse(&text)?;
    prepare_from(
        manifest_path,
        manifest,
        &mut None,
        git,
        no_input,
        restore,
        only,
        run,
    )
}

/// `prepare` from a manifest in memory. One not yet written (`init`) is a new project: its
/// folder is the screen's first question, and `folder` the one chosen when it is another,
/// also when `prepare` fails after.
#[allow(clippy::too_many_arguments)]
pub fn prepare_from(
    manifest_path: &Path,
    manifest: ManifestFile,
    folder: &mut Option<PathBuf>,
    git: Git,
    no_input: bool,
    restore: Option<&str>,
    only: Option<&str>,
    run: bool,
) -> Result<Prepared> {
    let new_project = !manifest_path.exists();
    let root = root(manifest_path);
    let (old_text, mut old) = read_lock(&root)?;
    let (resolved, _) = close_fixed(&root, &mut old)?;

    let layers = &manifest.manifest().layers;
    if let Some(name) = only
        && !layers.iter().any(|l| l.name() == name)
    {
        bail!("no layer named {name:?} in {}", manifest_path.display());
    }
    // Every template is read first: one screen asks the questions of every layer generated for
    // the first time.
    let mut sources = Vec::new();
    for layer in layers {
        let locked = old.layers.iter().find(|l| l.name == layer.name());
        // `upgrade <name>` moves that layer only.
        let upgrade = git.upgrade && only.is_none_or(|n| n == layer.name());
        let (version, commit, (spec, files)) = if is_git(&layer.src) {
            let repo = git.repo(&root, &layer.src)?;
            // The lock pins the revision; only a change in the manifest or `upgrade`
            // moves it.
            let (version, commit) =
                match locked.filter(|l| !upgrade && resolve::still_locked(layer, l)) {
                    Some(l) => {
                        let commit = l.commit.clone().expect("still_locked");
                        if !repo.has(&commit) {
                            repo.fetch()?;
                        }
                        (l.resolved_version.clone(), commit)
                    }
                    None => {
                        repo.fetch()?;
                        repo.resolve(layer)?
                    }
                };
            let read = repo.read(&commit, layer.path.as_deref())?;
            (version, Some(commit), read)
        } else {
            (None, None, template::read(&template_folder(&root, layer)?)?)
        };
        sources.push((version, commit, spec, files));
    }
    let shared = &manifest.manifest().shared;
    // The manifest is committed: a secret has no place there (an `--answer` writes it there).
    for (layer, (_, _, spec, _)) in layers.iter().zip(&sources) {
        let secret = |name: &&String| spec.questions.get(*name).is_some_and(|q| q.secret);
        if let Some(name) = shared.keys().chain(layer.answers.keys()).find(secret) {
            return Err(SecretGiven(name.clone()).into());
        }
    }
    // A layer generated for the first time asks every question, as `init` and `add` do.
    let first: Vec<bool> = layers
        .iter()
        .map(|layer| {
            let locked = old.layers.iter().find(|l| l.name == layer.name());
            locked.is_none_or(|l| !layer.is_locked_as(l))
        })
        .collect();
    // `sync <name>`: the other layers stay as locked, their commands wait.
    let synced = |layer: &Layer| only.is_none_or(|n| n == layer.name());
    let terminal = !no_input && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    // `upgrade` shows every question of the layers it moves, to change their answers.
    let review = |index: usize| git.upgrade && !first[index];
    // By layer: the screen's answers, kept when a template's checks refuse them, and the
    // prompts', not asked again then.
    let mut typed = vec![toml::Table::new(); layers.len()];
    let mut kept: Vec<Vec<(String, toml::Value)>> = vec![Vec::new(); layers.len()];
    let pages: Vec<_> = layers
        .iter()
        .enumerate()
        .filter(|&(_, layer)| terminal && synced(layer))
        .map(|(index, layer)| {
            let (version, _, spec, _) = &sources[index];
            let mut given = shared.clone();
            given.extend(layer.answers.clone());
            given.extend(known_secrets(spec, layer.name()));
            // A layer generated before: the questions its lock has an answer for get what a
            // sync gives them, the manifest's answer, else the template's default, else the
            // lock's. Shown filled in (seen) by `upgrade`, else not: only the new ones are
            // asked (the screen leaves out a layer with none).
            let locked = old.layers.iter().find(|l| l.name == layer.name());
            for (name, answer) in locked
                .filter(|_| !first[index])
                .map_or(&toml::Table::new(), |l| &l.answers)
            {
                if let Some(q) = spec.questions.get(name)
                    && !shared.contains_key(name)
                {
                    let current = given.get(name).or(q.default.as_ref()).unwrap_or(answer);
                    // The screen never asks a table without fields: it stays given, for the `when`s.
                    if review(index) && !q.is_free_table() {
                        typed[index].insert(name.clone(), current.clone());
                    } else if !given.contains_key(name) {
                        given.insert(name.clone(), current.clone());
                    }
                }
            }
            if review(index) {
                // A manifest's answer to a question the lock has none for.
                for (name, answer) in &layer.answers {
                    let asked = spec.questions.get(name);
                    if asked.is_some_and(|q| !q.is_free_table()) && !shared.contains_key(name) {
                        typed[index].entry(name.clone()).or_insert(answer.clone());
                    }
                }
                // ponytail: `[shared]` answers stay out, a same question in two tabs would
                // write one value twice; changed in the manifest.
                given.retain(|name, _| !typed[index].contains_key(name));
            }
            crate::ui::Page {
                layer: index,
                spec,
                given,
                new: !first[index] && !review(index),
                version: version.clone(),
                from: locked
                    .filter(|_| !first[index])
                    .and_then(|l| l.resolved_version.clone())
                    .filter(|from| Some(from) != version.as_ref()),
                src: layer.source(),
            }
        })
        .collect();
    let mut at = crate::ui::Context {
        layers: layers.iter().map(|l| l.name()).collect(),
        current: 0,
        refused: None,
        folder: new_project.then(|| root.display().to_string()),
        color: git.color,
        look: sources
            .iter()
            .find_map(|(_, _, spec, _)| spec.screen.as_ref()),
    };
    let (rendered, before, mut after, hooks, messages, secrets, hidden) = 'screen: loop {
        if !pages.is_empty() {
            let given: Vec<_> = pages.iter().map(|p| typed[p.layer].clone()).collect();
            let Some(filled) = crate::ui::ask(&pages, &given, &at).into_diagnostic()? else {
                return Err(Cancelled.into());
            };
            if let Some(chosen) = filled.folder.map(PathBuf::from) {
                at.folder = Some(chosen.display().to_string());
                *folder = Some(chosen).filter(|f| *f != root);
            }
            for (page, answers) in pages.iter().zip(filled.answers) {
                typed[page.layer] = answers;
            }
        }
        // Every layer is rendered, even with `only`: a collision with another one is found.
        let mut rendered = Vec::new();
        let (mut before, mut after, mut hooks) = (Vec::new(), Vec::new(), Vec::new());
        let (mut messages, mut secrets) = (Vec::new(), BTreeMap::new());
        let mut hidden = read_hidden(&root);
        // The exports of the layers rendered so far, by name.
        let mut exported = toml::Table::new();
        for (index, layer) in layers.iter().enumerate() {
            let locked = old.layers.iter().find(|l| l.name == layer.name());
            let (version, commit, spec, files) = &sources[index];
            let (first, synced) = (first[index], synced(layer));
            let shown = pages.iter().position(|p| p.layer == index);
            // Reopened on a refusal: a tab with every question and answers. A sync's updated
            // layer shows only its new questions, which may not be what the check refuses: its
            // error ends the sync, as without a screen.
            let page = shown.filter(|_| (first || review(index)) && !typed[index].is_empty());
            let answers = loop {
                let mut given = known_secrets(spec, layer.name());
                given.extend(layer.answers.clone());
                given.extend(kept[index].clone());
                if shown.is_some() {
                    given.extend(typed[index].clone());
                }
                let mut prompted = Vec::new();
                let ask = |name: &str, q: &Question| {
                    let value = if no_input {
                        None
                    } else {
                        template::ask(name, q)
                    };
                    // The default kept goes not to the manifest: the project follows the template's.
                    // A secret is kept even as its default: not asked again when the screen
                    // reopens (never written: below).
                    if let Some(v) = value
                        .as_ref()
                        .filter(|v| q.secret || q.default.as_ref() != Some(*v))
                    {
                        prompted.push((name.to_owned(), v.clone()));
                    }
                    value
                };
                let ask_defaults = first && synced && shown.is_none();
                let answers = resolve::resolve_answers(spec, &given, shared, ask_defaults, ask);
                // Ctrl-C at a prompt: a question without default is then missing too.
                if template::INTERRUPTED.load(Ordering::Relaxed) {
                    return Err(Cancelled.into());
                }
                let answers = answers?;
                match render::check_answers(spec, &answers, &exported) {
                    // What was typed is not lost with the command: asked again, on its tab.
                    Err(Error::RefusedAnswers { reasons, .. }) if page.is_some() => {
                        at.refused = Some(format!("{}: {}", layer.name(), reasons.join(" · ")));
                        at.current = page.unwrap_or(0);
                        continue 'screen;
                    }
                    // Kept from a pass before the screen reopened: asked again too.
                    Err(e @ Error::RefusedAnswers { .. })
                        if !prompted.is_empty() || !kept[index].is_empty() =>
                    {
                        eprintln!("{:?}", miette::Report::from(e));
                        kept[index].clear();
                    }
                    checked => {
                        checked?;
                        kept[index].extend(prompted);
                        break answers;
                    }
                }
            };
            // `true`: put back to its default, the manifest's answer removed.
            let mut asked: Vec<_> = kept[index]
                .iter()
                .map(|(name, value)| (name.clone(), value.clone(), false))
                .collect();
            if shown.is_some() {
                // Not the manifest's own answer (its comment stays); one put back to its default
                // is removed: the project follows the template's again.
                for (name, value) in &typed[index] {
                    // `"0.5"` written by an `--answer` and `0.5` typed back are the same.
                    let q = &spec.questions[name];
                    let manifest = layer.answers.get(name);
                    let manifest = manifest.map(|m| resolve::normalize(q, m.clone()));
                    let manifest = manifest.as_ref();
                    let default = spec.questions[name].default.as_ref() == Some(value);
                    if manifest != Some(value) && !(default && manifest.is_none()) {
                        asked.push((name.clone(), value.clone(), default));
                    }
                }
            }
            // A secret goes neither to the manifest nor to the lock.
            let secret = |name: &String| spec.questions.get(name).is_some_and(|q| q.secret);
            asked.retain(|(name, _, _)| !secret(name));
            let layer_secrets: toml::Table = answers
                .iter()
                .filter(|(name, _)| secret(name))
                .map(|(n, v)| (n.clone(), v.clone()))
                .collect();
            let (tree, exports) = render::render(spec, files, &answers, &exported)?;
            if !layer_secrets.is_empty() {
                // The files a secret changes: rendered again with a stand-in, they differ.
                let mut stand_in = answers.clone();
                for name in layer_secrets.keys() {
                    stand_in.insert(name.clone(), "\u{1}tpl3k-secret\u{1}".into());
                }
                let other = render::render(spec, files, &stand_in, &exported)?;
                for (path, e) in &tree {
                    let other = other.0.get(path).map_or(&[][..], |o| &o.content[..]);
                    if other != e.content {
                        let hashes = (plan::hash(&e.content), plan::hash(other));
                        hidden.insert(path.clone(), hashes);
                    }
                }
                if other.1 != exports {
                    eprintln!(
                        "warning: {}: an [exports] value holds a secret: the lock, which is \
                         committed, keeps it",
                        layer.name()
                    );
                }
            }
            secrets.insert(layer.name().to_owned(), layer_secrets);
            let command = |what: String, command: &String, env: Vec<(&'static str, String)>| Run {
                layer: layer.name().to_owned(),
                src: layer.src.clone(),
                path: layer.path.clone(),
                what,
                command: command.clone(),
                env,
            };
            if let Some(l) = locked.filter(|l| synced && layer.is_locked_as(l)) {
                let (from, to) = (l.resolved_version.as_deref(), version.as_deref());
                let env = vec![
                    ("TPL3K_VERSION_FROM", from.unwrap_or_default().to_owned()),
                    ("TPL3K_VERSION_TO", to.unwrap_or_default().to_owned()),
                ];
                for step in render::migrations(spec, from, to, &answers, &exported)? {
                    let what = |stage| format!("migration {}, {stage}", step.version);
                    before.extend(
                        step.before
                            .iter()
                            .map(|c| command(what("before"), c, env.clone())),
                    );
                    after.extend(
                        step.after
                            .iter()
                            .map(|c| command(what("after"), c, env.clone())),
                    );
                }
            }
            if synced {
                let env = vec![
                    ("TPL3K_LAYER", layer.name().to_owned()),
                    ("TPL3K_FIRST", first.to_string()),
                ];
                let upgraded = locked.is_some_and(|l| l.commit != *commit);
                // Only a sync prints them: `diff` and `check` do not fail on one.
                if run {
                    messages.extend(render::message(spec, &answers, &exported, first, upgraded)?);
                }
                let commands = render::hooks(spec, &answers, &exported, first)?;
                let runs: Vec<_> = commands
                    .iter()
                    .map(|c| command("hook".into(), c, env.clone()))
                    .collect();
                hooks.push((layer.name().to_owned(), first, runs));
            }
            // `sync <name>`: a layer not synced keeps its locked exports, so the later layers
            // are rendered with what the lock says.
            let given = match (only, locked) {
                (Some(n), Some(l)) if n != layer.name() => l.exports.clone(),
                _ => exports.clone(),
            };
            exported.insert(layer.name().to_owned(), given.into());
            let lock_layer = LockLayer {
                name: layer.name().to_owned(),
                src: layer.src.clone(),
                resolved_version: version.clone(),
                commit: commit.clone(),
                path: layer.path.clone(),
                answers: answers
                    .into_iter()
                    .filter(|(name, _)| !secret(name))
                    .collect(),
                exports,
            };
            rendered.push((spec, tree, lock_layer, asked, files));
        }
        break (rendered, before, after, hooks, messages, secrets, hidden);
    };

    ANSWERED
        .lock()
        .expect("not poisoned")
        .extend(secrets.clone());
    let targets: Vec<_> = rendered
        .iter()
        .map(|(spec, tree, layer, _, _)| Target {
            layer: layer.clone(),
            spec,
            tree,
        })
        .collect();
    if run && !(before.is_empty() && after.is_empty()) {
        // With the hooks that may run: none refused once a `before` command ran.
        let maybe = hooks.iter().flat_map(|(_, _, runs)| runs);
        trust(before.iter().chain(&after).chain(maybe), git.trust)?;
    }
    if run && !before.is_empty() {
        let paths = plan::paths(&targets, &old);
        let was = read_local(&root, paths.clone())?;
        CHANGED.store(true, Ordering::Relaxed);
        for command in &before {
            run_command(&root, command)?;
        }
        let now = read_local(&root, paths)?;
        plan::follow_moves(&mut old, &targets, &was, &now);
    }
    let local = read_local(&root, plan::paths(&targets, &old))?;
    // The cache only gives bases: without it, files changed on both sides are conflicts.
    let mut bases = BTreeMap::new();
    for base in old.files.values() {
        match fs::read(root.join(CACHE).join(blob_name(&base.hash))) {
            Ok(content) => {
                bases.insert(base.hash.clone(), content);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!(
                "warning: cannot read the base of {} from the cache: {e}",
                base.source
            ),
        }
    }
    // Missing bases of a Git layer: rendered again from the locked commit, answers and the
    // earlier layers' exports.
    let (mut old_trees, mut revealed) = (BTreeMap::new(), Vec::new());
    for (index, locked) in old.layers.iter().enumerate() {
        if !is_git(&locked.src) {
            continue;
        }
        let Some(commit) = &locked.commit else {
            continue;
        };
        let missing = old
            .files
            .values()
            .any(|f| f.owners.contains(&locked.name) && !bases.contains_key(&f.hash));
        if !missing {
            continue;
        }
        let earlier: toml::Table = old.layers[..index]
            .iter()
            .map(|l| (l.name.clone(), l.exports.clone().into()))
            .collect();
        // Its secrets, as just answered: the lock has none.
        let mut answers = locked.answers.clone();
        let layer_secrets = secrets.get(&locked.name).cloned().unwrap_or_default();
        // The lock shows a hidden file's hash with a stand-in (#242): rendered so too, to know it
        // without `HIDDEN` (a fresh clone).
        let mut stand_ins = answers.clone();
        for name in layer_secrets.keys() {
            stand_ins.insert(name.clone(), "\u{1}tpl3k-secret\u{1}".into());
        }
        answers.extend(layer_secrets.clone());
        let rebuilt = (|| -> Result<(Tree, Tree)> {
            // The commit being synced: already read.
            let synced = rendered.iter().find(|(_, _, layer, _, _)| {
                layer.src == locked.src
                    && layer.path == locked.path
                    && layer.commit.as_ref() == Some(commit)
            });
            let both = |spec, files| -> Result<(Tree, Tree)> {
                let shown = match layer_secrets.is_empty() {
                    true => Tree::new(),
                    false => render::render(spec, files, &stand_ins, &earlier)?.0,
                };
                Ok((render::render(spec, files, &answers, &earlier)?.0, shown))
            };
            if let Some((spec, _, _, _, files)) = synced {
                return both(spec, files);
            }
            let repo = git.repo(&root, &locked.src)?;
            if !repo.has(commit) {
                repo.fetch()?;
            }
            let (spec, files) = repo.read(commit, locked.path.as_deref())?;
            both(&spec, &files)
        })();
        match rebuilt {
            Ok((tree, shown)) => {
                for (path, entry) in &tree {
                    let shown = shown.get(path).map(|e| plan::hash(&e.content));
                    let real = plan::hash(&entry.content);
                    let locked = old.files.get(path).map(|f| &f.hash);
                    if shown
                        .as_ref()
                        .is_some_and(|s| Some(s) == locked && *s != real)
                    {
                        revealed.push((path.clone(), real));
                    }
                }
                bases.extend(
                    tree.values()
                        .map(|e| (plan::hash(&e.content), e.content.clone())),
                );
                old_trees.insert(locked.name.as_str(), tree);
            }
            Err(e) => eprintln!("warning: cannot rebuild the bases from {commit}: {e:?}"),
        }
    }
    for (path, real) in revealed {
        if let Some(file) = old.files.get_mut(&path) {
            file.hash = real;
        }
    }
    // The files several layers share: their renderings put together again.
    for (path, file) in &old.files {
        if bases.contains_key(&file.hash) {
            continue;
        }
        let renderings: Option<Vec<_>> = file
            .owners
            .iter()
            .map(|o| {
                Some((
                    o.as_str(),
                    &old_trees.get(o.as_str())?.get(path)?.content[..],
                ))
            })
            .collect();
        if let Some(content) = renderings.and_then(|r| plan::rebuild_composed(path, file, &r)) {
            bases.insert(file.hash.clone(), content);
        }
    }
    let inputs = Inputs {
        local: &local,
        bases: &bases,
        restore,
        layer: only,
    };
    let plan = plan::plan(targets, &manifest.manifest().files, &old, inputs)?;
    for warning in &plan.warnings {
        eprintln!("warning: {warning}");
    }
    // The hooks of the layers the sync writes, or generates the first time.
    let changed = changed_layers(&plan, &old);
    let hooks: Vec<_> = hooks
        .into_iter()
        .filter(|(name, first, _)| *first || changed.contains(name))
        .flat_map(|(_, _, runs)| runs)
        .collect();
    if run && !hooks.is_empty() {
        trust(hooks.iter(), git.trust)?;
    }
    after.extend(hooks);
    for action in &plan.actions {
        // The same content as the local file: a broken marker, nothing merged.
        if let Action::Conflict { path, content, .. } | Action::Merge { path, content, .. } = action
            && local.get(path) != Some(content)
            && let Some(file) = old.files.get(plan.moved_from(path))
            && !bases.contains_key(&file.hash)
        {
            eprintln!(
                "warning: {path}: its last version is not in {CACHE} and cannot be rebuilt: \
                 merged without it, check the result"
            );
        }
    }
    let rendered = rendered
        .into_iter()
        .map(|(_, tree, _, asked, _)| (tree, asked))
        .collect();
    Ok(Prepared {
        manifest,
        root,
        old_text,
        rendered,
        local,
        plan,
        before,
        after,
        messages,
        resolved,
        secrets,
        hidden,
    })
}

/// The layers whose files the plan changes.
fn changed_layers(plan: &Plan, old: &Lock) -> std::collections::BTreeSet<String> {
    let owners = |path: &str| {
        let file = plan
            .lock
            .files
            .get(path)
            .or_else(|| old.files.get(plan.moved_from(path)));
        file.map(|f| f.owners.clone()).unwrap_or_default()
    };
    plan.actions
        .iter()
        .filter_map(|action| match action {
            Action::Write { path, .. }
            | Action::Merge { path, .. }
            | Action::Conflict { path, .. }
            | Action::Delete { path }
            | Action::Move { path, .. }
            | Action::Chmod { path, .. } => Some(owners(path)),
            Action::Skip { .. } | Action::StillOpen { .. } => None,
        })
        .flatten()
        .collect()
}

/// Refuses, before anything runs, the commands of a template not trusted.
fn trust<'a>(runs: impl Iterator<Item = &'a Run>, flag: bool) -> Result<()> {
    if flag {
        return Ok(());
    }
    let mut refused = Vec::new();
    for run in runs {
        if crate::trust::trusted(&run.src, run.path.as_deref())? {
            continue;
        }
        let folder = run.path.iter().map(|p| format!("//{p}"));
        let src = crate::git::redact(&run.src) + &folder.collect::<String>();
        refused.push(format!(
            "  {}, {} ({src}): {}",
            run.layer, run.what, run.command
        ));
    }
    if refused.is_empty() {
        return Ok(());
    }
    let config =
        crate::trust::config_path().map_or("the config".to_owned(), |p| p.display().to_string());
    let written = match CHANGED.load(Ordering::Relaxed) {
        true => "The migrations' before commands ran, no file was written",
        false => "Nothing was written",
    };
    Err(miette::miette!(
        "these commands come from a template whose source is not trusted:\n{}\n\
         {written}. Run again with --trust, or add the source to trusted_sources in {config}",
        refused.join("\n")
    ))
}

/// Runs a template's command at the project's root, in the system's shell.
fn run_command(root: &Path, run: &Run) -> Result<()> {
    let command = &run.command;
    println!("run       {command}");
    #[cfg(windows)]
    let mut shell = {
        use std::os::windows::process::CommandExt;
        let mut shell = std::process::Command::new("cmd");
        // As written: cmd does not read the quotes Rust would add.
        shell.arg("/C").raw_arg(command);
        shell
    };
    #[cfg(not(windows))]
    let mut shell = std::process::Command::new("sh");
    #[cfg(not(windows))]
    shell.arg("-c").arg(command);
    let status = shell
        .current_dir(root)
        .envs(run.env.iter().map(|(k, v)| (k, v)))
        .status()
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot run `{command}`"))?;
    if !status.success() {
        bail!("{}, {}: `{command}` failed ({status})", run.layer, run.what);
    }
    Ok(())
}

const CACHE: &str = ".tpl3k/cache";

/// Returns whether conflicts were written. `restore`: a path relative to the project root.
pub fn sync(
    manifest_path: &Path,
    no_input: bool,
    git: Git,
    restore: Option<&str>,
    only: Option<&str>,
) -> Result<bool> {
    let prepared = prepare(manifest_path, git, no_input, restore, only, true)?;
    apply_prepared(manifest_path, prepared)
}

/// Prints the plan and applies it: the answers asked, the files, the cache and the lock.
/// Returns whether conflicts were written.
pub fn apply_prepared(manifest_path: &Path, mut prepared: Prepared) -> Result<bool> {
    for path in &prepared.resolved {
        println!("resolved  {path}");
    }
    // Only conflicts closed: not "Up to date", the lock is written.
    if prepared.resolved.is_empty() || !prepared.plan.actions.is_empty() {
        print(&prepared.plan);
    }

    // Answers given at a prompt go to the manifest, so the next sync does not ask again.
    if prepared.rendered.iter().any(|(_, asked)| !asked.is_empty()) {
        for (index, (_, asked)) in prepared.rendered.iter().enumerate() {
            for (name, value, removed) in asked {
                match removed {
                    false => prepared.manifest.set_answer(index, name, value),
                    true => prepared.manifest.remove_answer(index, name, value),
                }
            }
        }
        write_atomic(
            manifest_path,
            prepared.manifest.to_string().as_bytes(),
            false,
        )?;
    }
    let Prepared { root, plan, .. } = &prepared;
    CHANGED.store(true, Ordering::Relaxed);
    apply(root, plan)?;
    // The renderings are the bases of the next sync.
    if !prepared.rendered.is_empty()
        && let Err(e) = ignore_local(root)
    {
        eprintln!("warning: {e:?}");
    }
    let rendered = prepared.rendered.iter().flat_map(|(tree, _)| tree.values());
    // The composed files (append) are bases too. One with a secret is not kept: a Git layer's
    // is rendered again with it (`prepare`).
    // ponytail: a composed file's secret searched as text; a short one keeps more out.
    let secrets = prepared.secrets.values().flat_map(|t| t.values());
    let secrets: Vec<_> = secrets
        .filter_map(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .collect();
    let has_secret = |content: &[u8]| {
        secrets
            .iter()
            .any(|s| content.windows(s.len()).any(|w| w == s.as_bytes()))
    };
    let rendered = rendered.filter(|e| {
        let hash = plan::hash(&e.content);
        !prepared.hidden.values().any(|(real, _)| *real == hash)
    });
    let composed = plan.composed.iter().filter(|c| !has_secret(c));
    for content in rendered.map(|e| &e.content).chain(composed) {
        let blob = root.join(CACHE).join(blob_name(&plan::hash(content)));
        if !blob.exists()
            && let Err(e) = write_atomic(&blob, content, false)
        {
            eprintln!("warning: {e:?}");
        }
    }
    // The hidden hashes first: a lock that shows them is read back with them. Their own file:
    // a secret changed, the lock shows the same hash.
    let hidden = prepared
        .hidden
        .iter()
        .filter(|(path, (real, _))| plan.lock.files.get(*path).is_some_and(|f| f.hash == *real));
    let pair = |(path, (real, shown)): (&String, &(String, String))| {
        let pair = toml::Value::from(vec![real.clone(), shown.clone()]);
        (path.clone(), pair)
    };
    let table = hidden.map(pair).collect::<toml::Table>().to_string();
    let path = root.join(HIDDEN);
    if !table.is_empty() {
        // Never next to the lock in Git: the real hashes are what the lock hides.
        ignore_local(root)?;
    }
    if fs::read_to_string(&path).unwrap_or_default() != table {
        write_atomic(&path, table.as_bytes(), false)?;
    }
    if prepared.lock_changes() {
        // Last: an interrupted sync can be run again.
        let lock = shown(&plan.lock, &prepared.hidden);
        write_atomic(&root.join(LOCK), lock.to_string().as_bytes(), false)?;
    }
    // After the lock: the files are the new version's, whatever these commands do.
    let after = &prepared.after;
    let left = |from: usize| -> String {
        let line = |r: &Run| {
            let env: Vec<_> = r.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("  {} (with {})", r.command, env.join(" "))
        };
        let left: Vec<_> = after[from..].iter().map(line).collect();
        left.join("\n")
    };
    if plan.has_conflicts() {
        println!(
            "Open conflicts: fix the files (no markers left, the .tpl3k-new deleted), then run `tpl3k sync`."
        );
        if !after.is_empty() {
            // A script would read the markers.
            println!("Then run these commands, not run:\n{}", left(0));
        }
        print_messages(&prepared.messages);
        return Ok(true);
    }
    let ran = after.iter().enumerate().try_for_each(|(i, run)| {
        run_command(root, run).map_err(|e| {
            let also = match left(i + 1) {
                l if l.is_empty() => String::new(),
                l => format!(", then these, not run:\n{l}"),
            };
            e.wrap_err(format!(
                "the files are written: fix it and run it by hand{also}"
            ))
        })
    });
    // Also when a command failed: it may say what to do then.
    print_messages(&prepared.messages);
    ran.map(|()| false)
}

/// The templates' messages, without the control characters a terminal would obey: a
/// template not trusted can print them.
fn print_messages(messages: &[String]) {
    for message in messages {
        let text: String = message
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        println!("\n{text}");
    }
}

fn blob_name(hash: &str) -> &str {
    hash.strip_prefix("sha256:")
        .expect("checked by Lock::parse")
}

pub fn print_action(action: &Action) {
    match action {
        Action::Write {
            path,
            replaces_changes: false,
            ..
        } => println!("write     {path}"),
        Action::Write { path, .. } => println!("overwrite {path} (local changes replaced)"),
        Action::Merge { path, .. } => println!("merge     {path}"),
        Action::Delete { path } => println!("delete    {path}"),
        Action::Move { from, path } => println!("move      {from} -> {path}"),
        Action::Chmod { path, executable } => {
            println!(
                "chmod     {path} ({}x)",
                if *executable { "+" } else { "-" }
            )
        }
        Action::Conflict { path, reason, .. } | Action::StillOpen { path, reason } => {
            println!("conflict  {path}: {reason}")
        }
        Action::Skip { path, reason } => println!("keep      {path}: {reason}"),
    }
}

fn print(plan: &Plan) {
    if plan.actions.is_empty() {
        println!("Up to date.");
    }
    plan.actions.iter().for_each(print_action);
}

fn move_file(root: &Path, from: &str, to: &str) -> std::io::Result<()> {
    let (old, new) = (root.join(from), root.join(to));
    fs::create_dir_all(new.parent().unwrap_or(root))?;
    if from.to_lowercase() == to.to_lowercase() {
        // macOS and Windows find a folder whatever its case, and keep the one it has: each
        // is renamed. Where they are two folders, this fails and the file moves below.
        let mut dir = root.to_path_buf();
        for (a, b) in from.split('/').zip(to.split('/')) {
            if a != b {
                let _ = fs::rename(dir.join(a), dir.join(b));
            }
            dir.push(b);
        }
        return if old.exists() {
            fs::rename(old, new)
        } else {
            Ok(())
        };
    }
    if old.is_symlink() {
        // A relative link would point elsewhere from its new folder: its content goes.
        fs::copy(&old, &new)?;
        return fs::remove_file(old);
    }
    fs::rename(old, new)
}

/// Folders left empty by a file that is gone go too.
fn remove_empty_parents(root: &Path, file: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir.filter(|d| *d != root && fs::remove_dir(d).is_ok()) {
        dir = d.parent();
    }
}

fn apply(root: &Path, plan: &Plan) -> Result<()> {
    for action in &plan.actions {
        match action {
            Action::Write {
                path,
                content,
                executable,
                ..
            }
            | Action::Merge {
                path,
                content,
                executable,
            }
            | Action::Conflict {
                path,
                content,
                executable,
                ..
            } => {
                write_atomic(&root.join(path), content, *executable)?;
            }
            Action::Chmod { path, executable } => {
                let file = root.join(path);
                set_executable(&file, *executable)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("cannot change the mode of {}", file.display()))?;
            }
            Action::Delete { path } => {
                let file = root.join(path);
                fs::remove_file(&file)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("cannot delete {}", file.display()))?;
                remove_empty_parents(root, &file);
            }
            Action::Move { from, path } => {
                move_file(root, from, path)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("cannot move {from} to {path}"))?;
                remove_empty_parents(root, &root.join(from));
            }
            Action::Skip { .. } | Action::StillOpen { .. } => {}
        }
    }
    Ok(())
}

/// Writes into a temporary file next to `path`, then renames it over `path`: a reader sees
/// the old content or the new one, never half of it.
pub fn write_atomic(path: &Path, content: &[u8], executable: bool) -> Result<()> {
    let wrote = (|| -> std::io::Result<()> {
        let dir = path.parent().expect("has a parent");
        fs::create_dir_all(dir)?;
        let existing = fs::metadata(path).ok().map(|m| m.permissions());
        let mut builder = tempfile::Builder::new();
        if existing.is_none() {
            new_mode(&mut builder, executable);
        }
        let mut tmp = builder.tempfile_in(dir)?;
        tmp.write_all(content)?;
        if let Some(perms) = existing {
            tmp.as_file()
                .set_permissions(keep_mode(perms, executable))?;
        }
        tmp.persist(path)?;
        Ok(())
    })();
    wrote
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot write {}", path.display()))
}

/// A new file: 0666 (0777 if executable) less the umask, as any tool would create it.
#[cfg(unix)]
fn new_mode(builder: &mut tempfile::Builder, executable: bool) {
    use std::os::unix::fs::PermissionsExt;
    builder.permissions(fs::Permissions::from_mode(if executable {
        0o777
    } else {
        0o666
    }));
}

#[cfg(not(unix))]
fn new_mode(_: &mut tempfile::Builder, _: bool) {}

/// A replaced file keeps its mode, plus the executable bits where readable when asked.
#[cfg(unix)]
fn keep_mode(perms: fs::Permissions, executable: bool) -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    let mode = perms.mode();
    fs::Permissions::from_mode(if executable {
        mode | (mode & 0o444) >> 2
    } else {
        mode
    })
}

#[cfg(not(unix))]
fn keep_mode(perms: fs::Permissions, _: bool) -> fs::Permissions {
    perms
}

/// The executable bits on where readable, or all off. A symlink is left alone: its target
/// may be outside the project.
#[cfg(unix)]
fn set_executable(path: &Path, executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    let mode = meta.permissions().mode();
    let mode = if executable {
        mode | (mode & 0o444) >> 2
    } else {
        mode & !0o111
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_executable(_: &Path, _: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_refusal_hides_the_credentials() {
        let run = super::Run {
            layer: "t".into(),
            src: "https://ci:secret@h.invalid/t.git".into(),
            path: Some("a".into()),
            what: "hook".into(),
            command: "true".into(),
            env: Vec::new(),
        };
        let err = super::trust([&run].into_iter(), false).unwrap_err();
        let err = err.to_string();
        assert!(err.contains("h.invalid/t.git//a"), "{err}");
        assert!(!err.contains("secret"), "{err}");
    }

    #[test]
    fn a_source_from_a_folder_not_created_yet() {
        let dir = tempfile::tempdir().unwrap();
        let tpl = dir.path().join("tpl");
        std::fs::create_dir(&tpl).unwrap();
        let project = dir.path().join("new/app");
        let src = super::local_source(&project, "../../tpl");
        assert_eq!(Some(src), super::real(&tpl));
    }
}
