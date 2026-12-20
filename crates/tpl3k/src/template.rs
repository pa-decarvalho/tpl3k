//! Reading a local template and writing a rendering: the file system side of `tpl3k render`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::Path;

use std::sync::atomic::{AtomicBool, Ordering};

use inquire::validator::Validation;
use inquire::{Confirm, CustomType, Editor, MultiSelect, Select, Text};
use miette::{IntoDiagnostic, Result, WrapErr, miette};
use tpl3k_core::model::{self, FileEntry, Question, QuestionType, TemplateSpec, Tree};

pub fn read(src: &Path) -> Result<(TemplateSpec, Tree)> {
    let spec_path = src.join(model::TEMPLATE);
    let text = fs::read_to_string(&spec_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read {}", spec_path.display()))?;
    let mut spec = TemplateSpec::parse_with(&text, parts(src)?)?;
    spec.includes = includes(src)?;
    let root = src.join(&spec.template.folder);
    let mut tree = Tree::new();
    if root.try_exists().into_diagnostic()? {
        walk(&root, &root, &mut tree)
            .wrap_err_with(|| format!("cannot read {}", root.display()))?;
    }
    if tree.is_empty() {
        return Err(no_folder(&spec, &src.display().to_string()));
    }
    Ok((spec, tree))
}

pub fn not_a_folder(path: &str) -> miette::Report {
    miette!("{path}: not a folder (symlinks are not supported)")
}

/// The files of `.tpl3k/template.d/`, by path.
fn parts(src: &Path) -> Result<BTreeMap<String, String>> {
    let mut parts = BTreeMap::new();
    let dir = src.join(model::PARTS);
    no_link(src)?;
    let cannot_read = |path: &Path| format!("cannot read {}", path.display());
    // Not followed: Git would not read a link, and one that leads nowhere is not "no folder".
    match fs::symlink_metadata(&dir) {
        Ok(kind) if kind.is_dir() => {}
        Ok(_) => return Err(not_a_folder(&dir.display().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(parts),
        Err(e) => return Err(e).into_diagnostic().wrap_err_with(|| cannot_read(&dir)),
    }
    let entries = fs::read_dir(&dir).into_diagnostic();
    for entry in entries.wrap_err_with(|| cannot_read(&dir))? {
        let entry = entry.into_diagnostic()?;
        let path = entry.path();
        let name = format!("{}/{}", model::PARTS, entry.file_name().to_string_lossy());
        let kind = entry.file_type().into_diagnostic()?;
        if kind.is_dir() || !model::is_part(&name) {
            continue;
        }
        if kind.is_symlink() {
            return Err(miette!("{}: symlinks are not supported", path.display()));
        }
        let text = fs::read_to_string(&path).into_diagnostic();
        parts.insert(name, text.wrap_err_with(|| cannot_read(&path))?);
    }
    Ok(parts)
}

/// The files of `.tpl3k/includes/`, by path in it.
fn includes(src: &Path) -> Result<BTreeMap<String, String>> {
    let dir = src.join(model::INCLUDES);
    no_link(src)?;
    // Not followed: Git would not read a link.
    match fs::symlink_metadata(&dir) {
        Ok(kind) if kind.is_dir() => {}
        Ok(_) => return Err(not_a_folder(&dir.display().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => {
            return Err(e)
                .into_diagnostic()
                .wrap_err_with(|| format!("cannot read {}", dir.display()));
        }
    }
    let mut tree = Tree::new();
    walk(&dir, &dir, &mut tree).wrap_err_with(|| format!("cannot read {}", dir.display()))?;
    // Not text, as a `.DS_Store`: no part.
    Ok(tree
        .into_iter()
        .filter_map(|(path, entry)| Some((path, String::from_utf8(entry.content).ok()?)))
        .collect())
}

/// Refuses a `.tpl3k` that is a link: what is under it would be read from elsewhere.
fn no_link(src: &Path) -> Result<()> {
    let dir = src.join(".tpl3k");
    match fs::symlink_metadata(&dir) {
        Ok(kind) if kind.is_symlink() => Err(not_a_folder(&dir.display().to_string())),
        _ => Ok(()),
    }
}

/// An error, never an empty template: a sync would delete the project's files.
pub fn no_folder(spec: &TemplateSpec, src: &str) -> miette::Report {
    let name = &spec.template.folder;
    miette!(
        help = "before tpl3k 0.8 the folder was files/. In a project: `tpl3k upgrade` to a release \
                that has the new one (`--latest` beyond the version range). In the template: rename \
                the folder, or set `folder` under [template] in .tpl3k/template.toml",
        "{src}: no {name}/ folder, or nothing in it"
    )
}

fn walk(root: &Path, dir: &Path, tree: &mut Tree) -> Result<()> {
    for entry in fs::read_dir(dir).into_diagnostic()? {
        let entry = entry.into_diagnostic()?;
        let path = entry.path();
        // file_type() does not follow symlinks.
        let kind = entry.file_type().into_diagnostic()?;
        if kind.is_symlink() {
            return Err(miette!("{}: symlinks are not supported", path.display()));
        }
        if kind.is_dir() {
            walk(root, &path, tree)?;
            continue;
        }
        let rel: Vec<_> = path
            .strip_prefix(root)
            .expect("under root")
            .iter()
            .map(|c| {
                c.to_str()
                    .ok_or_else(|| miette!("{}: not UTF-8", path.display()))
            })
            .collect::<Result<_>>()?;
        let source = rel.join("/");
        let content = fs::read(&path).into_diagnostic()?;
        let executable = is_executable(&entry.metadata().into_diagnostic()?);
        tree.insert(
            source.clone(),
            FileEntry {
                content,
                executable,
                source,
            },
        );
    }
    Ok(())
}

/// Writes every file under `dest`, never over an existing one: checked for all files first,
/// so a refused rendering writes nothing.
pub fn write(dest: &Path, tree: &Tree) -> Result<()> {
    if let Some(path) = tree.keys().find(|p| dest.join(p).exists()) {
        return Err(miette!("{} already exists", dest.join(path).display()));
    }
    for (path, entry) in tree {
        let target = dest.join(path);
        let wrote = (|| -> io::Result<()> {
            fs::create_dir_all(target.parent().expect("has a parent"))?;
            let mut file = fs::File::create_new(&target)?;
            file.write_all(&entry.content)?;
            if entry.executable {
                set_executable(&file)?;
            }
            Ok(())
        })();
        wrote
            .into_diagnostic()
            .wrap_err_with(|| format!("cannot write {}", target.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn set_executable(file: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = file.metadata()?.permissions();
    // Executable for whoever can read it (umask kept), as git does.
    perms.set_mode(perms.mode() | (perms.mode() & 0o444) >> 2);
    file.set_permissions(perms)
}

#[cfg(not(unix))]
fn set_executable(_: &fs::File) -> io::Result<()> {
    Ok(())
}

/// Asks one question in the terminal, its default filled in; `None` without a terminal, on
/// Esc, or for a `table` question without fields (it must come from the manifest). Ctrl-C
/// stops tpl3k.
pub fn ask(name: &str, q: &Question) -> Option<toml::Value> {
    if !io::stdin().is_terminal() || INTERRUPTED.load(Ordering::Relaxed) {
        return None;
    }
    let help = q.help.as_deref().unwrap_or("");
    let labels: Vec<String> = (0..q.choices.len()).map(|i| q.label(i)).collect();
    let default = q.default.as_ref();
    let text = default.and_then(toml::Value::as_str).unwrap_or("");
    let index = |v: &toml::Value| q.choices.iter().position(|c| c == v);
    // Each field asked, `name.field`; `None` when one is not answered.
    let fields = || {
        let fields = q
            .fields
            .iter()
            .map(|(key, field)| Some((key.clone(), ask(&format!("{name}.{key}"), field)?)));
        fields
            .collect::<Option<toml::Table>>()
            .map(toml::Value::Table)
    };
    let value = match q.kind {
        QuestionType::Table if !q.fields.is_empty() => fields()?,
        // The items one by one, until no other is wanted.
        QuestionType::List if !q.fields.is_empty() => {
            // The default's items kept, more added; Esc stops adding, as no.
            let mut items = default
                .and_then(toml::Value::as_array)
                .cloned()
                .unwrap_or_default();
            loop {
                let message = format!("{name}: add item {}?", items.len() + 1);
                let more = Confirm::new(&message)
                    .with_default(items.is_empty())
                    .prompt();
                if matches!(more, Err(inquire::InquireError::OperationCanceled)) {
                    break;
                }
                if !answered(name, more)? {
                    break;
                }
                items.push(fields()?);
            }
            toml::Value::Array(items)
        }
        QuestionType::String if q.multiline => {
            let prompt = Editor::new(name).with_help_message(help);
            // The newline an editor ends a file with is not part of the answer.
            answered(name, prompt.with_predefined_text(text).prompt())?
                .trim_end_matches(['\n', '\r'])
                .into()
        }
        QuestionType::String => {
            // Filled in as text to edit: the field can still be emptied.
            let prompt = Text::new(name)
                .with_help_message(help)
                .with_placeholder(q.placeholder.as_deref().unwrap_or(""))
                .with_initial_value(text);
            answered(name, prompt.prompt())?.into()
        }
        QuestionType::Int => {
            let mut prompt = CustomType::<i64>::new(name).with_help_message(help);
            if let Some(n) = default.and_then(toml::Value::as_integer) {
                prompt = prompt.with_default(n);
            }
            answered(name, prompt.prompt())?.into()
        }
        QuestionType::Float => {
            // `inf` and `NaN` read as numbers: asked again, as a word is.
            let finite = |n: &f64| match n.is_finite() {
                true => Ok(Validation::Valid),
                false => Ok(Validation::Invalid("a finite number".into())),
            };
            let mut prompt = CustomType::<f64>::new(name)
                .with_help_message(help)
                .with_validator(finite);
            if let Some(n) = default.and_then(toml::Value::as_float) {
                prompt = prompt.with_default(n);
            }
            answered(name, prompt.prompt())?.into()
        }
        QuestionType::Bool => {
            let mut prompt = Confirm::new(name).with_help_message(help);
            if let Some(b) = default.and_then(toml::Value::as_bool) {
                prompt = prompt.with_default(b);
            }
            answered(name, prompt.prompt())?.into()
        }
        // By index: two choices may show the same label (1 and "1").
        QuestionType::Choice => {
            let start = default.and_then(index).unwrap_or(0);
            let prompt = Select::new(name, labels).with_help_message(help);
            let chosen = answered(name, prompt.with_starting_cursor(start).raw_prompt())?;
            q.choices[chosen.index].clone()
        }
        QuestionType::Multichoice => {
            let picked: Vec<usize> = default
                .and_then(toml::Value::as_array)
                .map(|a| a.iter().filter_map(index).collect())
                .unwrap_or_default();
            let prompt = MultiSelect::new(name, labels).with_help_message(help);
            let chosen = answered(name, prompt.with_default(&picked).raw_prompt())?;
            let mut indexes: Vec<usize> = chosen.iter().map(|c| c.index).collect();
            // The default's ticks kept: the default itself, in its order, so it is not stored.
            indexes.sort_unstable();
            let mut kept = picked.clone();
            kept.sort_unstable();
            kept.dedup();
            if default.is_some() && kept == indexes {
                return default.cloned();
            }
            toml::Value::Array(indexes.iter().map(|&i| q.choices[i].clone()).collect())
        }
        QuestionType::List => {
            let items: Vec<&str> = default
                .and_then(toml::Value::as_array)
                .map(|a| a.iter().filter_map(toml::Value::as_str).collect())
                .unwrap_or_default();
            let joined = items.join(", ");
            let prompt = Text::new(name).with_help_message("comma separated");
            let text = answered(name, prompt.with_initial_value(&joined).prompt())?;
            // Left as filled in: the default itself (an item may hold a comma).
            if default.is_some() && text == joined {
                return default.cloned();
            }
            let items = text.split(',').map(str::trim).filter(|s| !s.is_empty());
            toml::Value::Array(items.map(toml::Value::from).collect())
        }
        QuestionType::Table => return None,
    };
    Some(value)
}

/// Ctrl-C at a prompt: no other question is asked, and the command stops (`sync` checks it,
/// so that `add` puts the manifest back), rather than a default taken in silence.
pub static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// A prompt's answer; `None` on Esc, Ctrl-C (see `INTERRUPTED`) or an error, which is said.
fn answered<T>(name: &str, result: inquire::error::InquireResult<T>) -> Option<T> {
    use inquire::InquireError::{IO, OperationCanceled, OperationInterrupted};
    match result {
        Ok(value) => Some(value),
        Err(OperationInterrupted) => {
            INTERRUPTED.store(true, Ordering::Relaxed);
            None
        }
        Err(OperationCanceled) => None,
        // The editor's: it could not run.
        Err(e @ IO(_)) => {
            eprintln!("{name}: {e}; for an editor, set $VISUAL or $EDITOR");
            None
        }
        Err(e) => {
            eprintln!("{name}: {e}");
            None
        }
    }
}
