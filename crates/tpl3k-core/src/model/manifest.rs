//! The project manifest, `.tpl3k/project.toml`: written by the human, edited by the tool with
//! `toml_edit` so that comments and order are kept (docs/design.md, #4).

use std::collections::HashSet;
use std::fmt;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;

use super::{LockLayer, TemplateSpec};
use crate::Error;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub shared: toml::Table,
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Keyed by glob on the generated paths, in order: the last match wins.
    #[serde(default)]
    pub files: IndexMap<String, FileRule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub src: String,
    /// The template's folder in `src`, by default its root (#257).
    pub path: Option<String>,
    name: Option<String>,
    /// Exact tag or semver range, resolved against the Git tags.
    pub version: Option<String>,
    pub branch: Option<String>,
    pub rev: Option<String>,
    #[serde(default)]
    pub answers: toml::Table,
}

impl Layer {
    /// The `name`, else the last segment of `path`, else of `src` without `.git`.
    pub fn name(&self) -> &str {
        if let Some(name) = &self.name {
            return name;
        }
        if let Some(path) = &self.path {
            return path.rsplit('/').next().unwrap_or(path);
        }
        let last = self
            .src
            .trim_end_matches('/')
            .rsplit(['/', '\\', ':'])
            .next();
        let last = last.unwrap_or(&self.src);
        last.strip_suffix(".git").unwrap_or(last)
    }

    /// `src`, with `//<path>` when there is one: as given to `init`, for trust and messages.
    pub fn source(&self) -> String {
        match &self.path {
            Some(path) => format!("{}//{path}", self.src),
            None => self.src.clone(),
        }
    }

    /// Whether `locked` is this template: the same source and folder.
    pub fn is_locked_as(&self, locked: &LockLayer) -> bool {
        self.src == locked.src && self.path == locked.path
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    pub strategy: Option<Strategy>,
    pub lists: Option<crate::deep_merge::Lists>,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    #[default]
    Merge,
    Overwrite,
    CreateOnly,
    DeepMerge,
    Append,
    Ignore,
}

/// A manifest with its document: `to_string()` gives the text back, comments included.
#[derive(Debug)]
pub struct ManifestFile {
    doc: DocumentMut,
    manifest: Manifest,
}

impl ManifestFile {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let doc: DocumentMut = text.parse()?;
        let manifest: Manifest = toml::from_str(text).map_err(|source| Error::Manifest {
            help: crate::error::renamed(&source),
            source,
        })?;
        let mut names = HashSet::new();
        for layer in &manifest.layers {
            let refs = [&layer.version, &layer.branch, &layer.rev];
            if refs.iter().filter(|r| r.is_some()).count() > 1 {
                return Err(Error::LayerRef(layer.name().to_owned()));
            }
            if let Some(path) = &layer.path {
                crate::render::check_path(path)?;
            }
            if !names.insert(layer.name()) {
                return Err(Error::DuplicateLayer(layer.name().to_owned()));
            }
        }
        Ok(Self { doc, manifest })
    }

