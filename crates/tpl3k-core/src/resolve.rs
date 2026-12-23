//! Answers: their precedence and their validation. Versions: which Git revision a layer
//! asks for.

use crate::Error;
use crate::model::{Layer, LockLayer, Question, QuestionType, TemplateSpec};

/// What a Git layer asks for. The lock's `resolved_version` keeps the tag, the branch or the
/// rev it resolved.
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted<'a> {
    /// A tag name or a semver range; `None`: the highest version tag, else the default branch.
    Tag(Option<&'a str>),
    Branch(&'a str),
    Rev(&'a str),
}

pub fn wanted(layer: &Layer) -> Result<Wanted<'_>, Error> {
    match (&layer.version, &layer.branch, &layer.rev) {
        (v, None, None) => Ok(Wanted::Tag(v.as_deref())),
        (None, Some(b), None) => Ok(Wanted::Branch(b)),
        (None, None, Some(r)) => Ok(Wanted::Rev(r)),
        _ => Err(version_error(
            &layer.src,
            "version, branch and rev exclude each other",
        )),
    }
}

/// The tag `constraint` picks among `tags`: the tag of that name (`v` prefix optional), else
/// the highest `[v]X.Y.Z` tag in the semver range. `None` constraint: the highest release.
/// `Ok(None)`: no constraint and no version tag.
pub fn pick_tag<'a>(
    src: &str,
    constraint: Option<&'a str>,
    tags: &'a [String],
) -> Result<Option<String>, Error> {
    let bare = |s: &'a str| s.strip_prefix('v').unwrap_or(s);
    if let Some(c) = constraint
        && let Some(tag) = tags.iter().find(|t| *t == c || bare(t) == bare(c))
    {
        return Ok(Some(tag.clone()));
    }
    let req = match constraint {
        // A bare version is that version only, not `^X.Y.Z` as semver reads it.
        Some(c) if semver::Version::parse(bare(c)).is_ok() => {
            semver::VersionReq::parse(&format!("={}", bare(c))).expect("a version")
        }
        Some(c) => semver::VersionReq::parse(c).map_err(|e| {
            version_error(src, &format!("{c:?} is no tag and no semver range: {e}"))
        })?,
        None => semver::VersionReq::STAR,
    };
    let best = tags
        .iter()
        .filter_map(|t| Some((semver::Version::parse(bare(t)).ok()?, t)))
        .filter(|(v, _)| req.matches(v))
        .max();
    match (best, constraint) {
        (Some((_, tag)), _) => Ok(Some(tag.clone())),
        (None, None) => Ok(None),
        (None, Some(c)) => Err(version_error(src, &format!("no tag matches {c:?}"))),
    }
}

/// Whether the locked revision still answers what the layer asks: then sync keeps it, and
/// only `upgrade` moves it.
pub fn still_locked(layer: &Layer, locked: &LockLayer) -> bool {
    if locked.commit.is_none() || !layer.is_locked_as(locked) {
        return false;
    }
    let tag = locked.resolved_version.as_deref();
    match wanted(layer) {
        // The default branch, or a release tag: not what a branch or rev resolved to.
        Ok(Wanted::Tag(None)) => {
            tag.is_none_or(|t| semver::Version::parse(t.strip_prefix('v').unwrap_or(t)).is_ok())
        }
        Ok(Wanted::Tag(Some(c))) => tag.is_some_and(|t| {
            let t = [t.to_owned()];
            pick_tag(&layer.src, Some(c), &t).is_ok_and(|picked| picked.is_some())
        }),
        Ok(Wanted::Branch(b)) => tag == Some(b),
        Ok(Wanted::Rev(r)) => tag == Some(r),
        Err(_) => false,
    }
}

