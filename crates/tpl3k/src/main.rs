mod git;
mod inspect;
mod sync;
mod template;
mod trust;
mod ui;
mod upgrade;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, ColorChoice, CommandFactory, Parser, Subcommand, ValueEnum};
use miette::{IntoDiagnostic, Result, WrapErr, miette};
use tpl3k_core::model::{Layer, ManifestFile};
use tpl3k_core::{render, resolve};

/// Generate projects from one or more templates and keep them up to date.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Project folder, the one that holds .tpl3k/
    #[arg(long, global = true, default_value = ".")]
    project: PathBuf,
    /// Use only the local cache, never the network
    #[arg(long, global = true)]
    offline: bool,
    /// Show what tpl3k does
    #[arg(long, short, global = true)]
    verbose: bool,
    /// When to color the output
    #[arg(long, global = true, default_value = "auto")]
    color: ColorChoice,
    /// Let the templates run their commands (migrations, hooks), even if not in trusted_sources
    #[arg(long, global = true)]
    trust: bool,
    /// Output format of status, outdated and check
    #[arg(long, global = true, default_value = "text")]
    format: Format,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Subcommand)]
enum Command {
    /// Create .tpl3k/project.toml; with templates, ask the missing answers, then sync
    Init {
        /// Templates, the layers in that order: a folder, a Git URL, gh:<owner>/<repo> or
        /// gl:<group>/<project>
        src: Vec<String>,
        /// Only write the manifest, with the template's questions to answer there
        #[arg(long)]
        no_sync: bool,
        #[command(flatten)]
        answers: AnswerArgs,
    },
    /// Add a layer, ask its missing answers, then sync
    Add {
        /// A folder, a Git URL, gh:<owner>/<repo> or gl:<group>/<project>
        src: String,
        /// A tag or a semver range ("^2.1"); a Git release gets "^X.Y.Z" by default
        #[arg(long)]
        version: Option<String>,
        /// Its name, by default the last part of src
        #[arg(long)]
        name: Option<String>,
        /// Only edit the manifest, with the template's questions to answer there
        #[arg(long)]
        no_sync: bool,
        #[command(flatten)]
        answers: AnswerArgs,
    },
    /// Remove a layer, then sync: its unchanged files are deleted, the changed ones kept
    Remove { name: String },
    /// Bring the project in line with the manifest
    Sync {
        /// Show the plan, write nothing
        #[arg(long)]
        dry_run: bool,
        /// Never ask: a missing answer is an error
        #[arg(long)]
        no_input: bool,
        /// Only this layer
        #[arg(long)]
        layer: Option<String>,
        /// Recreate a generated file deleted locally
        #[arg(long)]
        restore: Option<String>,
    },
    /// List the layers that have a newer version
    Outdated,
    /// Raise the version of a layer (all by default), change its answers in a terminal, then sync
    Upgrade {
        name: Option<String>,
        /// Beyond the manifest's version range
        #[arg(long)]
        latest: bool,
        /// Never ask: a missing answer is an error
        #[arg(long)]
        no_input: bool,
    },
    /// Show what a sync would change
    Diff { path: Option<String> },
    /// Generated files: owner, changed locally, in conflict
    Status,
    /// Mark a conflict as resolved
    Resolve { path: String },
    /// Fail on drift or an open conflict (for CI)
    Check,
    /// Render a local template, without manifest or lock; never overwrites a file
    Render { src: PathBuf, dest: PathBuf },
    /// Print the script that completes tpl3k's commands in a shell
    Completions { shell: clap_complete::Shell },
}

/// The new layer's answers, written in the manifest before the first sync.
#[derive(Args)]
struct AnswerArgs {
    /// An answer, <key>=<value> (repeatable); the value read as TOML (8080, true, ["a"]), else as
    /// text. With `init`: <layer>.<key> a layer's; <key> in [shared] with several templates
    #[arg(long, short = 'a', value_name = "KEY=VALUE")]
    answer: Vec<String>,
    /// Answers from a TOML file, `key = value`; --answer wins over it
    #[arg(long, value_name = "FILE")]
    answers_file: Option<PathBuf>,
}