    /// The manifest `tpl3k init` writes, with `src` as its first layer when given.
    pub fn new(src: Option<&str>) -> Self {
        let mut text = String::from(
            "# tpl3k manifest: the templates (layers) of this project, in order, and their answers.\n\
             # Edit it, then run `tpl3k sync`.\n\n\
             # Shared values, visible to every layer that declares a question with the same name\n\
             [shared]\n",
        );
        if let Some(src) = src {
            text += &format!("\n[[layers]]\nsrc = {}\n", toml_edit::Value::from(src));
        }
        Self::parse(&text).expect("a new manifest is valid")
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Sets the layer's `version`, as `tpl3k upgrade --latest` does.
    pub fn set_version(&mut self, index: usize, version: &str) {
        let (layer, _) = self.layer_mut(index);
        match layer
            .get_mut("version")
            .and_then(toml_edit::Item::as_value_mut)
        {
            // Its comment and spacing stay.
            Some(old) => {
                let decor = old.decor().clone();
                *old = version.into();
                *old.decor_mut() = decor;
            }
            None => {
                layer.insert("version", toml_edit::value(version));
            }
        }
        self.manifest.layers[index].version = Some(version.to_owned());
    }

    /// Records an answer in `[layers.answers]` of the layer at `index`, the rest untouched.
    pub fn set_answer(&mut self, index: usize, key: &str, value: &toml::Value) {
        use toml_edit::Item;
        if self.answer_question(index, key, value) {
            return;
        }
        let (layer, inline) = self.layer_mut(index);
        if layer.get("answers").is_none() {
            let empty = match inline {
                true => toml_edit::value(toml_edit::InlineTable::new()),
                false => toml_edit::table(),
            };
            layer.insert("answers", empty);
        }
        let answers = layer.get_mut("answers").and_then(Item::as_table_like_mut);
        let edited: toml_edit::Value = value.to_string().parse().expect("a TOML value");
        answers
            .expect("answers is a table")
            .insert(key, toml_edit::value(edited));
        self.manifest.layers[index]
            .answers
            .insert(key.to_owned(), value.clone());
    }

    /// Removes an answer of the layer at `index`, the rest untouched: its default applies.
    /// Its line becomes its commented question again, `# key = default`: the comments above
    /// it stay where they are.
    pub fn remove_answer(&mut self, index: usize, key: &str, default: &toml::Value) {
        let text = self.doc.to_string();
        if let Some((start, end)) = answer_line(&text, index, key) {
            let name = toml_edit::Key::new(key);
            let commented = format!(
                "{}# {name} = {}{}",
                &text[..start],
                one_line(default),
                &text[end..]
            );
            if let Ok(edited) = Self::parse(&commented) {
                *self = edited;
                return;
            }
        }
        // An inline layer has no place for a comment.
        let (layer, _) = self.layer_mut(index);
        if let Some(answers) = layer
            .get_mut("answers")
            .and_then(toml_edit::Item::as_table_like_mut)
        {
            answers.remove(key);
        }
        self.manifest.layers[index].answers.remove(key);
    }

    /// Writes an answer in place of its commented question; `false`: there is none.
    fn answer_question(&mut self, index: usize, key: &str, value: &toml::Value) -> bool {
        let text = self.doc.to_string();
        let blocks = blocks(&text);
        let name = toml_edit::Key::new(key);
        let question = format!("# {name} =");
        let Some(last) = blocks.iter().rposition(|b| b.1 == Some(index)) else {
            return false;
        };
        let (start, end) = (
            blocks[last].0,
            blocks.get(last + 1).map_or(text.len(), |b| b.0),
        );
        let Some(line) = text[start..end]
            .split_inclusive('\n')
            .find(|l| l.starts_with(&question))
        else {
            return false;
        };
        let at = start + text[start..end].find(line).expect("a line of it");
        let after = &text[at + line.len()..];
        let Ok(edited) = Self::parse(&format!("{}{name} = {value}\n{after}", &text[..at])) else {
            return false; // answered above too
        };
        let done = edited.manifest.layers[index].answers.get(key) == Some(value);
        if done {
            *self = edited;
        }
        done
    }

    /// Appends a layer, as `tpl3k add` does; a name already taken is an error.
    pub fn add_layer(
        &mut self,
        src: &str,
        path: Option<&str>,
        name: Option<&str>,
        version: Option<&str>,
    ) -> Result<(), Error> {
        use toml_edit::{Item, Value, value};
        let mut layer = toml_edit::Table::new();
        layer.insert("src", value(src));
        if let Some(path) = path {
            layer.insert("path", value(path));
        }
        if let Some(name) = name {
            layer.insert("name", value(name));
        }
        if let Some(version) = version {
            layer.insert("version", value(version));
        }
        if let Some(Item::Value(Value::Array(layers))) = self.doc.get_mut("layers") {
            layers.push(layer.into_inline_table());
            // Parsed again: the new layer is checked as any other.
            *self = Self::parse(&self.doc.to_string())?;
            return Ok(());
        }
        // At the end of the text: what follows the last layer, comments too, stays with it.
        self.append(&format!("\n[[layers]]\n{layer}"))?;
        Ok(())
    }

    /// Writes the questions of `spec`, the last layer's template, as comments in its
    /// `[layers.answers]`: seen, but a default is not frozen in the project. The layer was just
    /// added, as `[[layers]]`.
    pub fn add_questions(&mut self, spec: &TemplateSpec) -> Result<(), Error> {
        if spec.questions.is_empty() {
            return Ok(());
        }
        let mut text = format!(
            "[layers.answers]\n\
             {QUESTIONS} To answer one, remove the `#` before its name; the\n\
             # others follow the template's default, shown as it is today.\n",
        );
        for (name, q) in &spec.questions {
            let choices: Vec<_> = q
                .choices
                .iter()
                .enumerate()
                .map(|(i, c)| match q.labels.get(i) {
                    Some(Some(label)) => format!("{c}: {}", toml::Value::from(label.as_str())),
                    _ => c.to_string(),
                })
                .collect();
            let about = match (&q.help, choices.is_empty()) {
                (help, true) => help.clone().unwrap_or_default(),
                (None, false) => choices.join(", "),
                (Some(help), false) => format!("{help} ({})", choices.join(", ")),
            };
            let about = match &q.when {
                Some(when) => format!("{about}\nOnly when {when}").trim_start().to_owned(),
                None => about,
            };
            let key = toml_edit::Key::new(name);
            let answer = match (self.manifest.shared.get(name), &q.default) {
                (Some(var), _) => format!("{key} = {}  # from [shared]", one_line(var)),
                (None, Some(default)) => format!("{key} = {}", one_line(default)),
                (None, None) => {
                    let kind = format!("{:?}", q.kind).to_lowercase();
                    format!("{key} =  # required: {kind}")
                }
            };
            text.push('\n');
            for line in about.lines().chain(answer.lines()) {
                text += if line.is_empty() { "#" } else { "# " };
                // TOML allows no control character in a comment.
                text.extend(line.chars().map(|c| if c.is_control() { ' ' } else { c }));
                text.push('\n');
            }
        }
        self.append(&text)
    }

    /// Adds `text` at the end of the document.
    fn append(&mut self, text: &str) -> Result<(), Error> {
        let before = self.doc.to_string();
        let before = before.trim_end();
        let text = format!("{before}\n{text}");
        *self = Self::parse(text.trim_start())?;
        Ok(())
    }

    /// Removes the layer at `index`, its answers and its questions with it. The other comments
    /// stay where they are.
    pub fn remove_layer(&mut self, index: usize) {
        use toml_edit::{Item, Value};
        if let Item::Value(Value::Array(layers)) = &mut self.doc["layers"] {
            layers.remove(index);
            self.manifest.layers.remove(index);
            return;
        }
        let text = self.doc.to_string();
        let blocks = blocks(&text);
        let first = blocks.first().map_or(text.len(), |b| b.0);
        let mut out = text[..first].to_owned();
        for (i, (start, owner)) in blocks.iter().enumerate() {
            let removed = |owner: &Option<usize>| *owner == Some(index);
            if removed(owner) {
                // The comment right above the header is about it.
                out.truncate(tail(&out, |line| line.starts_with('#')));
            }
            let end = blocks.get(i + 1).map_or(text.len(), |b| b.0);
            let block = &text[*start..end];
            if !removed(owner) {
                out += block;
                continue;
            }
            // After its last key: its questions, then comments that may be about anything.
            let after = tail(block, |line| line.is_empty() || line.starts_with('#'));
            let mut rest = skip_blank(&block[after..]);
            loop {
                let lines = rest.split_inclusive('\n');
                let paragraph: usize = lines
                    .take_while(|l| !l.trim().is_empty())
                    .map(str::len)
                    .sum();
                let (paragraph, next) = rest.split_at(paragraph);
                // Without a blank line after it, it is about the next header.
                let closed = !next.is_empty() || end == text.len();
                let question =
                    paragraph.starts_with(QUESTIONS) || paragraph.lines().any(is_question);
                if !closed || !question {
                    break;
                }
                rest = skip_blank(next);
            }
            out += rest;
        }
        *self = Self::parse(&out).expect("whole blocks were removed");
    }

    /// Sets a value of `[shared]`, the rest untouched.
    pub fn set_shared(&mut self, key: &str, value: &toml::Value) {
        if self.doc.get("shared").is_none() {
            self.append("\n[shared]\n").expect("no shared yet");
        }
        let edited: toml_edit::Value = value.to_string().parse().expect("a TOML value");
        let shared = &mut self.doc["shared"];
        shared
            .as_table_like_mut()
            .expect("[shared] is a table")
            .insert(key, toml_edit::value(edited));
        self.manifest.shared.insert(key.to_owned(), value.clone());
    }

    /// The layer's table: `[[layers]]`, or an inline `layers = [{ ... }]` (`true`), whose
    /// new keys must stay inline.
    fn layer_mut(&mut self, index: usize) -> (&mut dyn toml_edit::TableLike, bool) {
        use toml_edit::Item;
        match &mut self.doc["layers"] {
            Item::ArrayOfTables(layers) => {
                (layers.get_mut(index).expect("the layer exists"), false)
            }
            Item::Value(toml_edit::Value::Array(layers)) => {
                let layer = layers
                    .get_mut(index)
                    .and_then(toml_edit::Value::as_inline_table_mut);
                (layer.expect("the layer exists"), true)
            }
            _ => unreachable!("parsed as a list of layers"),
        }
    }
}

/// How the comment above a layer's questions starts.
const QUESTIONS: &str = "# The template's questions.";

/// Whether a line is a commented answer: `# key = value`.
fn is_question(line: &str) -> bool {
    let key = line.strip_prefix("# ").and_then(|l| l.split_once(" ="));
    key.is_some_and(|(key, _)| key.parse::<toml_edit::Key>().is_ok())
}

/// `text` from its first line that is not blank.
fn skip_blank(text: &str) -> &str {
    let lines = text.split_inclusive('\n');
    let blank: usize = lines
        .take_while(|l| l.trim().is_empty())
        .map(str::len)
        .sum();
    &text[blank..]
}

/// Where the last lines of `text` that are all `wanted` start.
fn tail(text: &str, wanted: impl Fn(&str) -> bool) -> usize {
    let lines = text.split_inclusive('\n').rev();
    let tail: usize = lines.take_while(|l| wanted(l.trim())).map(str::len).sum();
    text.len() - tail
}

/// Each `[table]` of the document in order: where its header starts, and its layer's index.
/// In `toml_edit`, the comments that end a table belong to the next one: an edit that must
/// keep them in place works on the text.
fn blocks(text: &str) -> Vec<(usize, Option<usize>)> {
    use toml_edit::{Item, Table};
    fn visit(
        table: &Table,
        layer: Option<usize>,
        top: bool,
        out: &mut Vec<(usize, Option<usize>)>,
    ) {
        for (key, item) in table {
            let tables: Vec<&Table> = match item {
                Item::Table(t) => vec![t],
                Item::ArrayOfTables(a) => a.iter().collect(),
                _ => continue,
            };
            for (i, t) in tables.into_iter().enumerate() {
                let layer = if top && key == "layers" {
                    Some(i)
                } else {
                    layer
                };
                if let (false, false, Some(span)) = (t.is_implicit(), t.is_dotted(), t.span()) {
                    out.push((span.start, layer));
                }
                visit(t, layer, false, out);
            }
        }
    }
    let doc = toml_edit::Document::parse(text).expect("parsed before");
    let mut out = Vec::new();
    visit(doc.as_table(), None, true, &mut out);
    out.sort_unstable();
    out
}

/// A value on one line, so that one `#` comments it out.
/// Where the line of a layer's answer is in `text`, from its start to its end (its comment
/// too), without the line break; `None` for an inline layer.
fn answer_line(text: &str, index: usize, key: &str) -> Option<(usize, usize)> {
    let doc = toml_edit::Document::parse(text).ok()?;
    let layer = doc.get("layers")?.as_array_of_tables()?.get(index)?;
    let answers = layer.get("answers")?.as_table()?;
    let (name, value) = answers.get_key_value(key)?;
    let start = text[..name.span()?.start].rfind('\n').map_or(0, |i| i + 1);
    let after = value.span()?.end;
    let end = text[after..].find('\n').map_or(text.len(), |i| after + i);
    Some((start, end))
}

fn one_line(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) if s.contains('\n') => {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '\n' => out += "\\n",
                    '"' | '\\' => out.extend(['\\', c]),
                    c if c.is_control() => out += &format!("\\u{:04X}", u32::from(c)),
                    c => out.push(c),
                }
            }
            out + "\""
        }
        toml::Value::Array(items) => {
            let items: Vec<_> = items.iter().map(one_line).collect();
            format!("[{}]", items.join(", "))
        }
        toml::Value::Table(t) if !t.is_empty() => {
            let pair = |(k, v)| format!("{} = {}", toml_edit::Key::new(k), one_line(v));
            let pairs: Vec<_> = t.iter().map(pair).collect();
            format!("{{ {} }}", pairs.join(", "))
        }
        other => other.to_string(),
    }
}