/// The `version` that `upgrade --latest` writes for `tag`: that version only if the old
/// `version` was one, else a caret range from it.
pub fn bump(constraint: Option<&str>, tag: &str) -> String {
    let bare = |s: &str| s.strip_prefix('v').unwrap_or(s).to_owned();
    let exact = constraint.is_some_and(|c| semver::Version::parse(&bare(c)).is_ok());
    // `=` and `~` are kept; anything else becomes a caret range.
    let op = constraint.and_then(|c| ["=", "~"].into_iter().find(|op| c.starts_with(op)));
    match (exact, op) {
        (true, _) => bare(tag),
        (false, Some(op)) => format!("{op}{}", bare(tag)),
        (false, None) => format!("^{}", bare(tag)),
    }
}

/// `^X.Y.Z` for a release tag, what `init` writes; none for any other tag.
pub fn pin_major(tag: &str) -> Option<String> {
    let version = semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    version.pre.is_empty().then(|| format!("^{version}"))
}

/// A tag's version, `[v]X.Y.Z`.
pub fn release(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// The higher of two tags by version (one may be a pre-release only a range can pick).
pub fn highest(a: Option<String>, b: Option<String>) -> Option<String> {
    let version = |t: &Option<String>| {
        let t = t.as_deref()?;
        semver::Version::parse(t.strip_prefix('v').unwrap_or(t)).ok()
    };
    if version(&a) >= version(&b) { a } else { b }
}

fn version_error(src: &str, reason: &str) -> Error {
    Error::LayerVersion {
        src: src.to_owned(),
        reason: reason.to_owned(),
    }
}

/// The answer of each question: the layer's answers, then the project's `[shared]`, then the
/// template's default, then `ask` (the CLI's prompt; `None` when it cannot ask). With
/// `ask_defaults` (a layer's first generation), a question with a default is asked too, its
/// default filled in, and takes it when `ask` cannot. A question whose `when` gives `false`
/// takes its default, or is left out: its answers are ignored.
pub fn resolve_answers(
    spec: &TemplateSpec,
    answers: &toml::Table,
    shared: &toml::Table,
    ask_defaults: bool,
    mut ask: impl FnMut(&str, &Question) -> Option<toml::Value>,
) -> Result<toml::Table, Error> {
    let mut resolved = toml::Table::new();
    for (name, q) in &spec.questions {
        if let Some(when) = &q.when
            && !crate::render::condition(when, &resolved, &format!("questions.{name}"))?
        {
            // The default was checked when the template loaded.
            if let Some(default) = &q.default {
                resolved.insert(name.clone(), normalize(q, default.clone()));
            }
            continue;
        }
        let value = match (answers.get(name).or_else(|| shared.get(name)), &q.default) {
            (Some(v), _) => v.clone(),
            // Never stored, so unknown at each sync: its default would replace what it rendered.
            (None, _) if q.secret => {
                ask(name, q).ok_or_else(|| Error::MissingSecret(name.clone()))?
            }
            (None, Some(default)) if !ask_defaults => default.clone(),
            (None, default) => ask(name, q)
                .or_else(|| default.clone())
                .ok_or_else(|| Error::MissingAnswer(name.clone()))?,
        };
        let value = normalize(q, value);
        check(name, q, &value)?;
        resolved.insert(name.clone(), value);
    }
    Ok(resolved)
}

/// An answer as its question takes it: a `float`'s whole number, or its number as text (an
/// `--answer` keeps `0.5` as written), is a float.
pub fn normalize(q: &Question, value: toml::Value) -> toml::Value {
    match (q.kind, &value) {
        // ponytail: a whole number past 2^53 loses its last digits; no template asks for one.
        #[allow(clippy::cast_precision_loss)]
        (QuestionType::Float, toml::Value::Integer(n)) => toml::Value::Float(*n as f64),
        // A table's fields, a list's items' (#232).
        (QuestionType::Table, toml::Value::Table(t)) if !q.fields.is_empty() => {
            toml::Value::Table(fields(q, t))
        }
        (QuestionType::List, toml::Value::Array(items)) if !q.fields.is_empty() => {
            let item = |v: &toml::Value| match v {
                toml::Value::Table(t) => toml::Value::Table(fields(q, t)),
                v => v.clone(),
            };
            toml::Value::Array(items.iter().map(item).collect())
        }
        // Read as TOML reads a number: `1_000.5` too.
        (QuestionType::Float, toml::Value::String(s)) => {
            let number = toml::from_str::<toml::Table>(&format!("v = {s}"));
            match number.ok().and_then(|mut t| t.remove("v")) {
                Some(n @ (toml::Value::Float(_) | toml::Value::Integer(_))) => normalize(q, n),
                _ => value,
            }
        }
        _ => value,
    }
}

/// A table's values, each as its field takes it, in the fields' order; a field's default
/// fills a gap. A key of no field stays: `check` refuses it.
fn fields(q: &Question, table: &toml::Table) -> toml::Table {
    let known = q.fields.iter().filter_map(|(key, field)| {
        let value = table.get(key).or(field.default.as_ref())?;
        Some((key.clone(), normalize(field, value.clone())))
    });
    let unknown = table.iter().filter(|(k, _)| !q.fields.contains_key(*k));
    known
        .chain(unknown.map(|(k, v)| (k.clone(), v.clone())))
        .collect()
}

/// A table of `q`'s fields: each known, each answered, each checked as a question is.
fn check_fields(name: &str, q: &Question, table: &toml::Table) -> Result<(), Error> {
    let invalid = |reason: String| Error::InvalidAnswer {
        name: name.to_owned(),
        reason,
    };
    if let Some(key) = table.keys().find(|k| !q.fields.contains_key(*k)) {
        return Err(invalid(format!("{key:?} is not one of its fields")));
    }
    for (key, field) in &q.fields {
        let value = table
            .get(key)
            .ok_or_else(|| invalid(format!("its field {key:?} has no answer")))?;
        check(&format!("{name}.{key}"), field, value)?;
    }
    Ok(())
}

pub fn check(name: &str, q: &Question, value: &toml::Value) -> Result<(), Error> {
    let invalid = |reason: String| {
        Err(Error::InvalidAnswer {
            name: name.to_owned(),
            reason,
        })
    };
    let ok = match q.kind {
        QuestionType::String => value.is_str(),
        QuestionType::Int => value.is_integer(),
        // No `nan` nor `inf`: TOML has them, no template wants them.
        QuestionType::Float => value.as_float().is_some_and(f64::is_finite),
        QuestionType::Bool => value.is_bool(),
        QuestionType::Choice => q.choices.contains(value),
        QuestionType::Multichoice => value
            .as_array()
            .is_some_and(|a| a.iter().all(|v| q.choices.contains(v))),
        QuestionType::List => value.is_array(),
        QuestionType::Table => value.is_table(),
    };
    if !ok {
        return invalid(format!("{value} is not a valid {:?}", q.kind));
    }
    match value {
        toml::Value::Table(t) if !q.fields.is_empty() => check_fields(name, q, t)?,
        toml::Value::Array(items) if !q.fields.is_empty() => {
            for (i, item) in items.iter().enumerate() {
                let at = format!("{name}[{i}]");
                match item {
                    toml::Value::Table(t) => check_fields(&at, q, t)?,
                    v => return invalid(format!("{at}: {v} is not a table")),
                }
            }
        }
        _ => {}
    }
    if let (Some(re), Some(s)) = (&q.validate, value.as_str()) {
        // Checked by TemplateSpec::parse.
        if !regex::Regex::new(re).expect("valid regex").is_match(s) {
            // A secret's text is never shown, in a CI's log neither.
            let s = if q.secret {
                "the secret".into()
            } else {
                format!("{s:?}")
            };
            return invalid(format!("{s} does not match {re}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"
[template]
name = "t"

[questions.name]
type = "string"
validate = "^[a-z][a-z0-9-]+$"

[questions.version]
type = "choice"
choices = ["3.11", "3.12"]
default = "3.12"

[questions.tags]
type = "multichoice"
choices = ["a", "b"]
default = ["a"]
"#;

    fn table(s: &str) -> toml::Table {
        toml::from_str(s).unwrap()
    }

    #[test]
    fn a_first_generation_asks_the_defaults_too() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let mut seen = Vec::new();
        let asked = |name: &str, _: &Question| {
            seen.push(name.to_owned());
            (name != "tags").then(|| toml::Value::from(if name == "name" { "me" } else { "3.11" }))
        };
        let r = resolve_answers(&spec, &table(""), &table(""), true, asked).unwrap();
        assert_eq!(seen, ["name", "version", "tags"]);
        assert_eq!(r["version"].as_str(), Some("3.11"));
        // Esc, or no terminal: the default.
        assert_eq!(r["tags"], toml::Value::Array(vec!["a".into()]));
        // An answer given is not asked again.
        let r = resolve_answers(
            &spec,
            &table("version = \"3.12\""),
            &table(""),
            true,
            |n, _| {
                assert_ne!(n, "version");
                Some("x".into())
            },
        );
        assert!(r.is_err(), "x is not a choice of tags");
    }

    #[test]
    fn precedence_answers_shared_default_ask() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let asked = |_: &str, _: &Question| Some(toml::Value::from("asked"));
        let r = resolve_answers(&spec, &table(""), &table(""), false, asked).unwrap();
        assert_eq!(r["name"].as_str(), Some("asked"));
        assert_eq!(r["version"].as_str(), Some("3.12"));
        let shared = table("name = \"from-shared\"\nversion = \"3.11\"");
        let r = resolve_answers(&spec, &table(""), &shared, false, |_, _| None).unwrap();
        assert_eq!(r["name"].as_str(), Some("from-shared"));
        assert_eq!(r["version"].as_str(), Some("3.11"));
        let r = resolve_answers(&spec, &table("name = \"layer\""), &shared, false, |_, _| {
            None
        })
        .unwrap();
        assert_eq!(r["name"].as_str(), Some("layer"));
        // Questions come back in declaration order.
        assert_eq!(r.keys().collect::<Vec<_>>(), ["name", "version", "tags"]);
    }

    #[test]
    fn a_question_only_when() {
        let spec = TemplateSpec::parse(
            "[template]\nname = \"t\"\n[questions.docker]\ntype = \"bool\"\n\
             [questions.registry]\ntype = \"string\"\nwhen = \"{{ docker }}\"\n\
             [questions.tag]\ntype = \"string\"\nwhen = \"{{ docker }}\"\ndefault = \"latest\"\n",
        )
        .unwrap();
        let asked = |name: &str, _: &Question| Some(toml::Value::from(name));
        let given = table("docker = false\nregistry = \"r\"\ntag = \"t\"");
        let r = resolve_answers(&spec, &given, &table("registry = \"v\""), false, asked).unwrap();
        // Hidden: no answer used, the default or nothing.
        assert_eq!(r, table("docker = false\ntag = \"latest\""));
        let r = resolve_answers(&spec, &table("docker = true"), &table(""), false, asked).unwrap();
        assert_eq!(r["registry"].as_str(), Some("registry"));
        assert_eq!(r["tag"].as_str(), Some("latest"));

        let typo =
            "[template]\nname = \"t\"\n[questions.x]\ntype = \"bool\"\nwhen = \"{{ x == }}\"\n";
        assert!(
            matches!(TemplateSpec::parse(typo), Err(Error::InvalidTemplate(m)) if m.contains("\"x\""))
        );
        let text = "[template]\nname = \"t\"\n[questions.x]\ntype = \"bool\"\nwhen = \"{{ 1 }}\"\n";
        let r = resolve_answers(
            &TemplateSpec::parse(text).unwrap(),
            &table(""),
            &table(""),
            false,
            asked,
        );
        assert!(matches!(r, Err(Error::InvalidTemplate(m)) if m.contains("questions.x")));
    }

    #[test]
    fn missing_or_invalid_answers() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let none = |_: &str, _: &Question| None;
        assert!(matches!(
            resolve_answers(&spec, &table(""), &table(""), false, none),
            Err(Error::MissingAnswer(n)) if n == "name"
        ));
        for bad in [
            "name = \"Bad Name\"",
            "name = 3",
            "name = \"ok\"\nversion = \"2.7\"",
            "name = \"ok\"\ntags = [\"c\"]",
        ] {
            let r = resolve_answers(&spec, &table(bad), &table(""), false, none);
            assert!(matches!(r, Err(Error::InvalidAnswer { .. })), "{bad}");
        }
    }

    #[test]
    fn a_float_takes_a_whole_number_and_its_text() {
        let spec = "[template]\nname = \"t\"\n[questions.ratio]\ntype = \"float\"\ndefault = 1\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let none = |_: &str, _: &Question| None;
        let ratio = |answers: &str| {
            resolve_answers(&spec, &table(answers), &table(""), false, none)
                .map(|r| r["ratio"].clone())
        };
        assert_eq!(ratio("").unwrap(), toml::Value::Float(1.0));
        assert_eq!(ratio("ratio = 0.5").unwrap(), toml::Value::Float(0.5));
        assert_eq!(ratio("ratio = 2").unwrap(), toml::Value::Float(2.0));
        // The default is a float once the template loads: compared alike to a typed `1`.
        assert_eq!(
            spec.questions["ratio"].default,
            Some(toml::Value::Float(1.0))
        );
        // An `--answer` keeps `0.25` (or TOML's `1_000.5`) as written.
        assert_eq!(
            ratio("ratio = \"1_000.5\"").unwrap(),
            toml::Value::Float(1000.5)
        );
        assert_eq!(ratio("ratio = \"0.25\"").unwrap(), toml::Value::Float(0.25));
        for bad in [
            "ratio = nan",
            "ratio = inf",
            "ratio = \"half\"",
            "ratio = true",
        ] {
            assert!(
                matches!(ratio(bad), Err(Error::InvalidAnswer { .. })),
                "{bad}"
            );
        }
        let bad = "[template]\nname = \"t\"\n[questions.r]\ntype = \"float\"\ndefault = \"x\"\n";
        assert!(TemplateSpec::parse(bad).is_err());
    }

    const FIELDS: &str = r#"
[template]
name = "t"
[questions.db]
type = "table"
[questions.db.fields.host]
type = "string"
default = "localhost"
[questions.db.fields.port]
type = "int"
default = 5432
[questions.services]
type = "list"
default = []
[questions.services.fields.name]
type = "string"
validate = "^[a-z]+$"
[questions.services.fields.ratio]
type = "float"
default = 1
"#;

    #[test]
    fn a_table_s_fields_and_a_list_of_tables() {
        let spec = TemplateSpec::parse(FIELDS).unwrap();
        // A table takes its fields' defaults as its own.
        let db: toml::Table = "host = \"localhost\"\nport = 5432".parse().unwrap();
        assert_eq!(spec.questions["db"].default, Some(toml::Value::Table(db)));
        let none = |_: &str, _: &Question| None;
        let resolve =
            |answers: &str| resolve_answers(&spec, &table(answers), &table(""), false, none);
        // A field's default fills its gap; a float's whole number is a float.
        let r = resolve("db = { port = 1 }\nservices = [{ name = \"web\" }]").unwrap();
        assert_eq!(r["db"]["host"].as_str(), Some("localhost"));
        assert_eq!(r["services"][0]["ratio"], toml::Value::Float(1.0));
        for bad in [
            "db = { user = \"x\" }",
            "db = { port = \"x\" }",
            "services = [\"web\"]",
            "services = [{ name = \"Web\" }]",
            "services = [{ ratio = 2 }]",
        ] {
            assert!(
                matches!(resolve(bad), Err(Error::InvalidAnswer { .. })),
                "{bad}"
            );
        }
        let question = "[template]\nname = \"t\"\n[questions.x]\n";
        for bad in [
            "type = \"string\"\n[questions.x.fields.a]\ntype = \"int\"\n",
            "type = \"table\"\n[questions.x.fields.a]\ntype = \"table\"\n",
            "type = \"table\"\n[questions.x.fields.a]\ntype = \"int\"\nwhen = \"true\"\n",
            "type = \"table\"\ndefault = {}\n[questions.x.fields.a]\ntype = \"int\"\n",
            "type = \"table\"\n[questions.x.fields.a]\ntype = \"int\"\ndefault = \"x\"\n",
            "type = \"int\"\nsecret = true\ndefault = 1\n",
            "type = \"string\"\nsecret = true\nmultiline = true\ndefault = \"\"\n",
            "type = \"table\"\n[questions.x.fields.a]\ntype = \"string\"\nsecret = true\ndefault = \"\"\n",
        ] {
            let r = TemplateSpec::parse(&format!("{question}{bad}"));
            assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{bad}");
        }
    }

    #[test]
    fn rejects_bad_specs() {
        let no_choices = "[template]\nname = \"t\"\n[questions.x]\ntype = \"choice\"\n";
        assert!(matches!(
            TemplateSpec::parse(no_choices),
            Err(Error::InvalidTemplate(_))
        ));
        let bad_re =
            "[template]\nname = \"t\"\n[questions.x]\ntype = \"string\"\nvalidate = \"(\"\n";
        assert!(matches!(
            TemplateSpec::parse(bad_re),
            Err(Error::InvalidTemplate(_))
        ));
        let too_new = "[template]\nname = \"t\"\nmin_tool_version = \"99.0\"\n";
        assert!(matches!(
            TemplateSpec::parse(too_new),
            Err(Error::ToolVersion { .. })
        ));
        assert!(
            TemplateSpec::parse("[template]\nname = \"t\"\nmin_tool_version = \"0.0\"\n").is_ok()
        );
        let bad_default = "[template]\nname = \"t\"\n[questions.x]\ntype = \"choice\"\nchoices = [\"a\"]\ndefault = \"b\"\n";
        assert!(matches!(
            TemplateSpec::parse(bad_default),
            Err(Error::InvalidTemplate(_))
        ));
        let both =
            "[template]\nname = \"t\"\n[questions.x]\ntype = \"string\"\n[variables]\nx = \"y\"\n";
        assert!(matches!(
            TemplateSpec::parse(both),
            Err(Error::InvalidTemplate(_))
        ));
        let unknown = "[template]\nname = \"t\"\n[migrations]\nx = \"1\"\n";
        assert!(matches!(
            TemplateSpec::parse(unknown),
            Err(Error::TemplateSpec { .. })
        ));
    }

    fn layer(extra: &str) -> Layer {
        let text = format!("[[layers]]\nsrc = \"git+https://h/t.git\"\n{extra}");
        let mut m: crate::model::Manifest = toml::from_str(&text).unwrap();
        m.layers.remove(0)
    }

    #[test]
    fn picks_versions() {
        let tags: Vec<String> = ["v1.0.0", "v1.4.0", "1.5.0-rc.1", "v2.0.0", "nightly"]
            .map(String::from)
            .to_vec();
        let pick = |c| pick_tag("t", c, &tags);
        assert_eq!(pick(None).unwrap().as_deref(), Some("v2.0.0"));
        assert_eq!(pick(Some("^1")).unwrap().as_deref(), Some("v1.4.0"));
        assert_eq!(
            pick(Some("1.0.0")).unwrap().as_deref(),
            Some("v1.0.0"),
            "exact tag first"
        );
        assert_eq!(pick(Some("nightly")).unwrap().as_deref(), Some("nightly"));
        assert!(matches!(pick(Some("^3")), Err(Error::LayerVersion { .. })));
        assert!(matches!(
            pick(Some("weekly")),
            Err(Error::LayerVersion { .. })
        ));
        assert_eq!(pick_tag("t", None, &["main".into()]).unwrap(), None);
        assert!(
            matches!(pick(Some("1.1.0")), Err(Error::LayerVersion { .. })),
            "not ^1.1.0"
        );
        let plain = ["1.0.0".to_owned()];
        assert_eq!(
            pick_tag("t", Some("v1.0.0"), &plain).unwrap().as_deref(),
            Some("1.0.0")
        );

        assert_eq!(wanted(&layer("")).unwrap(), Wanted::Tag(None));
        assert_eq!(
            wanted(&layer("branch = \"main\"")).unwrap(),
            Wanted::Branch("main")
        );
        assert!(wanted(&layer("branch = \"main\"\nrev = \"abc\"")).is_err());
    }

    #[test]
    fn bumps_versions() {
        assert_eq!(bump(Some("^1.2"), "v2.0.0"), "^2.0.0");
        assert_eq!(bump(None, "2.0.0"), "^2.0.0");
        assert_eq!(bump(Some("1.4.0"), "v2.0.0"), "2.0.0");
        assert_eq!(bump(Some("=1.4.0"), "v2.0.0"), "=2.0.0");
        assert_eq!(pin_major("v1.2.0").as_deref(), Some("^1.2.0"));
        assert_eq!(pin_major("v2.0.0-rc.1"), None);
        assert_eq!(pin_major("nightly"), None);
        assert_eq!(bump(Some("~1.4"), "v2.0.0"), "~2.0.0");
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            highest(some("v1.9.0"), some("v2.0.0-rc.1")),
            some("v2.0.0-rc.1")
        );
        assert_eq!(highest(some("v2.0.0"), None), some("v2.0.0"));
    }

    #[test]
    fn keeps_the_locked_revision_while_it_answers() {
        let locked = |tag: Option<&str>| LockLayer {
            name: "t".into(),
            src: "git+https://h/t.git".into(),
            resolved_version: tag.map(String::from),
            commit: Some("9f2c1e7aa".into()),
            path: None,
            answers: toml::Table::new(),
            exports: toml::Table::new(),
        };
        assert!(still_locked(&layer(""), &locked(None)));
        assert!(still_locked(
            &layer("version = \"^1.2\""),
            &locked(Some("v1.4.0"))
        ));
        assert!(!still_locked(
            &layer("version = \"^2\""),
            &locked(Some("v1.4.0"))
        ));
        assert!(still_locked(
            &layer("branch = \"main\""),
            &locked(Some("main"))
        ));
        assert!(!still_locked(
            &layer("branch = \"dev\""),
            &locked(Some("main"))
        ));
        assert!(still_locked(
            &layer("rev = \"9f2c\""),
            &locked(Some("9f2c"))
        ));
        assert!(!still_locked(
            &layer("rev = \"abcd\""),
            &locked(Some("9f2c"))
        ));
        assert!(
            !still_locked(&layer(""), &locked(Some("main"))),
            "branch removed"
        );
        assert!(!still_locked(
            &layer("version = \"1.1.0\""),
            &locked(Some("v1.4.0"))
        ));
        let mut moved = locked(None);
        moved.src = "git+https://h/other.git".into();
        assert!(!still_locked(&layer(""), &moved));
        // Another folder of the same repository.
        assert!(!still_locked(&layer("path = \"python\""), &locked(None)));
        let mut folder = locked(None);
        folder.path = Some("python".into());
        assert!(still_locked(&layer("path = \"python\""), &folder));
    }
}