impl AnswerArgs {
    /// The answers, the file's first, then each --answer. `layers`: those whose table in the
    /// file holds their answers (`init` with several templates).
    fn answers(&self, layers: &[String]) -> Result<toml::Table> {
        let mut answers = match &self.answers_file {
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("cannot read {}", path.display()))?;
                file_answers(&text, layers)
                    .wrap_err_with(|| format!("{}: not a TOML table", path.display()))?
            }
            None => toml::Table::new(),
        };
        for answer in &self.answer {
            let (key, value) = answer
                .split_once('=')
                .map(|(key, value)| (key.trim(), value.trim()))
                .filter(|(key, _)| !key.is_empty())
                .ok_or_else(|| miette!("--answer {answer:?}: expected <key>=<value>"))?;
            answers.insert(key.to_owned(), parse_value(value));
        }
        Ok(answers)
    }
}

/// An `--answers-file`'s answers, typed as `--answer`'s: a float or a date is its text as written
/// (`3.10` stays "3.10", a choice's text).
fn file_answers(text: &str, layers: &[String]) -> Result<toml::Table> {
    let mut answers: toml::Table = toml::from_str(text).into_diagnostic()?;
    let doc: toml_edit::DocumentMut = text.parse().into_diagnostic()?;
    as_written(&mut answers, doc.as_table(), layers);
    Ok(answers)
}

/// Each float or date of `answers` as written in `doc`, also in a layer's table.
fn as_written(answers: &mut toml::Table, doc: &dyn toml_edit::TableLike, layers: &[String]) {
    for (key, value) in answers {
        match (value, doc.get(key)) {
            (toml::Value::Table(table), Some(item)) if layers.contains(key) => {
                if let Some(written) = item.as_table_like() {
                    as_written(table, written, &[]);
                }
            }
            (value @ (toml::Value::Float(_) | toml::Value::Datetime(_)), Some(item)) => {
                if let Some(written) = item.as_value() {
                    *value = written.to_string().trim().into();
                }
            }
            _ => {}
        }
    }
}

/// `init`'s answers, with several templates: `<layer>.<key>`, or a table named as a layer,
/// that layer's; the others `[shared]`'s. With one, the layer's, as given.
fn init_answers(manifest: &mut ManifestFile, answers: &toml::Table) {
    let names = layer_names(manifest);
    match manifest.manifest().layers.len() {
        0 => return,
        1 => return set_answers(manifest, answers),
        _ => {}
    }
    for (key, value) in answers {
        // A layer's name may hold dots: the longest that starts the key.
        let prefixed = names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| Some((i, key.strip_prefix(name.as_str())?.strip_prefix('.')?)))
            .min_by_key(|(_, rest)| rest.len());
        let table = names.iter().position(|n| n == key).zip(value.as_table());
        match (table, prefixed) {
            (Some((index, table)), _) => {
                for (key, value) in table {
                    manifest.set_answer(index, key, value);
                }
            }
            (None, Some((index, key))) => manifest.set_answer(index, key, value),
            (None, None) => manifest.set_shared(key, value),
        }
    }
}

/// The names of the manifest's layers, with several; else none: one layer's answers need no
/// name.
fn layer_names(manifest: &ManifestFile) -> Vec<String> {
    let layers = &manifest.manifest().layers;
    let names = layers.iter().map(|l| l.name().to_owned());
    names.filter(|_| layers.len() > 1).collect()
}

/// A manifest with a layer per template, in order: two of the same name are an error.
fn with_layers(project: &Path, src: &[String]) -> Result<ManifestFile> {
    let mut manifest = ManifestFile::new(None);
    for src in src {
        manifest.add_layer(&relative_to_root(project, src.clone()), None, None)?;
    }
    Ok(manifest)
}

/// Writes `answers` as the last layer's.
fn set_answers(manifest: &mut ManifestFile, answers: &toml::Table) {
    let index = manifest.manifest().layers.len() - 1;
    for (key, value) in answers {
        manifest.set_answer(index, key, value);
    }
}