impl fmt::Display for ManifestFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"# Shared values, visible to every layer that declares a question with the same name
[shared]
project_name = "my-app"
owner_group = "infra"

[[layers]]
src = "git+https://gitlab.example.com/infra/templates/base.git"
version = "^2.1"          # semver range, resolved against Git tags

[[layers]]
src = "git+https://gitlab.example.com/infra/templates/python.git"
version = "1.4.0"
[layers.answers]
python_version = "3.12"
use_click = true

[[layers]]
src = "../templates/gitlab-ci"   # local path, for template development
name = "ci"                      # optional alias, defaults to the repo name
[layers.answers]
stages = ["lint", "test", "release"]

# Per-file overrides decided by the project
[files."README.md"]
strategy = "create-only"

[files."docs/**"]
strategy = "ignore"
"#;

    #[test]
    fn round_trip_keeps_everything() {
        let file = ManifestFile::parse(EXAMPLE).unwrap();
        assert_eq!(file.to_string(), EXAMPLE);
    }

    #[test]
    fn reads_the_example() {
        let file = ManifestFile::parse(EXAMPLE).unwrap();
        let m = file.manifest();
        let names: Vec<_> = m.layers.iter().map(Layer::name).collect();
        assert_eq!(names, ["base", "python", "ci"]);
        assert_eq!(m.layers[1].answers["use_click"].as_bool(), Some(true));
        assert_eq!(m.shared["project_name"].as_str(), Some("my-app"));
        assert_eq!(m.files["README.md"].strategy, Some(Strategy::CreateOnly));
    }

    #[test]
    fn rejects_bad_manifests() {
        let twice = "[[layers]]\nsrc = \"a/x\"\n[[layers]]\nsrc = \"b/x.git\"\n";
        assert!(matches!(ManifestFile::parse(twice), Err(Error::DuplicateLayer(n)) if n == "x"));
        let refs = "[[layers]]\nsrc = \"x\"\nversion = \"1\"\nbranch = \"main\"\n";
        assert!(matches!(ManifestFile::parse(refs), Err(Error::LayerRef(_))));
        let typo = "[[layers]]\nsrc = \"x\"\nverison = \"1\"\n";
        assert!(matches!(
            ManifestFile::parse(typo),
            Err(Error::Manifest { .. })
        ));
        let old = "[vars]\nx = 1\n";
        let help = |text| match ManifestFile::parse(text) {
            Err(Error::Manifest { help, .. }) => help,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            help(old).as_deref(),
            Some("[vars] is now [shared]: rename it")
        );
        assert_eq!(help("[[layers]]\nsrc = \"x\"\nvars = 1\n"), None);
        let strategy = "[files.\"a\"]\nstrategy = \"replace\"\n";
        assert!(ManifestFile::parse(strategy).is_err());
    }

    #[test]
    fn set_answer_keeps_the_rest() {
        let mut file = ManifestFile::parse(EXAMPLE).unwrap();
        file.set_answer(0, "project_name", &toml::Value::from("x"));
        file.set_answer(1, "use_click", &toml::Value::from(false));
        let text = file.to_string();
        assert!(text.contains("version = \"^2.1\"          # semver range"));
        let again = ManifestFile::parse(&text).unwrap();
        assert_eq!(
            again.manifest().layers[0].answers["project_name"].as_str(),
            Some("x")
        );
        assert_eq!(
            again.manifest().layers[1].answers["use_click"].as_bool(),
            Some(false)
        );
        assert_eq!(
            file.manifest().layers[1].answers["use_click"].as_bool(),
            Some(false)
        );
    }

    #[test]
    fn set_version_keeps_the_comment() {
        let mut file = ManifestFile::parse(EXAMPLE).unwrap();
        file.set_version(0, "^3.0.0");
        file.set_version(2, "1.0.0");
        let text = file.to_string();
        assert!(
            text.contains("version = \"^3.0.0\"          # semver range"),
            "{text}"
        );
        let again = ManifestFile::parse(&text).unwrap();
        assert_eq!(again.manifest().layers[2].version.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn set_answer_in_inline_layers() {
        let text = "layers = [{ src = \"a\" }, { src = \"b\", answers = { x = 1 } }]\n";
        let mut file = ManifestFile::parse(text).unwrap();
        file.set_answer(0, "y", &toml::Value::from(2));
        file.set_answer(1, "z", &toml::Value::from(3));
        let again = ManifestFile::parse(&file.to_string()).unwrap();
        assert_eq!(
            again.manifest().layers[0].answers["y"].as_integer(),
            Some(2)
        );
        assert_eq!(
            again.manifest().layers[1].answers["x"].as_integer(),
            Some(1)
        );
        assert_eq!(
            again.manifest().layers[1].answers["z"].as_integer(),
            Some(3)
        );
    }

    #[test]
    fn questions_are_comments_of_their_layer() {
        let spec = r#"
[template]
name = "t"
[questions.ci]
type = "choice"
help = "CI platform"
choices = [{ value = "github", label = "GitHub Actions" }, "none"]
[questions.owner]
type = "string"
default = "me"
when = "{{ ci == 'github' }}"
[questions.note]
type = "string"
help = "One\n\ntw\ro"
default = "a\n\nb\n"
[questions."a b"]
type = "table"
default = { x = 1 }
"#;
        let spec = TemplateSpec::parse(spec).unwrap();
        let mut m = ManifestFile::parse(
            "[shared]\nowner = \"us\"\n[[layers]]\nsrc = \"a\"\n# mine\n[files.x]\nstrategy = \"merge\"\n# last\n",
        )
        .unwrap();
        let before = m.to_string();
        m.add_layer("b", None, None, None).unwrap();
        m.add_questions(&spec).unwrap();
        m.add_layer("c", None, None, None).unwrap();
        let text = m.to_string();
        assert!(text.starts_with(&before), "{text}");
        assert!(
            text.contains(
                "\n# CI platform (\"github\": \"GitHub Actions\", \"none\")\n# ci =  # required: choice\n\n\
                 # Only when {{ ci == 'github' }}\n# owner = \"us\"  # from [shared]\n\n# One\n#\n# tw o\n"
            ),
            "{text}"
        );
        assert!(text.ends_with("\n\n[[layers]]\nsrc = \"c\"\n"), "{text}");
        assert!(m.manifest().layers[1].answers.is_empty());

        // Without their `#`, the lines are the answers shown, in the right layer.
        let start = text.find("# ci =").unwrap();
        let answered: String = text[start..]
            .lines()
            .filter(|l| !["# One", "#", "# tw o"].contains(l) && !l.starts_with("# Only"))
            .map(|l| l.strip_prefix("# ").unwrap_or(l))
            .map(|l| l.replace("ci = ", "ci = \"none\"") + "\n")
            .collect();
        let m = ManifestFile::parse(&(text[..start].to_owned() + &answered)).unwrap();
        let answers = &m.manifest().layers[1].answers;
        assert_eq!(answers["ci"].as_str(), Some("none"));
        assert_eq!(answers["note"].as_str(), Some("a\n\nb\n"));
        assert_eq!(answers["a b"]["x"].as_integer(), Some(1));

        // Answered at a prompt or in the screen: in place of the comment.
        let mut m = ManifestFile::parse(&text).unwrap();
        let value = toml::Value::from("none");
        m.set_answer(1, "ci", &value);
        let expected = text.replace("# ci =  # required: choice", "ci = \"none\"");
        assert_eq!(m.to_string(), expected);
        m.set_answer(1, "other", &value);
        assert_eq!(m.manifest().layers[1].answers.len(), 2);
        // Removed: its commented question again, the comments above it kept.
        m.remove_answer(1, "other", &value);
        m.remove_answer(1, "ci", &toml::Value::from(""));
        let back = expected.replace("ci = \"none\"\n", "# ci = \"\"\n# other = \"none\"\n");
        assert_eq!(m.to_string(), back);

        // Removing a layer takes its questions, and nothing of the others.
        for set in [false, true] {
            let mut m = ManifestFile::parse(&text).unwrap();
            if set {
                m.set_answer(1, "owner", &value);
            }
            m.remove_layer(1);
            let rest = format!("{before}\n[[layers]]\nsrc = \"c\"\n");
            assert_eq!(m.to_string(), rest);
        }
        let mut m = ManifestFile::parse(&text).unwrap();
        m.remove_layer(2);
        assert_eq!(m.to_string().trim_end(), text[..text.len() - 22].trim_end());
        m.remove_layer(1);
        assert_eq!(m.to_string().trim_end(), before.trim_end());
        let mut m = ManifestFile::parse(
            "# top\n\n# about a\n[[layers]]\nsrc = \"a\"\n# mine\n\n# about b\n[[layers]]\nsrc = \"b\"\n",
        )
        .unwrap();
        m.remove_layer(0);
        let kept = "# top\n\n# mine\n\n# about b\n[[layers]]\nsrc = \"b\"\n";
        assert_eq!(m.to_string(), kept);

        // The same with Windows' line endings.
        let mut m = ManifestFile::parse(&text.replace('\n', "\r\n")).unwrap();
        m.set_answer(1, "ci", &value);
        m.remove_layer(1);
        let rest = format!("{before}\n[[layers]]\nsrc = \"c\"\n");
        assert_eq!(m.to_string().replace("\r\n", "\n"), rest);

        // Inline layers have no place for comments.
        let mut m = ManifestFile::parse("layers = [{ src = \"a\" }]\n").unwrap();
        assert!(m.add_questions(&spec).is_err());
    }

    #[test]
    fn add_remove_and_shared_keep_the_rest() {
        let text = "# mine\n[shared]\nx = 1 # kept\n\n[[layers]]\nsrc = \"../a\"\n";
        let mut m = ManifestFile::parse(text).unwrap();
        m.add_layer("../b", None, Some("bee"), Some("^1")).unwrap();
        m.set_shared("y", &toml::Value::from("z"));
        let out = m.to_string();
        assert!(
            out.starts_with("# mine\n[shared]\nx = 1 # kept\ny = \"z\"\n"),
            "{out}"
        );
        assert!(
            out.ends_with("[[layers]]\nsrc = \"../b\"\nname = \"bee\"\nversion = \"^1\"\n"),
            "{out}"
        );
        let names: Vec<_> = m.manifest().layers.iter().map(Layer::name).collect();
        assert_eq!(names, ["a", "bee"]);
        // A name taken: refused.
        assert!(matches!(
            m.add_layer("x/a", None, None, None),
            Err(Error::DuplicateLayer(_))
        ));
        m.remove_layer(0);
        let reparsed = ManifestFile::parse(&m.to_string()).unwrap();
        assert_eq!(reparsed.manifest().layers[0].name(), "bee");
        assert!(!m.to_string().contains("../a"));

        // Inline layers stay inline; no layers yet: [[layers]].
        let mut m = ManifestFile::parse("layers = [{ src = \"../a\" }]\n").unwrap();
        m.add_layer("../b", None, None, None).unwrap();
        assert_eq!(
            m.to_string(),
            "layers = [{ src = \"../a\" }, { src = \"../b\" }]\n"
        );
        let mut m = ManifestFile::new(None);
        m.add_layer("../b", None, None, None).unwrap();
        assert!(m.to_string().ends_with("\n[[layers]]\nsrc = \"../b\"\n"));
    }

    #[test]
    fn new_manifest_is_valid() {
        assert!(ManifestFile::new(None).manifest().layers.is_empty());
        let file = ManifestFile::new(Some(r#"C:\templates\"base""#));
        let reparsed = ManifestFile::parse(&file.to_string()).unwrap();
        assert_eq!(reparsed.manifest().layers[0].src, r#"C:\templates\"base""#);
        assert_eq!(reparsed.manifest().layers[0].name(), "\"base\"");
    }
}
