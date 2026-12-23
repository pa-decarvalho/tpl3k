//! A template: `.tpl3k/template.toml` and the files of its `template/` folder (docs/design.md, #3).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use globset::{Glob, GlobMatcher};
use indexmap::IndexMap;
use serde::Deserialize;

use super::{ScreenSpec, Strategy};
use crate::Error;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateSpec {
    pub template: TemplateInfo,
    /// In declaration order: the order of the questions.
    #[serde(default)]
    pub questions: Questions,
    /// Values never asked, in declaration order: a text may use the answers and the values
    /// before it.
    #[serde(default)]
    pub variables: IndexMap<String, toml::Value>,
    /// What the answers must not be together.
    #[serde(default)]
    pub checks: Vec<Check>,
    /// Values the layers after this one read as `layers.<name>.<key>`, rendered after
    /// `[variables]`.
    #[serde(default)]
    pub exports: IndexMap<String, String>,
    /// In declaration order, keyed by source path in `template/`, without `.j2`, or by a glob
    /// on the generated paths.
    #[serde(default)]
    pub files: IndexMap<String, TemplateFileRule>,
    /// Commands run when a project goes from a version below theirs to theirs or later.
    #[serde(default)]
    pub migrations: Vec<Migration>,
    /// Commands run after a sync that wrote the layer's files, in order.
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// The questions' screen: its title, its colours.
    pub screen: Option<ScreenSpec>,
    /// The files of `INCLUDES`, by path in it: what `{% include %}` and `{% import %}` read,
    /// from memory only. Set by the reader, after `parse_with`.
    #[serde(skip)]
    pub includes: BTreeMap<String, String>,
    /// The keys of `files` that can be a glob.
    #[serde(skip)]
    globs: BTreeMap<String, GlobMatcher>,
    /// The keys of `files` that are a source path, known once the files are: never a glob, as
    /// `[id].ts`.
    #[serde(skip)]
    exact: OnceLock<BTreeSet<String>>,
}

/// A file of `.tpl3k/template.d/`: the same tables, without `[template]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    #[serde(default)]
    questions: IndexMap<String, Question>,
    #[serde(default)]
    variables: IndexMap<String, toml::Value>,
    #[serde(default)]
    checks: Vec<Check>,
    #[serde(default)]
    exports: IndexMap<String, String>,
    #[serde(default)]
    files: IndexMap<String, TemplateFileRule>,
    #[serde(default)]
    migrations: Vec<Migration>,
    #[serde(default)]
    hooks: Vec<Hook>,
    screen: Option<ScreenSpec>,
}

/// A template's manifest, and the folder of the files that complete it.
pub const TEMPLATE: &str = ".tpl3k/template.toml";
pub const PARTS: &str = ".tpl3k/template.d";
/// The folder of the parts the template's files include or import, never generated.
pub const INCLUDES: &str = ".tpl3k/includes";