/// Exit codes: 0 success, 1 error, 2 conflicts to fix, 3 drift found by `check`.
fn main() -> Result<ExitCode> {
    run(Cli::parse()).map(ExitCode::from)
}

fn run(cli: Cli) -> Result<u8> {
    let git = git::Git {
        offline: cli.offline,
        verbose: cli.verbose,
        upgrade: false,
        trust: cli.trust,
        color: match cli.color {
            ColorChoice::Always => Some(true),
            ColorChoice::Never => Some(false),
            ColorChoice::Auto => None,
        },
    };
    let conflicts = |written: bool| if written { 2 } else { 0 };
    let manifest = &manifest_path(&cli.project);
    match cli.command {
        Command::Init {
            src,
            no_sync,
            answers,
        } => {
            if src.is_empty() && (!answers.answer.is_empty() || answers.answers_file.is_some()) {
                return Err(miette!(
                    "--answer and --answers-file answer a template: give its source"
                ));
            }
            let src = src
                .iter()
                .map(|s| expand_source(s))
                .collect::<Result<Vec<_>>>()?;
            let answers = answers.answers(&layer_names(&with_layers(&cli.project, &src)?))?;
            if !src.is_empty() && !no_sync {
                return init_sync(&cli.project, &src, &answers, git);
            }
            std::fs::create_dir_all(&cli.project).into_diagnostic()?;
            let mut new = ManifestFile::new(None);
            let mut next = "";
            for src in src {
                new.add_layer(&relative_to_root(&cli.project, src), None, None)?;
                // `init` refuses an existing manifest: nothing to fetch then.
                if !manifest.exists() && add_questions(&mut new, &cli.project, git)? {
                    next = ANSWER_THEN_SYNC;
                } else if next.is_empty() {
                    next = SYNC;
                }
            }
            init_answers(&mut new, &answers);
            init(manifest, &new)?;
            print!("{next}");
            Ok(0)
        }
        Command::Render { src, dest } => render(&src, &dest).map(|()| 0),
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "tpl3k", &mut script);
            std::io::stdout().write_all(&script).into_diagnostic()?;
            Ok(0)
        }
        Command::Sync {
            dry_run,
            no_input,
            layer,
            restore,
        } => {
            let restore = restore.as_deref().map(project_path);
            let (restore, layer) = (restore.as_deref(), layer.as_deref());
            sync::sync(manifest, dry_run, no_input, git, restore, layer).map(conflicts)
        }
        Command::Status => inspect::status(manifest, cli.format).map(|()| 0),
        Command::Diff { path } => {
            inspect::diff(manifest, git, path.as_deref().map(project_path).as_deref()).map(|()| 0)
        }
        Command::Resolve { path } => inspect::resolve(manifest, &project_path(&path)).map(|()| 0),
        Command::Check => {
            inspect::check(manifest, git, cli.format).map(|drift| if drift { 3 } else { 0 })
        }
        Command::Outdated => upgrade::outdated(manifest, git, cli.format).map(|()| 0),
        Command::Upgrade {
            name,
            latest,
            no_input,
        } => {
            let git = git::Git {
                upgrade: true,
                ..git
            };
            upgrade::upgrade(manifest, git, name.as_deref(), latest, no_input).map(conflicts)
        }
        Command::Add {
            src,
            version,
            name,
            no_sync,
            answers,
        } => {
            let answers = answers.answers(&[])?;
            let src = relative_to_root(&cli.project, expand_source(&src)?);
            if no_sync {
                let mut edited = read_manifest(manifest)?;
                edited.add_layer(&src, name.as_deref(), version.as_deref())?;
                let next = match add_questions(&mut edited, &cli.project, git)? {
                    true => ANSWER_THEN_SYNC,
                    false => SYNC,
                };
                set_answers(&mut edited, &answers);
                sync::write_atomic(manifest, edited.to_string().as_bytes(), false)?;
                print!("Edited {}\n{next}", manifest.display());
                return Ok(0);
            }
            let mut added = String::new();
            let written = edit_then_sync(manifest, git, |m| {
                m.add_layer(&src, name.as_deref(), version.as_deref())?;
                set_answers(m, &answers);
                added = m.manifest().layers.last().expect("added").name().to_owned();
                Ok(())
            })?;
            if version.is_none()
                && let Err(e) = pin_major(manifest, &added)
            {
                eprintln!("warning: {e:?}");
            }
            Ok(conflicts(written))
        }
        Command::Remove { name } => edit_then_sync(manifest, git, |m| {
            let index = layer_index(m, &name)?;
            m.remove_layer(index);
            Ok(())
        })
        .map(conflicts),
    }
}

fn render(src: &Path, dest: &Path) -> Result<()> {
    let (spec, files) = template::read(src)?;
    let empty = toml::Table::new();
    let answers = resolve::resolve_answers(&spec, &empty, &empty, false, template::ask)?;
    render::check_answers(&spec, &answers, &empty)?;
    let (tree, _) = render::render(&spec, &files, &answers, &empty)?;
    template::write(dest, &tree)?;
    println!("Rendered {} files into {}", tree.len(), dest.display());
    Ok(())
}

/// Edits the manifest, writes it, then syncs. A sync that fails before writing anything puts
/// the manifest back; once files are written, the edited manifest stays, so that
/// `tpl3k sync` can finish. Returns whether conflicts were written.
fn edit_then_sync(
    manifest_path: &Path,
    git: git::Git,
    edit: impl FnOnce(&mut ManifestFile) -> Result<()>,
) -> Result<bool> {
    let before = std::fs::read_to_string(manifest_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read {}", manifest_path.display()))?;
    let mut manifest = ManifestFile::parse(&before)?;
    edit(&mut manifest)?;
    sync::write_atomic(manifest_path, manifest.to_string().as_bytes(), false)?;
    match sync::prepare(manifest_path, git, false, None, None, true) {
        Ok(prepared) => sync::apply_prepared(manifest_path, prepared, false),
        // A migration's command ran: the edited manifest stays, for `tpl3k sync`.
        Err(e) if sync::CHANGED.load(std::sync::atomic::Ordering::Relaxed) => Err(e),
        Err(e) => {
            if let Err(restore) = sync::write_atomic(manifest_path, before.as_bytes(), false) {
                eprintln!("warning: {restore:?}");
            }
            Err(e)
        }
    }
}

fn read_manifest(path: &Path) -> Result<ManifestFile> {
    let text = std::fs::read_to_string(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read {}", path.display()))?;
    Ok(ManifestFile::parse(&text)?)
}

fn layer_index(manifest: &ManifestFile, name: &str) -> Result<usize> {
    let layers = &manifest.manifest().layers;
    layers
        .iter()
        .position(|l| l.name() == name)
        .ok_or_else(|| miette!("no layer named {name:?} in the manifest"))
}

/// `<value>` as TOML (`true`, `3`, `["a"]`, `"x"`), else as text. A float or a date stays
/// text: no question takes one, and `3.13` is a choice's text.
fn parse_value(text: &str) -> toml::Value {
    let parsed = format!("v = {text}")
        .parse::<toml::Table>()
        .ok()
        .and_then(|mut t| t.remove("v"));
    match parsed {
        Some(toml::Value::Float(_) | toml::Value::Datetime(_)) | None => text.into(),
        Some(value) => value,
    }
}

/// For a Git template resolved to a release, when the manifest asks for nothing: `^X.Y.Z`, so
/// that `upgrade` keeps compatible versions (the same major, the same minor for 0.x), as
/// `cargo add` does.
fn pinned_version(layer: &Layer, tag: &str) -> Option<String> {
    let free = layer.version.is_none() && layer.branch.is_none() && layer.rev.is_none();
    (free && git::is_git(&layer.src)).then(|| resolve::pin_major(tag))?
}

/// After `init` or `add`: writes the `pinned_version` of what was synced.
fn pin_major(manifest_path: &Path, name: &str) -> Result<()> {
    let mut manifest = read_manifest(manifest_path)?;
    let (_, lock) = sync::read_lock(&sync::root(manifest_path))?;
    let Some(index) = manifest
        .manifest()
        .layers
        .iter()
        .position(|l| l.name() == name)
    else {
        return Ok(());
    };
    let layer = &manifest.manifest().layers[index];
    let Some(locked) = lock.layers.iter().find(|l| l.name == name) else {
        return Ok(());
    };
    let Some(tag) = &locked.resolved_version else {
        return Ok(());
    };
    if let Some(version) = pinned_version(layer, tag) {
        manifest.set_version(index, &version);
        sync::write_atomic(manifest_path, manifest.to_string().as_bytes(), false)?;
        println!("version = {version:?} in {}", manifest_path.display());
    }
    Ok(())
}

/// What to do after `--no-sync`.
const SYNC: &str = "Then run `tpl3k sync`\n";
const ANSWER_THEN_SYNC: &str = "Answer the template's questions there, then run `tpl3k sync`\n";

/// `--no-sync`: the questions of the last layer's template, and the version `init` pins.
/// Returns whether it has questions.
fn add_questions(manifest: &mut ManifestFile, root: &Path, git: git::Git) -> Result<bool> {
    let index = manifest.manifest().layers.len() - 1;
    let layer = &manifest.manifest().layers[index];
    let spec = if git::is_git(&layer.src) {
        let repo = git.repo(root, &layer.src)?;
        repo.fetch()?;
        let (tag, commit) = repo.resolve(layer)?;
        if let Some(version) = tag.and_then(|t| pinned_version(layer, &t)) {
            manifest.set_version(index, &version);
        }
        repo.read(&commit)?.0
    } else {
        template::read(&sync::local_source(root, &layer.src))?.0
    };
    manifest
        .add_questions(&spec)
        .into_diagnostic()
        .wrap_err("--no-sync needs the layers written as [[layers]]")?;
    Ok(!spec.questions.is_empty())
}

fn manifest_path(project: &Path) -> PathBuf {
    if project == Path::new(".") {
        PathBuf::from(sync::MANIFEST)
    } else {
        project.join(sync::MANIFEST)
    }
}

/// `init` from a template, then the first sync. The manifest stays in memory until the
/// questions are answered: a cancel leaves nothing, and the screen may choose another folder.
/// Any other error writes the project's folder and manifest, to fix and `tpl3k sync`.
fn init_sync(project: &Path, src: &[String], answers: &toml::Table, git: git::Git) -> Result<u8> {
    let new = |project: &Path| {
        let mut manifest = with_layers(project, src)?;
        init_answers(&mut manifest, answers);
        Ok::<_, miette::Report>(manifest)
    };
    let create = |project: &Path, manifest: &ManifestFile| {
        std::fs::create_dir_all(project).into_diagnostic()?;
        init(&manifest_path(project), manifest)
    };
    let was_created = |path: &Path| {
        let path = path.display().to_string();
        move |e: miette::Report| {
            e.wrap_err(format!("{path} was created: fix it, then run `tpl3k sync`"))
        }
    };
    let mut manifest = manifest_path(project);
    if manifest.exists() {
        return Err(miette!(
            "{} exists: this is already a tpl3k project",
            manifest.display()
        ));
    }
    let mut folder = None;
    let prepared = sync::prepare_from(
        &manifest,
        new(project)?,
        &mut folder,
        git,
        false,
        None,
        None,
        true,
    );
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(e) if e.downcast_ref::<sync::Cancelled>().is_some() => {
            return Err(miette!("cancelled: nothing was created"));
        }
        // In the folder chosen on the screen, if any.
        Err(e) => {
            let project = folder.as_deref().unwrap_or(project);
            create(project, &new(project)?)?;
            return Err(was_created(&manifest_path(project))(e));
        }
    };
    let written = match folder {
        None => {
            create(project, &new(project)?)?;
            sync::apply_prepared(&manifest, prepared, false)
        }
        // Another folder: its own plan, with the answers of the screen.
        Some(folder) => {
            manifest = manifest_path(&folder);
            let mut chosen = new(&folder)?;
            for (layer, name, value) in prepared.asked() {
                chosen.set_answer(layer, name, value);
            }
            create(&folder, &chosen)?;
            sync::sync(&manifest, false, true, git, None, None)
        }
    }
    .map_err(was_created(&manifest))?;
    // The project is generated: a manifest left without `version` is only a warning.
    let names = read_manifest(&manifest).map(|m| {
        let layers = m.manifest().layers.iter();
        layers.map(|l| l.name().to_owned()).collect::<Vec<_>>()
    });
    for pinned in names.map_or_else(
        |e| vec![Err(e)],
        |names| names.iter().map(|n| pin_major(&manifest, n)).collect(),
    ) {
        if let Err(e) = pinned {
            eprintln!("warning: {e:?}");
        }
    }
    Ok(if written { 2 } else { 0 })
}

fn init(path: &Path, manifest: &ManifestFile) -> Result<()> {
    // create_new: never overwrite an existing manifest.
    std::fs::create_dir_all(path.parent().unwrap_or(path))
        .and_then(|()| std::fs::File::create_new(path))
        .and_then(|mut f| std::io::Write::write_all(&mut f, manifest.to_string().as_bytes()))
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot create {}", path.display()))?;
    println!("Created {}", path.display());
    Ok(())
}

/// `gh:<owner>/<repo>` and `gl:<path>` on the command line: the full URL, which the manifest
/// keeps (explicit for `trusted_sources` and in a review). Anything else as given.
fn expand_source(src: &str) -> Result<String> {
    let (host, path) = match src.split_once(':') {
        Some(("gh", path)) => ("github.com", path),
        Some(("gl", path)) => ("gitlab.com", path),
        _ => return Ok(src.to_owned()),
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    // Names only: no URL syntax (`?`, `#`, `%`), no option (`-`), no `.` or `..`.
    let name = |p: &&str| {
        !p.is_empty()
            && !p.starts_with(['-', '.'])
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    let named = parts.len() >= 2 && parts.iter().all(name);
    if !named || (host == "github.com" && parts.len() != 2) {
        return Err(miette!(
            "{src:?}: expected gh:<owner>/<repo> or gl:<group>/<project>"
        ));
    }
    Ok(format!("https://{host}/{path}.git"))
}

/// A local `src` is given from the current folder, but the manifest stores it from the
/// project's root, where `sync` reads it.
fn relative_to_root(root: &Path, src: String) -> String {
    let dir = Some(root).filter(|d| *d != Path::new("."));
    let local = !git::is_git(&src) && Path::new(&src).is_relative();
    let (Some(dir), true) = (dir, local) else {
        return src;
    };
    let (Some(target), Some(base)) = (sync::real(Path::new(&src)), sync::real(dir)) else {
        return src; // sync reports the missing folder
    };
    let common = target
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = PathBuf::new();
    base.components().skip(common).for_each(|_| rel.push(".."));
    target.components().skip(common).for_each(|c| rel.push(c));
    rel.to_string_lossy().replace('\\', "/")
}

/// A path as the lock spells it: `/` separators, no leading `./`.
fn project_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").map_or(path.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::expand_source;

    #[test]
    fn short_sources_expand_to_their_url() {
        let ok = |src: &str| expand_source(src).unwrap();
        assert_eq!(ok("gh:o/r"), "https://github.com/o/r.git");
        assert_eq!(ok("gh:o/r.git"), "https://github.com/o/r.git");
        assert_eq!(ok("gl:group/sub/p/"), "https://gitlab.com/group/sub/p.git");
        // Not a shortcut: as given.
        for src in [
            "../tpl",
            "git+ssh://h/r",
            "https://h/r",
            "C:/tpl",
            "ghost:x",
        ] {
            assert_eq!(ok(src), src);
        }
        assert_eq!(ok("gh:o.k/r_1-x"), "https://github.com/o.k/r_1-x.git");
        for bad in [
            "gh:o",
            "gh:o/r/x",
            "gh:/r",
            "gh:o/../r",
            "gh:-o/r",
            "gl:g",
            "gl:g/-x",
            "gh:o/%2E%2E",
            "gh:o/r#x",
            "gh:o/r?x",
            "gh:o/r x",
            "gh:o/.r",
        ] {
            assert!(expand_source(bad).is_err(), "{bad}");
        }
    }
}