/// Whether the template's manifest reads `path`: a `.toml` file directly in `PARTS`.
pub fn is_part(path: &str) -> bool {
    let name = path.strip_prefix(PARTS).and_then(|n| n.strip_prefix('/'));
    name.is_some_and(|n| n.ends_with(".toml") && !n.contains('/'))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateInfo {
    pub name: String,
    pub min_tool_version: Option<String>,
    /// The folder of the template that holds what it generates.
    #[serde(default = "default_folder")]
    pub folder: String,
    /// Rendered and printed after the layer's first sync.
    pub message_after_generate: Option<String>,
    /// Rendered and printed after a sync that moved the layer to another revision.
    pub message_after_upgrade: Option<String>,
}

impl Question {
    /// What the prompt shows for the choice at `index`: its label, else its value (a text as
    /// is, another value as TOML).
    pub fn label(&self, index: usize) -> String {
        if let Some(Some(label)) = self.labels.get(index) {
            return label.clone();
        }
        let choice = &self.choices[index];
        choice
            .as_str()
            .map_or_else(|| choice.to_string(), str::to_owned)
    }

    /// The environment variable that gives the secret `name` (#166): `db-password` gives
    /// `TPL3K_SECRET_DB_PASSWORD`, a name a shell can set.
    pub fn secret_var(name: &str) -> String {
        let name = name.chars().map(|c| match c.is_ascii_alphanumeric() {
            true => c.to_ascii_uppercase(),
            false => '_',
        });
        format!("TPL3K_SECRET_{}", name.collect::<String>())
    }

    /// A table the screen never asks: given in the project's manifest.
    pub fn is_free_table(&self) -> bool {
        self.kind == QuestionType::Table && self.fields.is_empty()
    }

    /// Its labels split, its default as the answers take it, and its fields' too; a table
    /// with fields takes theirs as its default, when each has one.
    fn prepare(&mut self) -> Result<(), String> {
        self.split_labels()?;
        for (name, field) in &mut self.fields {
            field
                .prepare()
                .map_err(|e| format!("field {name:?}: {e}"))?;
        }
        if self.kind == QuestionType::Table && !self.fields.is_empty() {
            if self.default.is_some() {
                return Err("a table with fields takes its default from theirs".into());
            }
            let defaults = self
                .fields
                .iter()
                .map(|(k, f)| Some((k.clone(), f.default.clone()?)));
            self.default = defaults
                .collect::<Option<toml::Table>>()
                .map(toml::Value::Table);
        }
        // A `float`'s `default = 1` as the answers take it, `1.0`: compared alike.
        self.default = self
            .default
            .take()
            .map(|d| crate::resolve::normalize(self, d));
        Ok(())
    }

    /// What a question cannot hold; `field`: one of a table's or a list's fields.
    fn mistake(&self, field: bool) -> Option<String> {
        let (table, list) = (QuestionType::Table, QuestionType::List);
        if matches!(self.kind, QuestionType::Choice | QuestionType::Multichoice)
            && self.choices.is_empty()
        {
            return Some("no choices".into());
        }
        if self.kind != QuestionType::String && (self.placeholder.is_some() || self.multiline) {
            return Some("placeholder and multiline are for a string".into());
        }
        // The editor shows no placeholder: it would be lost without a word.
        if self.placeholder.is_some() && self.multiline {
            return Some("placeholder or multiline, not both".into());
        }
        if self.secret && (self.kind != QuestionType::String || self.multiline) {
            return Some("a secret is a `string` of one line".into());
        }
        if field && self.secret {
            return Some("a field cannot be secret".into());
        }
        if !self.fields.is_empty() && ![table, list].contains(&self.kind) {
            return Some("fields are for a table or a list".into());
        }
        // ponytail: one level; a table in a table, when a template needs one.
        if field && (self.kind == table || !self.fields.is_empty() || self.when.is_some()) {
            return Some("a field is no table, has no fields and no `when`".into());
        }
        // Two rows shown alike: which is which? Without labels, as before: [1, "1"] is
        // picked by index.
        if self.labels.iter().any(Option::is_some) {
            let shown: BTreeSet<String> = (0..self.choices.len()).map(|i| self.label(i)).collect();
            if shown.len() < self.choices.len() {
                return Some("two choices are shown the same".into());
            }
        }
        if let Some(re) = &self.validate
            && let Err(e) = regex::Regex::new(re)
        {
            return Some(e.to_string());
        }
        if let Some(when) = &self.when
            && let Err(e) = crate::render::check_syntax(when)
        {
            return Some(e.to_string());
        }
        for (name, f) in &self.fields {
            if let Some(why) = f.mistake(true) {
                return Some(format!("field {name:?}: {why}"));
            }
        }
        None
    }

    /// `{ value = …, label = "…" }` in `choices`: the value stays there, the label goes to
    /// `labels`.
    fn split_labels(&mut self) -> Result<(), String> {
        let mut labels = Vec::with_capacity(self.choices.len());
        for choice in &mut self.choices {
            let toml::Value::Table(table) = choice else {
                labels.push(None);
                continue;
            };
            let bad = || {
                format!("a choice as a table is {{ value = ..., label = \"...\" }}, not {table}")
            };
            if table.keys().any(|k| k != "value" && k != "label") {
                return Err(bad());
            }
            let (Some(value), Some(toml::Value::String(label))) =
                (table.get("value"), table.get("label"))
            else {
                return Err(bad());
            };
            if value.is_table() || label.trim().is_empty() {
                return Err(bad());
            }
            labels.push(Some(label.clone()));
            *choice = value.clone();
        }
        self.labels = labels;
        Ok(())
    }
}

fn default_folder() -> String {
    "template".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    #[serde(rename = "type")]
    pub kind: QuestionType,
    pub help: Option<String>,
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub choices: Vec<toml::Value>,
    /// What the prompt shows for each choice, from `{ value = …, label = "…" }` in `choices`;
    /// the manifest keeps the value.
    #[serde(skip)]
    pub labels: Vec<Option<String>>,
    /// Regex a `string` answer must match.
    pub validate: Option<String>,
    /// A `string`'s example, grey in the empty field: not a default.
    pub placeholder: Option<String>,
    /// A `string` written in the user's editor (`$VISUAL`, `$EDITOR`), over several lines.
    #[serde(default)]
    pub multiline: bool,
    /// Rendered with the answers before it: the question is asked only when it gives `true`.
    pub when: Option<String>,
    /// A `string` typed masked, never stored: given by `TPL3K_SECRET_<NAME>` or asked at each
    /// sync (#166).
    #[serde(default)]
    pub secret: bool,
    /// A `table`'s keys, or each item's of a `list` (a list of tables): each a question
    /// (#232). A table without them is never asked.
    #[serde(default)]
    pub fields: Questions,
}

/// Questions by name, in the template's order.
pub type Questions = IndexMap<String, Question>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionType {
    String,
    Int,
    /// A decimal number (#199): a whole number is taken too.
    Float,
    Bool,
    Choice,
    Multichoice,
    List,
    Table,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// Rendered, after `[variables]`: the answers are refused when it gives `true`.
    pub when: String,
    /// Rendered: what to tell the user.
    pub error: String,
    /// Where it is written, for the messages.
    #[serde(skip)]
    pub at: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateFileRule {
    pub strategy: Option<Strategy>,
    /// deep-merge: how the later layers' lists join.
    pub lists: Option<crate::deep_merge::Lists>,
    /// Rendered: the file is rendered only when it gives `true`.
    pub when: Option<String>,
    /// `X in Y`: the file is rendered once per item of the list `Y`.
    #[serde(rename = "for")]
    pub each: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    /// A release, `X.Y.Z` (`v` optional): run by the sync that moves a layer from below it to
    /// it or later.
    pub version: String,
    /// Rendered with the answers, run before the files are written.
    #[serde(default)]
    pub before: Vec<String>,
    /// Rendered with the answers, run after the files are written.
    #[serde(default)]
    pub after: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    /// Rendered with the answers.
    pub command: String,
    /// Rendered: the hook runs only when it gives `true`.
    pub when: Option<String>,
    #[serde(default)]
    pub on: HookOn,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HookOn {
    /// After each sync that wrote a file of the layer, the first one included.
    #[default]
    Sync,
    /// After the layer's first sync only.
    Generate,
}

impl Migration {
    pub fn semver(&self) -> Option<semver::Version> {
        crate::resolve::release(&self.version)
    }
}

/// Files in memory, keyed by their path relative to the root (`/` separated).
pub type Tree = BTreeMap<String, FileEntry>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub content: Vec<u8>,
    pub executable: bool,
    /// Path of the file in the template's `template/`, stable across renames.
    pub source: String,
}

/// A source path's key in `[files]`.
fn key(source: &str) -> &str {
    source.strip_suffix(".j2").unwrap_or(source)
}

/// A source path with Jinja in it.
fn is_template(key: &str) -> bool {
    key.contains("{%") || key.contains("{{") && key.contains("}}")
}

/// Whether `glob` can match a path that the source `name` generates, whatever the answers:
/// never a wrong no. A name whose Jinja is only whole `{% if %}x{% endif %}` is known; of
/// another, only what comes before its first tag and after its last one is.
fn can_match(glob: &str, matcher: &GlobMatcher, name: &str) -> bool {
    let whole_if = regex::Regex::new(r"^\{% if [^%]*%\}([^{}]*)\{% endif %\}$").expect("regex");
    let parts: Vec<_> = name.split('/').map(|p| whole_if.replace(p, "$1")).collect();
    let name = parts.join("/");
    let Some(first) = ["{%", "{{", "{#"].iter().filter_map(|t| name.find(t)).min() else {
        return matcher.is_match(&name);
    };
    let last = ["%}", "}}", "#}"]
        .iter()
        .filter_map(|t| name.rfind(t))
        .max();
    // A tag's `-` removes the spaces next to it.
    let start = name[..first].trim_end();
    let end = name[last.map_or(first, |i| i + 2)..].trim_start();
    let special = |c: char| "*?[]{}\\".contains(c);
    let glob_start = &glob[..glob.find(special).unwrap_or(glob.len())];
    let glob_end = &glob[glob.rfind(special).map_or(0, |i| i + 1)..];
    (start.starts_with(glob_start) || glob_start.starts_with(start))
        && (end.ends_with(glob_end) || glob_end.ends_with(end))
}

impl TemplateSpec {
    /// The last rule that sets `field` for a generated file: by its source, or by a glob.
    pub fn rule<T>(
        &self,
        path: &str,
        source: &str,
        field: impl Fn(&TemplateFileRule) -> Option<T>,
    ) -> Option<T> {
        let exact = |k: &String| self.exact.get().is_some_and(|e| e.contains(k));
        let glob = |k: &String| !exact(k) && self.globs.get(k).is_some_and(|g| g.is_match(path));
        let mut rules = self.files.iter().rev();
        rules.find_map(|(k, rule)| (k == key(source) || glob(k)).then(|| field(rule))?)
    }

    /// Each `[files]` key names one of the sources, or is a glob that can match what they
    /// generate: a typo is an error.
    pub fn check_files<'a>(
        &self,
        sources: impl Iterator<Item = &'a String> + Clone,
    ) -> Result<(), Error> {
        let exact = self.exact.get_or_init(|| {
            let keys = sources.clone().map(|s| key(s));
            keys.filter(|k| self.files.contains_key(*k))
                .map(str::to_owned)
                .collect()
        });
        let bad = |k: &str, why: &str| Err(Error::InvalidTemplate(format!("[files.{k:?}] {why}")));
        for (k, rule) in self.files.iter().filter(|(k, _)| !exact.contains(*k)) {
            if is_template(k) {
                return bad(k, "matches no file");
            }
            let glob = Glob::new(k).map_err(|source| Error::Glob {
                glob: k.clone(),
                source,
            })?;
            let glob = glob.compile_matcher();
            if !sources.clone().any(|s| can_match(k, &glob, key(s))) {
                return bad(k, "matches no file");
            }
            if rule.when.is_some() || rule.each.is_some() {
                return bad(
                    k,
                    "is not a file of the template's folder, as written there: `when` and `for` need one",
                );
            }
        }
        Ok(())
    }

    /// Whether one source gives a file per item of a list: a loop in its name, or `for`.
    pub fn is_loop(&self, source: &str) -> bool {
        source.contains("endfor")
            || self
                .files
                .get(key(source))
                .is_some_and(|f| f.each.is_some())
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_with(text, BTreeMap::new())
    }

    /// `template.toml` completed by the files of `PARTS`, by path: in alphabetical order.
    pub fn parse_with(text: &str, parts: BTreeMap<String, String>) -> Result<Self, Error> {
        // Alone and first: a newer template may hold what this tpl3k does not know.
        let raw: toml::Table = toml::from_str(text).unwrap_or_default();
        let min = raw.get("template").and_then(|t| t.get("min_tool_version"));
        if let Some(min) = min.and_then(toml::Value::as_str) {
            let req = semver::VersionReq::parse(&format!(">={min}"))
                .map_err(|e| Error::InvalidTemplate(format!("min_tool_version {min:?}: {e}")))?;
            let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version");
            if !req.matches(&current) {
                return Err(Error::ToolVersion {
                    required: min.to_owned(),
                    current: current.to_string(),
                });
            }
        }
        let mut spec: Self = toml::from_str(text).map_err(|source| Error::TemplateSpec {
            help: unknown_help(&source),
            source,
        })?;
        let from = spec.add_parts(parts)?;
        let file = |table: &str, key: &str| {
            let id = (table.to_owned(), key.to_owned());
            from.get(&id).map_or(TEMPLATE, String::as_str)
        };
        let question = |name: &str, why: &dyn std::fmt::Display| {
            let file = file("questions", name);
            Error::InvalidTemplate(format!("question {name:?} of {file}: {why}"))
        };
        // A source path may not be a valid glob, as `[id`: `check_files` tells.
        let globs = spec.files.keys().filter(|k| !is_template(k));
        spec.globs = globs
            .filter_map(|k| Some((k.clone(), Glob::new(k).ok()?.compile_matcher())))
            .collect();
        let folder = &spec.template.folder;
        crate::render::check_path(folder).map_err(|_| {
            Error::InvalidTemplate(format!(
                "`folder` {folder:?} is not a path inside the template, as \"template\""
            ))
        })?;
        for (name, q) in &mut spec.questions {
            q.prepare().map_err(|e| question(name, &e))?;
        }
        for (name, q) in &spec.questions {
            if let Some(why) = q.mistake(false) {
                return Err(question(name, &why));
            }
            if let Some(default) = &q.default {
                crate::resolve::check(name, q, default)
                    .map_err(|e| question(name, &format!("its default: {e}")))?;
            }
        }
        for (i, m) in spec.migrations.iter().enumerate() {
            let bad = |why: &dyn std::fmt::Display| {
                Error::InvalidTemplate(format!("migrations[{i}] (version {:?}): {why}", m.version))
            };
            if m.semver().is_none() {
                return Err(bad(&"`version` is not X.Y.Z"));
            }
            for command in m.before.iter().chain(&m.after) {
                crate::render::check_syntax(command).map_err(|e| bad(&e))?;
            }
        }
        let info = &spec.template;
        for (name, text) in [
            ("message_after_generate", &info.message_after_generate),
            ("message_after_upgrade", &info.message_after_upgrade),
        ] {
            if let Some(text) = text {
                crate::render::check_syntax(text)
                    .map_err(|e| Error::InvalidTemplate(format!("[template] {name}: {e}")))?;
            }
        }
        for (i, hook) in spec.hooks.iter().enumerate() {
            let bad = |e: minijinja::Error| Error::InvalidTemplate(format!("hooks[{i}]: {e}"));
            crate::render::check_syntax(&hook.command).map_err(bad)?;
            if let Some(when) = &hook.when {
                crate::render::check_syntax(when).map_err(bad)?;
            }
        }
        if let Some(why) = spec.screen.as_ref().and_then(ScreenSpec::mistake) {
            let file = file("screen", "");
            return Err(Error::InvalidTemplate(format!("[screen] of {file}: {why}")));
        }
        if let Some(check) = spec.checks.iter().find(|c| c.error.trim().is_empty()) {
            let at = &check.at;
            return Err(Error::InvalidTemplate(format!("{at} has an empty `error`")));
        }
        if spec.questions.contains_key("layers") || spec.variables.contains_key("layers") {
            return Err(Error::InvalidTemplate(
                "\"layers\" is reserved for the earlier layers' exports".to_owned(),
            ));
        }
        if let Some(name) = spec
            .variables
            .keys()
            .find(|k| spec.questions.contains_key(*k))
        {
            return Err(Error::InvalidTemplate(format!(
                "{name:?} is both a question, in {}, and a variable, in {}",
                file("questions", name),
                file("variables", name)
            )));
        }
        Ok(spec)
    }

    /// Returns the file of each entry that is not in `template.toml`, by table and key.
    fn add_parts(
        &mut self,
        parts: BTreeMap<String, String>,
    ) -> Result<BTreeMap<(String, String), String>, Error> {
        /// Moves the entries of a part's table, each declared in one file only.
        fn add<T>(
            table: &str,
            all: &mut IndexMap<String, T>,
            new: IndexMap<String, T>,
            path: &str,
            from: &mut BTreeMap<(String, String), String>,
        ) -> Result<(), Error> {
            for (key, value) in new {
                let id = (table.to_owned(), key);
                if all.contains_key(&id.1) {
                    let first = from.get(&id).map_or(TEMPLATE, String::as_str);
                    let key = toml_edit::Key::new(&id.1);
                    return Err(Error::InvalidTemplate(format!(
                        "[{table}] {key} is in both {first} and {path}"
                    )));
                }
                all.insert(id.1.clone(), value);
                from.insert(id, path.to_owned());
            }
            Ok(())
        }
        let name_checks = |checks: &mut Vec<Check>, path: &str| {
            for (i, check) in checks.iter_mut().enumerate() {
                check.at = format!("checks[{i}] of {path}");
            }
        };
        name_checks(&mut self.checks, TEMPLATE);
        let mut from = BTreeMap::new();
        for (path, text) in parts {
            let mut part: Part = toml::from_str(&text).map_err(|source| Error::TemplatePart {
                path: path.clone(),
                help: if source.message().starts_with("unknown field `template`") {
                    Some("[template] goes in .tpl3k/template.toml".to_owned())
                } else {
                    unknown_help(&source)
                },
                source: Box::new(source),
            })?;
            let from = &mut from;
            add(
                "questions",
                &mut self.questions,
                part.questions,
                &path,
                from,
            )?;
            add(
                "variables",
                &mut self.variables,
                part.variables,
                &path,
                from,
            )?;
            add("exports", &mut self.exports, part.exports, &path, from)?;
            add("files", &mut self.files, part.files, &path, from)?;
            name_checks(&mut part.checks, &path);
            self.checks.append(&mut part.checks);
            self.migrations.append(&mut part.migrations);
            self.hooks.append(&mut part.hooks);
            if let Some(screen) = part.screen {
                let id = ("screen".to_owned(), String::new());
                if self.screen.replace(screen).is_some() {
                    let first = from.get(&id).map_or(TEMPLATE, String::as_str);
                    return Err(Error::InvalidTemplate(format!(
                        "[screen] is in both {first} and {path}"
                    )));
                }
                from.insert(id, path);
            }
        }
        Ok(from)
    }
}

/// A name this tpl3k does not know: it cannot tell a typo from a newer feature.
fn unknown_help(error: &toml::de::Error) -> Option<String> {
    crate::error::renamed(error).or_else(|| {
        error.message().starts_with("unknown ").then(|| {
            concat!(
                "a typo, or the template needs a newer tpl3k: this is ",
                env!("CARGO_PKG_VERSION")
            )
            .to_owned()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_checked_before_the_rest() {
        let newer = "[template]\nname = \"t\"\nmin_tool_version = \"99.0\"\nnew = 1\n[future]\n";
        assert!(matches!(
            TemplateSpec::parse(newer),
            Err(Error::ToolVersion { .. })
        ));
    }

    #[test]
    fn an_unknown_name_may_be_a_newer_feature() {
        let help = |text: &str, part: &str| {
            let parts = [(format!("{PARTS}/a.toml"), part.to_owned())];
            let text = format!("[template]\nname = \"t\"\n{text}");
            match TemplateSpec::parse_with(&text, parts.into()) {
                Err(Error::TemplateSpec { help, .. } | Error::TemplatePart { help, .. }) => help,
                other => panic!("{other:?}"),
            }
        };
        assert!(help("[future]\n", "").unwrap().contains("newer tpl3k"));
        assert!(help("[questions.x]\ntype = \"future\"\n", "").is_some());
        assert!(help("", "[future]\n").is_some());
        let moved = help("", "[template]\nname = \"t\"\n").unwrap();
        assert!(moved.contains("template.toml"));
        let renamed = help("[computed]\nx = \"1\"\n", "").unwrap();
        assert_eq!(renamed, "[computed] is now [variables]: rename it");
        assert_eq!(help("", "[computed]\n"), Some(renamed));
        let key = help("[questions.x]\ntype = \"string\"\ncomputed = 1\n", "").unwrap();
        assert!(key.contains("newer tpl3k"));
        assert!(help("[questions.x]\ntype = 1\n", "").is_none());
        assert!(help("not toml", "").is_none());
    }

    #[test]
    fn parts_complete_the_template() {
        let parse = |parts: &[(&str, &str)]| {
            let main = "[template]\nname = \"t\"\n[questions.ci]\ntype = \"string\"\n\
                        [variables]\nz = \"1\"\n[files.\"*\"]\nstrategy = \"merge\"\n\
                        [[checks]]\nwhen = \"a\"\nerror = \"a\"\n";
            let parts = parts
                .iter()
                .map(|(p, t)| (format!("{PARTS}/{p}"), t.to_string()));
            TemplateSpec::parse_with(main, parts.collect())
        };
        let part = |q: &str| {
            format!(
                "[questions.{q}]\ntype = \"string\"\n[variables]\nc{q} = \"1\"\n[exports]\ne{q} = \"1\"\n\
                 [files.{q}]\nstrategy = \"overwrite\"\n[[checks]]\nwhen = \"a\"\nerror = \"{q}\"\n"
            )
        };
        // In alphabetical order, after template.toml.
        let spec = parse(&[("b.toml", &part("a")), ("a.toml", &part("b"))]).unwrap();
        assert!(spec.questions.keys().eq(["ci", "b", "a"]));
        assert!(spec.variables.keys().eq(["z", "cb", "ca"]));
        assert!(spec.exports.keys().eq(["eb", "ea"]));
        assert!(spec.files.keys().eq(["*", "b", "a"]));
        assert_eq!(
            spec.rule("a", "a", |r| r.strategy),
            Some(Strategy::Overwrite)
        );
        let at: Vec<_> = spec.checks.iter().map(|c| c.at.as_str()).collect();
        assert_eq!(at[0], "checks[0] of .tpl3k/template.toml");
        assert_eq!(at[1], "checks[0] of .tpl3k/template.d/a.toml");

        let err = |parts: &[(&str, &str)]| parse(parts).unwrap_err().to_string();
        assert_eq!(
            err(&[("a.toml", "[questions.ci]\ntype = \"int\"\n")]),
            "invalid template: [questions] ci is in both .tpl3k/template.toml and .tpl3k/template.d/a.toml"
        );
        assert!(
            err(&[
                ("a.toml", &part("a")),
                ("b.toml", "[files.a]\nwhen = \"true\"\n")
            ])
            .ends_with(
                "[files] a is in both .tpl3k/template.d/a.toml and .tpl3k/template.d/b.toml"
            )
        );
        let screen = "[screen]\ntitle = \"ACME\"\n";
        let spec = parse(&[("a.toml", screen)]).unwrap();
        assert_eq!(spec.screen.unwrap().title.as_deref(), Some("ACME"));
        assert!(err(&[("a.toml", screen), ("b.toml", screen)]).ends_with(
            "[screen] is in both .tpl3k/template.d/a.toml and .tpl3k/template.d/b.toml"
        ));
        let e = err(&[("a.toml", "[screen]\ntitle = \"\"\n")]);
        assert!(
            e.contains("[screen] of .tpl3k/template.d/a.toml: `title` is"),
            "{e}"
        );
        for bad in ["[template]\nname = \"x\"\n", "x"] {
            let e = err(&[("a.toml", bad)]);
            assert_eq!(e, "invalid .tpl3k/template.d/a.toml");
        }

        assert_eq!(
            err(&[("a.toml", "[variables]\nci = \"1\"\n")]),
            "invalid template: \"ci\" is both a question, in .tpl3k/template.toml, and a variable, \
             in .tpl3k/template.d/a.toml"
        );
        let e = err(&[("a.toml", "[questions.x]\ntype = \"choice\"\n")]);
        assert_eq!(
            e,
            "invalid template: question \"x\" of .tpl3k/template.d/a.toml: no choices"
        );

        assert!(is_part(".tpl3k/template.d/a.toml"));
        for other in ["README.md", "x/a.toml"] {
            assert!(!is_part(&format!("{PARTS}/{other}")));
        }
    }

    #[test]
    fn folder_stays_inside_the_template() {
        let parse = |line: &str| TemplateSpec::parse(&format!("[template]\nname = \"t\"\n{line}"));
        assert_eq!(parse("").unwrap().template.folder, "template");
        let other = parse("folder = \"src/skeleton\"").unwrap();
        assert_eq!(other.template.folder, "src/skeleton");
        for bad in ["", ".", "..", "../x", "/x", "x/", ".tpl3k", "C:/x"] {
            let err = parse(&format!("folder = \"{bad}\"")).unwrap_err();
            assert!(matches!(err, Error::InvalidTemplate(_)), "{bad}: {err}");
        }
    }

    #[test]
    fn labels_name_choices_in_the_prompt() {
        let spec = |choices: &str| {
            TemplateSpec::parse(&format!(
                "[template]\nname = \"t\"\n[questions.ci]\ntype = \"choice\"\nchoices = {choices}\n"
            ))
        };
        let ok = spec(
            r#"[{ value = "gitlab", label = "GitLab CI (recommended)" }, "none", { value = 3.10, label = "three" }, 4]"#,
        )
        .unwrap();
        let q = &ok.questions["ci"];
        // The values, as a plain list; the labels beside them.
        assert_eq!(
            q.choices,
            [
                toml::Value::from("gitlab"),
                "none".into(),
                3.1.into(),
                4.into()
            ]
        );
        let shown: Vec<_> = (0..q.choices.len()).map(|i| q.label(i)).collect();
        assert_eq!(shown, ["GitLab CI (recommended)", "none", "three", "4"]);
        for bad in [
            r#"[{ value = "a" }]"#,
            r#"[{ label = "A" }]"#,
            r#"[{ value = "a", label = "A", other = 1 }]"#,
            r#"[{ value = { x = 1 }, label = "A" }]"#,
            r#"[{ value = "a", label = " " }]"#,
        ] {
            let err = spec(bad).unwrap_err().to_string();
            assert!(
                err.contains("{ value = ..., label = \"...\" }"),
                "{bad}: {err}"
            );
        }
        let err = spec(r#"[{ value = "a", label = "b" }, "b"]"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("two choices are shown the same"), "{err}");
        // Without labels, as before: two alike are picked by index.
        spec(r#"[1, "1"]"#).unwrap();
    }

    #[test]
    fn placeholder_and_multiline_only_on_a_string() {
        let spec = |kind: &str| {
            TemplateSpec::parse(&format!(
                "[template]\nname = \"t\"\n[questions.x]\ntype = \"{kind}\"\n\
                 placeholder = \"e.g. me\"\nmultiline = true\n"
            ))
        };
        let err = spec("int").unwrap_err().to_string();
        assert!(
            err.contains("placeholder and multiline are for a string"),
            "{err}"
        );
        let err = spec("string").unwrap_err().to_string();
        assert!(err.contains("placeholder or multiline, not both"), "{err}");
        let one = |option: &str| {
            let text =
                format!("[template]\nname = \"t\"\n[questions.x]\ntype = \"string\"\n{option}\n");
            TemplateSpec::parse(&text)
                .unwrap()
                .questions
                .shift_remove("x")
                .unwrap()
        };
        assert_eq!(
            one("placeholder = \"e.g. me\"").placeholder.as_deref(),
            Some("e.g. me")
        );
        assert!(one("multiline = true").multiline);
    }
}
