//! Rendering: a template's files and answers in, the project's files out, all in memory.
//! Deterministic, so a base can be rendered again from the lock (#8).

use std::collections::BTreeSet;

use minijinja::syntax::SyntaxConfig;
use minijinja::value::{Kwargs, Serde, Value, ValueKind};
use minijinja::{Environment, ErrorKind, UndefinedBehavior};

use crate::Error;
use crate::model::{FileEntry, TemplateSpec, Tree};

/// The answers, the earlier layers' exports and the template's variables.
fn context(
    env: &Environment,
    spec: &TemplateSpec,
    answers: &toml::Table,
    layers: &toml::Table,
) -> Result<toml::Table, Error> {
    let mut ctx = answers.clone();
    ctx.insert("layers".to_owned(), layers.clone().into());
    for (name, value) in &spec.variables {
        let value = eval_value(env, value, &ctx, &format!("variables.{name}"))?;
        ctx.insert(name.clone(), value);
    }
    Ok(ctx)
}

/// Refuses the answers that the template's `[[checks]]` do, with all their errors. Apart from
/// `render`: a base rendered again from the lock is not checked.
pub fn check_answers(
    spec: &TemplateSpec,
    answers: &toml::Table,
    layers: &toml::Table,
) -> Result<(), Error> {
    let env = env_for(spec);
    let ctx = context(&env, spec, answers, layers)?;
    let mut reasons = Vec::new();
    for check in &spec.checks {
        let at = &check.at;
        if is_true(eval(&env, &check.when, &ctx, at)?, at)? {
            // A mistake in the text must not hide the refusal: shown as written.
            let error = render_str(&env, &check.error, &ctx, at);
            let error = error.unwrap_or_else(|_| check.error.clone());
            reasons.push(error.trim().to_owned());
        }
    }
    if reasons.is_empty() {
        return Ok(());
    }
    Err(Error::RefusedAnswers {
        template: spec.template.name.clone(),
        reasons,
    })
}

/// Renders `files` (keyed by source path in `template/`) with the resolved `answers`, and the
/// template's exports. `layers`: the earlier layers' exports, by layer name.
/// Only `.j2` files go through the engine, which drops the suffix; the others are copied as
/// is. Paths are rendered too, then checked: relative, inside the project. A `{% for %}` in a
/// name, or `for` in `[files]`, gives one file per item (#91).
pub fn render(
    spec: &TemplateSpec,
    files: &Tree,
    answers: &toml::Table,
    layers: &toml::Table,
) -> Result<(Tree, toml::Table), Error> {
    let env = env_for(spec);
    let ctx = context(&env, spec, answers, layers)?;
    let mut exports = toml::Table::new();
    for (name, expr) in &spec.exports {
        let value = eval(&env, expr, &ctx, &format!("exports.{name}"))?;
        exports.insert(name.clone(), value);
    }
    spec.check_files(files.keys())?;

    let mut out = Tree::new();
    for (source, entry) in files {
        let jinja = source.strip_suffix(".j2");
        let key = jinja.unwrap_or(source);
        let rule = spec.files.get(key);
        let (segments, loops) = read_loops(key, rule.and_then(|r| r.each.as_deref()))?;
        let mut given = BTreeSet::new();
        for ctx in bind(&env, &loops, &ctx, source)? {
            if let Some(when) = rule.and_then(|r| r.when.as_ref())
                && !is_true(eval(&env, when, &ctx, source)?, key)?
            {
                continue;
            }
            let Some(path) = render_path(&env, &segments, &ctx, source)? else {
                continue;
            };
            let content = match jinja {
                Some(_) => {
                    let text = std::str::from_utf8(&entry.content)
                        .map_err(|_| Error::NotUtf8(source.clone()))?;
                    render_str(&env, text, &ctx, source)?.into_bytes()
                }
                None => entry.content.clone(),
            };
            let new = FileEntry {
                content,
                executable: entry.executable,
                source: source.clone(),
            };
            // macOS and Windows ignore the case: one item would overwrite the other.
            if !given.insert(path.to_lowercase()) {
                return Err(Error::InvalidTemplate(format!(
                    "{source}: two items of its loop give {path} (upper and lower case are the same)"
                )));
            }
            if let Some(old) = out.insert(path.clone(), new) {
                return Err(Error::PathCollision {
                    path,
                    first: old.source,
                    second: source.clone(),
                });
            }
        }
    }
    // A file cannot also be a folder: `a` and `a/b`.
    for (path, entry) in &out {
        let folder = format!("{path}/");
        if let Some((inner, other)) = out.range(folder.clone()..).next()
            && inner.starts_with(&folder)
        {
            return Err(Error::PathCollision {
                path: path.clone(),
                first: entry.source.clone(),
                second: other.source.clone(),
            });
        }
    }
    Ok((out, exports))
}

/// A migration's commands, rendered.
#[derive(Debug, PartialEq, Eq)]
pub struct Steps {
    pub version: String,
    pub before: Vec<String>,
    pub after: Vec<String>,
}

/// The migrations a layer runs from the release `from` to the release `to`: those above `from`
/// and up to `to`, by version, their commands rendered with the answers. None when either is
/// not a release (a local folder, a branch, a commit) or on the first sync.
pub fn migrations(
    spec: &TemplateSpec,
    from: Option<&str>,
    to: Option<&str>,
    answers: &toml::Table,
    layers: &toml::Table,
) -> Result<Vec<Steps>, Error> {
    let release = |t: Option<&str>| t.and_then(crate::resolve::release);
    let (Some(from), Some(to)) = (release(from), release(to)) else {
        return Ok(Vec::new());
    };
    let mut due: Vec<_> = spec
        .migrations
        .iter()
        .filter_map(|m| Some((m.semver()?, m)))
        .filter(|(v, _)| from < *v && *v <= to)
        .collect();
    if due.is_empty() {
        return Ok(Vec::new());
    }
    due.sort_by(|a, b| a.0.cmp(&b.0));
    let env = env_for(spec);
    let ctx = context(&env, spec, answers, layers)?;
    let render_all = |commands: &[String], at: &str| -> Result<Vec<String>, Error> {
        commands
            .iter()
            .map(|c| render_str(&env, c, &ctx, at).map(|c| c.trim().to_owned()))
            // An `{% if %}` that gives nothing: no command.
            .filter(|c| !matches!(c, Ok(c) if c.is_empty()))
            .collect()
    };
    due.into_iter()
        .map(|(_, m)| {
            let at = format!("migrations (version {:?})", m.version);
            Ok(Steps {
                version: m.version.clone(),
                before: render_all(&m.before, &at)?,
                after: render_all(&m.after, &at)?,
            })
        })
        .collect()
}

/// The template's message for this sync, rendered: after its `first` one, or after it was
/// `upgraded` to another revision. None when it has none, or it renders to nothing.
pub fn message(
    spec: &TemplateSpec,
    answers: &toml::Table,
    layers: &toml::Table,
    first: bool,
    upgraded: bool,
) -> Result<Option<String>, Error> {
    let info = &spec.template;
    let (text, at) = match (first, upgraded) {
        (true, _) => (&info.message_after_generate, "message_after_generate"),
        (false, true) => (&info.message_after_upgrade, "message_after_upgrade"),
        (false, false) => return Ok(None),
    };
    let Some(text) = text else {
        return Ok(None);
    };
    let env = env_for(spec);
    let ctx = context(&env, spec, answers, layers)?;
    let text = render_str(&env, text, &ctx, at)?;
    Ok(Some(text.trim().to_owned()).filter(|t| !t.is_empty()))
}

/// The commands of a layer's hooks, rendered, in order: those whose `when` gives `true`, and
/// `on = "generate"` ones only at its `first` sync. Run when the sync wrote its files.
pub fn hooks(
    spec: &TemplateSpec,
    answers: &toml::Table,
    layers: &toml::Table,
    first: bool,
) -> Result<Vec<String>, Error> {
    if spec.hooks.is_empty() {
        return Ok(Vec::new());
    }
    let env = env_for(spec);
    let ctx = context(&env, spec, answers, layers)?;
    let mut commands = Vec::new();
    for (i, hook) in spec.hooks.iter().enumerate() {
        let at = format!("hooks[{i}]");
        if hook.on == crate::model::HookOn::Generate && !first {
            continue;
        }
        if let Some(when) = &hook.when
            && !is_true(eval(&env, when, &ctx, &at)?, &at)?
        {
            continue;
        }
        let command = render_str(&env, &hook.command, &ctx, &at)?;
        // An `{% if %}` that gives nothing: no command.
        if !command.trim().is_empty() {
            commands.push(command.trim().to_owned());
        }
    }
    Ok(commands)
}

/// A question's `when`, with the answers before it.
pub fn condition(text: &str, answers: &toml::Table, at: &str) -> Result<bool, Error> {
    is_true(eval(&env(), text, answers, at)?, at)
}

/// A mistake in a text's syntax, told when the template loads, before any question.
pub(crate) fn check_syntax(text: &str) -> Result<(), minijinja::Error> {
    env().template_from_str(text).map(drop)
}

/// The value of a `when`.
fn is_true(value: toml::Value, key: &str) -> Result<bool, Error> {
    match value {
        toml::Value::Boolean(b) => Ok(b),
        toml::Value::String(s) if matches!(s.trim(), "true" | "True") => Ok(true),
        toml::Value::String(s) if matches!(s.trim(), "false" | "False") => Ok(false),
        other => Err(Error::InvalidTemplate(format!(
            "`when` of {key:?} gives {other}, not true or false"
        ))),
    }
}

/// `X in Y`, or `A, B in Y` when each item is a list: the variables, the list's expression.
struct Loop<'a> {
    vars: Vec<&'a str>,
    list: &'a str,
}

/// A part of a source path, between two `/`. `looped`: named after the items of a loop; `text`
/// is the body of the `{% for %}` when there is one.
struct Segment<'a> {
    text: &'a str,
    looped: bool,
}

/// The parts of a source path and its loops, in order; `each`: the file's `for` in `[files]`.
fn read_loops<'a>(
    key: &'a str,
    each: Option<&'a str>,
) -> Result<(Vec<Segment<'a>>, Vec<Loop<'a>>), Error> {
    let bad = |reason: &str| Err(Error::InvalidTemplate(format!("{key:?}: {reason}")));
    let parse = |head: &'a str| {
        let (vars, list) = head.split_once(" in ")?;
        let vars: Vec<_> = vars.split(',').map(str::trim).collect();
        let name = |v: &&str| {
            !v.starts_with(|c: char| c.is_ascii_digit())
                && !v.is_empty()
                && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let list = list.trim();
        (vars.iter().all(name) && !list.is_empty()).then_some(Loop { vars, list })
    };
    let tag = regex::Regex::new(r"\{%[-+]?\s*(for|endfor)\b\s*(.*?)\s*[-+]?%\}").expect("regex");
    let (mut segments, mut loops) = (Vec::new(), Vec::new());
    for text in key.split('/') {
        let tags: Vec<_> = tag.captures_iter(text).collect();
        if tags.is_empty() {
            let looped = each.is_some() && text.contains("{{");
            segments.push(Segment { text, looped });
            continue;
        }
        let whole = |i: usize| tags[i].get(0).expect("group 0");
        let alone = tags.len() == 2
            && (&tags[0][1], &tags[1][1]) == ("for", "endfor")
            && whole(0).start() == 0
            && whole(1).end() == text.len();
        if !alone {
            return bad(
                "a `{% for %}` must be the whole name, `{% endfor %}` at its end: put the rest inside",
            );
        }
        let head = tags[0].get(2).expect("group 2").as_str();
        match parse(head) {
            Some(l) if l.list.contains(" if ") && !l.list.contains(" else ") => {
                return bad("no `if` in its loop: put an `{% if %}` inside, which skips the item");
            }
            Some(l) => loops.push(l),
            None => return bad("its loop is not `{% for X in Y %}`"),
        }
        let mut body = &text[whole(0).end()..whole(1).start()];
        // Jinja's `-`: no space on that side.
        if whole(0).as_str().ends_with("-%}") {
            body = body.trim_start();
        }
        if whole(1).as_str().starts_with("{%-") {
            body = body.trim_end();
        }
        if body.ends_with(".j2") {
            return bad("`.j2` goes after `{% endfor %}`");
        }
        segments.push(Segment {
            text: body,
            looped: true,
        });
    }
    match each.map(parse) {
        Some(_) if !loops.is_empty() => bad("a loop in the name and `for` in [files]: keep one"),
        Some(None) => bad("`for` is not \"X in Y\""),
        Some(Some(l)) => Ok((segments, vec![l])),
        None => Ok((segments, loops)),
    }
}

/// One context per round of the loops, the last one turning fastest; without a loop, `ctx`.
fn bind(
    env: &Environment,
    loops: &[Loop],
    ctx: &toml::Table,
    source: &str,
) -> Result<Vec<toml::Table>, Error> {
    let bad = |reason: String| Error::InvalidTemplate(format!("{source}: {reason}"));
    let mut rounds = vec![ctx.clone()];
    for Loop { vars, list } in loops {
        let mut next = Vec::new();
        for round in &rounds {
            let toml::Value::Array(items) = eval_expr(env, list, round, source)? else {
                return Err(bad(format!("`{list}` is not a list")));
            };
            for item in items {
                let values = match (vars.len(), item) {
                    (1, item) => vec![item],
                    (n, toml::Value::Array(values)) if values.len() == n => values,
                    (n, item) => {
                        return Err(bad(format!(
                            "{item} in `{list}` is not a list of {n} values"
                        )));
                    }
                };
                let mut bound = round.clone();
                for (var, value) in vars.iter().zip(values) {
                    if bound.insert((*var).to_owned(), value).is_some() {
                        return Err(bad(format!(
                            "its loop variable {var:?} is already a variable: take another name"
                        )));
                    }
                }
                next.push(bound);
            }
        }
        rounds = next;
    }
    Ok(rounds)
}

/// The path, checked; none when an `{% if %}` leaves a part of it empty: the file is skipped.
fn render_path(
    env: &Environment,
    segments: &[Segment],
    ctx: &toml::Table,
    source: &str,
) -> Result<Option<String>, Error> {
    let mut parts = Vec::new();
    for Segment { text, looped } in segments {
        let part = render_str(env, text, ctx, source)?;
        // Empty and no `{{ }}` reached: an `{% if %}` left it out. An empty value is an error.
        if part.is_empty() && text.contains("{%") {
            let marked = text.replace("{{", "\0{{");
            if render_str(env, &marked, ctx, source)?.is_empty() {
                return Ok(None);
            }
        }
        // Below a folder: `.tpl3k` is refused at the root only.
        if *looped && (part.contains('/') || check_path(&format!("x/{part}")).is_err()) {
            return Err(Error::InvalidTemplate(format!(
                "{source}: an item of its loop gives {part:?}, not a file or folder name"
            )));
        }
        parts.push(part);
    }
    let path = parts.join("/");
    check_path(&path)?;
    Ok(Some(path))
}

/// `env`, with the template's includes: `{% include %}` and `{% import %}` find only them, by
/// their path in `.tpl3k/includes/`, from memory. No other file can be read: not the disk,
/// not the user's files, not the template's own `template/`.
fn env_for(spec: &TemplateSpec) -> Environment<'static> {
    let mut env = env();
    if !spec.includes.is_empty() {
        let includes = spec.includes.clone();
        env.set_loader(move |name| Ok(includes.get(name).cloned()));
    }
    env
}

/// No loader (only `env_for` adds the template's includes) and no access to the environment:
/// the engine sees the answers only. Undefined variables are errors, not empty strings.
fn env() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    // Python's string, list and dict methods (`.rstrip('/')`, `.items()`), as Copier's templates
    // use them (#119).
    // A typo in an argument is an error: pycompat takes it as no argument.
    env.set_unknown_method_callback(|state, value, method, args| {
        if args.iter().any(Value::is_undefined) {
            return Err(ErrorKind::UndefinedError.into());
        }
        minijinja_contrib::pycompat::unknown_method_callback(state, value, method, args)
    });
    // By its name, MiniJinja would quote what an included `.yml` or `.json` prints: never.
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::None);
    env.set_syntax(
        SyntaxConfig::builder()
            .keep_trailing_newline(true)
            .build()
            .expect("syntax"),
    );
    // MiniJinja's own writes `null` for an undefined variable, whatever the behavior set.
    env.add_filter(
        "tojson",
        |value: &Value, indent: Option<Value>, args: Kwargs| {
            if value.is_undefined() {
                return Err(ErrorKind::UndefinedError.into());
            }
            minijinja::filters::tojson(value, indent, args)
        },
    );
    // `urlencode` too: an empty text for a typo (#119).
    env.add_filter("urlencode", |value: &Value| {
        // In a table's values too: `{'q': qerry}` would drop the parameter.
        let inner: Vec<Value> = match value.kind() {
            ValueKind::Map => value
                .try_iter()?
                .map(|k| value.get_item(&k).unwrap_or_default())
                .collect(),
            ValueKind::Seq => value.try_iter()?.collect(),
            _ => Vec::new(),
        };
        if value.is_undefined() || inner.iter().any(Value::is_undefined) {
            return Err(ErrorKind::UndefinedError.into());
        }
        minijinja::filters::urlencode(value)
    });
    env
}

/// A variable's value: its texts evaluated, also inside lists and tables; a date as its text,
/// which the engine would not see as one; the rest as is.
fn eval_value(
    env: &Environment,
    value: &toml::Value,
    ctx: &toml::Table,
    at: &str,
) -> Result<toml::Value, Error> {
    Ok(match value {
        toml::Value::String(text) => eval(env, text, ctx, at)?,
        toml::Value::Array(items) => toml::Value::Array(
            items
                .iter()
                .enumerate()
                .map(|(i, v)| eval_value(env, v, ctx, &format!("{at}[{i}]")))
                .collect::<Result<_, _>>()?,
        ),
        toml::Value::Table(table) => toml::Value::Table(
            table
                .iter()
                .map(|(k, v)| Ok((k.clone(), eval_value(env, v, ctx, &format!("{at}.{k}"))?)))
                .collect::<Result<_, Error>>()?,
        ),
        toml::Value::Datetime(date) => date.to_string().into(),
        other => other.clone(),
    })
}

/// `"{{ expr }}"` alone is evaluated as an expression and keeps its type (a variable's `false`
/// stays false); any other text renders to a string.
fn eval(env: &Environment, text: &str, ctx: &toml::Table, at: &str) -> Result<toml::Value, Error> {
    let inner = text
        .trim()
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"));
    let Some(expr) = inner.filter(|e| !e.contains("{{") && !e.contains("}}")) else {
        return Ok(render_str(env, text, ctx, at)?.into());
    };
    eval_expr(env, expr, ctx, at)
}

fn eval_expr(
    env: &Environment,
    expr: &str,
    ctx: &toml::Table,
    at: &str,
) -> Result<toml::Value, Error> {
    let value = env
        .compile_expression_owned(expr.to_owned())
        .and_then(|e| e.eval(Serde(ctx)))
        // An expression gives an undefined value, whatever the behavior set: the text's error.
        .and_then(|v| match v.is_undefined() {
            true => Err(minijinja::Error::new(
                ErrorKind::UndefinedError,
                format!("{} is undefined", expr.trim()),
            )),
            false => Ok(v),
        })
        .map_err(|source| Error::Render {
            at: at.to_owned(),
            source,
        })?;
    toml::Value::try_from(&value)
        .map_err(|e| Error::InvalidTemplate(format!("{at}: {value} is not a TOML value: {e}")))
}

fn render_str(env: &Environment, text: &str, ctx: &toml::Table, at: &str) -> Result<String, Error> {
    env.render_str(text, Serde(ctx))
        .map_err(|source| Error::Render {
            at: at.to_owned(),
            source,
        })
}

/// A rendered path stays inside the project: relative, `/` separated, no `.` or `..`.
pub(crate) fn check_path(path: &str) -> Result<(), Error> {
    let bad = path.starts_with('/')
        || path.contains(['\\', ':'])
        || path.split('/').any(|s| matches!(s, "" | "." | ".."))
        // tpl3k's own folder, in any case: macOS and Windows ignore it.
        || path.split('/').next().is_some_and(|first| first.eq_ignore_ascii_case(".tpl3k"));
    if bad {
        return Err(Error::InvalidPath(path.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A first layer: no earlier exports.
    fn render(spec: &TemplateSpec, files: &Tree, answers: &toml::Table) -> Result<Tree, Error> {
        super::render(spec, files, answers, &toml::Table::new()).map(|(tree, _)| tree)
    }

    #[test]
    fn includes_come_from_memory_only() {
        let mut spec = TemplateSpec::parse("[template]\nname = \"t\"\n").unwrap();
        spec.includes = [
            (
                "steps.yml".to_owned(),
                "- run: {{ tool }} sync\n".to_owned(),
            ),
            (
                "macros.j2".to_owned(),
                "{% macro job(n) %}job-{{ n }}{% endmacro %}".to_owned(),
            ),
        ]
        .into();
        let answers: toml::Table = [("tool".to_owned(), "uv".into())].into_iter().collect();
        let one_with = |spec: &TemplateSpec, text: &str| {
            let entry = FileEntry {
                content: text.as_bytes().to_vec(),
                executable: false,
                source: "a.j2".to_owned(),
            };
            let files: Tree = [("a.j2".to_owned(), entry)].into();
            render(spec, &files, &answers)
                .map(|t| String::from_utf8(t["a"].content.clone()).unwrap())
        };
        let one = |text: &str| one_with(&spec, text);
        assert_eq!(
            one("steps:\n{% include \"steps.yml\" %}").unwrap(),
            "steps:\n- run: uv sync\n"
        );
        let import = "{% import \"macros.j2\" as m %}{{ m.job(1) }}";
        assert_eq!(one(import).unwrap(), "job-1");
        // Nothing else: a path out of the folder, the disk, the template's own files.
        for name in [
            "../template.toml",
            "/etc/hosts",
            "a.j2",
            "./steps.yml",
            "missing",
        ] {
            assert!(one(&format!("{{% include {name:?} %}}")).is_err(), "{name}");
        }
        // A part that includes itself: an error, not a loop without end.
        spec.includes
            .insert("loop.j2".to_owned(), "{% include \"loop.j2\" %}".to_owned());
        assert!(one_with(&spec, "{% include \"loop.j2\" %}").is_err());
        // Without includes, as before: nothing to include.
        spec.includes.clear();
        assert!(one_with(&spec, "{% include \"steps.yml\" %}").is_err());
    }

    #[test]
    fn a_message_after_generate_or_upgrade() {
        let spec = TemplateSpec::parse(
            "[template]\nname = \"t\"\n\
             message_after_generate = \"Run {{ tool }} sync\\n\"\n\
             message_after_upgrade = \"{% if false %}x{% endif %}\"\n\
             [variables]\ntool = \"uv\"\n",
        )
        .unwrap();
        let none = toml::Table::new();
        let message = |first, upgraded| message(&spec, &none, &none, first, upgraded).unwrap();
        assert_eq!(message(true, true).as_deref(), Some("Run uv sync"));
        assert_eq!(message(false, true), None);
        assert_eq!(message(false, false), None);
        let bad = "[template]\nname = \"t\"\nmessage_after_upgrade = \"{{ x\"\n";
        assert!(TemplateSpec::parse(bad).is_err());
    }

    #[test]
    fn hooks_by_when_and_on() {
        let spec = TemplateSpec::parse(
            "[template]\nname = \"t\"\n[variables]\ntool = \"uv\"\n\
             [[hooks]]\ncommand = \"git init\"\non = \"generate\"\n\
             [[hooks]]\ncommand = \"{{ tool }} sync\"\nwhen = \"{{ docs }}\"\n\
             [[hooks]]\ncommand = \"{% if docs %}mkdocs build{% endif %}\"\n",
        )
        .unwrap();
        let none = toml::Table::new();
        let with = |docs: bool, first| {
            let answers: toml::Table = [("docs".to_owned(), docs.into())].into_iter().collect();
            hooks(&spec, &answers, &none, first).unwrap()
        };
        assert_eq!(with(true, true), ["git init", "uv sync", "mkdocs build"]);
        assert_eq!(with(true, false), ["uv sync", "mkdocs build"]);
        assert!(with(false, false).is_empty());
        let bad = "[template]\nname = \"t\"\n[[hooks]]\ncommand = \"{{ x\"\n";
        assert!(TemplateSpec::parse(bad).is_err());
        let bad = "[template]\nname = \"t\"\n[[hooks]]\ncommand = \"x\"\non = \"never\"\n";
        assert!(TemplateSpec::parse(bad).is_err());
    }

    #[test]
    fn migrations_between_two_releases_in_order() {
        let spec = TemplateSpec::parse(
            "[template]\nname = \"t\"\n[variables]\npkg = \"app\"\n\
             [[migrations]]\nversion = \"3.0.0\"\nafter = [\"three\"]\n\
             [[migrations]]\nversion = \"v2.0.0\"\nbefore = [\"mv {{ pkg }}\"]\n\
             [[migrations]]\nversion = \"1.0.0\"\nbefore = [\"one\"]\n",
        )
        .unwrap();
        let none = toml::Table::new();
        let due = |from, to| {
            let steps = migrations(&spec, from, to, &none, &none).unwrap();
            steps.into_iter().map(|s| s.version).collect::<Vec<_>>()
        };
        assert_eq!(due(Some("v1.0.0"), Some("3.0.0")), ["v2.0.0", "3.0.0"]);
        assert_eq!(due(Some("1.0.0"), Some("v2.0.0")), ["v2.0.0"]);
        assert!(due(Some("2.0.0"), Some("2.0.0")).is_empty());
        // Back to an older release, a branch, the first sync: none.
        assert!(due(Some("3.0.0"), Some("1.0.0")).is_empty());
        assert!(due(Some("1.0.0"), Some("main")).is_empty());
        assert!(due(None, Some("3.0.0")).is_empty());
        let steps = migrations(&spec, Some("1.0.0"), Some("2.0.0"), &none, &none).unwrap();
        assert_eq!(steps[0].before, ["mv app"]);
        let bad = "[template]\nname = \"t\"\n[[migrations]]\nversion = \"2\"\n";
        assert!(TemplateSpec::parse(bad).is_err());
    }

    #[test]
    fn exports_reach_the_later_layers() {
        let first = TemplateSpec::parse(
            "[template]\nname = \"py\"\n[variables]\npkg = \"my_app\"\n[exports]\npkg = \"{{ pkg }}\"\n",
        )
        .unwrap();
        let (_, exports) = super::render(
            &first,
            &Tree::new(),
            &toml::Table::new(),
            &toml::Table::new(),
        )
        .unwrap();
        assert_eq!(exports["pkg"].as_str(), Some("my_app"));

        let ci = TemplateSpec::parse("[template]\nname = \"ci\"\n").unwrap();
        let files = tree(&[("ci.yml.j2", "{{ layers.py.pkg }}\n")]);
        let mut layers = toml::Table::new();
        layers.insert("py".into(), exports.into());
        let (out, _) = super::render(&ci, &files, &toml::Table::new(), &layers).unwrap();
        assert_eq!(out["ci.yml"].content, b"my_app\n");
        // A layer that is not before this one: an error.
        let r = super::render(&ci, &files, &toml::Table::new(), &toml::Table::new());
        assert!(matches!(r, Err(Error::Render { .. })), "{r:?}");
        let reserved = "[template]\nname = \"t\"\n[variables]\nlayers = \"x\"\n";
        assert!(matches!(
            TemplateSpec::parse(reserved),
            Err(Error::InvalidTemplate(_))
        ));
    }

    const SPEC: &str = r#"
[template]
name = "t"

[variables]
package = "{{ name | replace('-', '_') }}"
module = "{{ package }}.cli"

[files."src/{{ package }}/cli.py"]
when = "{{ click }}"
"#;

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

    fn answers(click: bool) -> toml::Table {
        toml::from_str(&format!("name = \"my-app\"\nclick = {click}")).unwrap()
    }

    fn text(out: &Tree, path: &str) -> String {
        String::from_utf8(out[path].content.clone()).unwrap()
    }

    #[test]
    fn renders_j2_files_and_paths_copies_the_others() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let files = tree(&[
            ("src/{{ package }}/cli.py.j2", "# {{ module }}\n"),
            (
                "src/{{ package }}/__init__.py.j2",
                "{% if click %}import click{% endif %}\n",
            ),
            (".gitlab-ci.yml", "script: echo ${{ CI_JOB }}\n"),
        ]);
        let out = render(&spec, &files, &answers(true)).unwrap();
        assert_eq!(text(&out, "src/my_app/cli.py"), "# my_app.cli\n");
        assert_eq!(
            out["src/my_app/cli.py"].source,
            "src/{{ package }}/cli.py.j2"
        );
        assert_eq!(text(&out, "src/my_app/__init__.py"), "import click\n");
        assert_eq!(text(&out, ".gitlab-ci.yml"), "script: echo ${{ CI_JOB }}\n");
        // Deterministic: the base of a 3-way merge is this same rendering again.
        assert_eq!(render(&spec, &files, &answers(true)).unwrap(), out);

        let out = render(&spec, &files, &answers(false)).unwrap();
        assert!(!out.contains_key("src/my_app/cli.py"));
        assert_eq!(text(&out, "src/my_app/__init__.py"), "\n");
    }

    #[test]
    fn variables_keep_their_type() {
        let spec = TemplateSpec::parse(
            "[template]\nname = \"t\"\n[variables]\nlib = \"{{ not click }}\"\nn = \"{{ 1 + 1 }}\"\n\
             port = 8080\nday = 2024-01-01\nall = [\"{{ n }}\", { lib = \"{{ lib }}\", n = \"n={{ n }}\" }]\n",
        )
        .unwrap();
        let files = tree(&[(
            "x.j2",
            "{% if lib %}lib{% endif %}{{ n * 2 }} {{ port + 1 }} {{ all[0] + 1 }} {{ all[1] }} {{ day }}",
        )]);
        let out = render(&spec, &files, &answers(true)).unwrap();
        assert_eq!(
            text(&out, "x"),
            "4 8081 3 {'lib': False, 'n': 'n=2'} 2024-01-01"
        );

        let bad = "[template]\nname = \"t\"\n[variables]\nall = [1, { a = \"x{{ nope }}\" }]\n";
        let bad = TemplateSpec::parse(bad).unwrap();
        let e = render(&bad, &files, &answers(true)).unwrap_err();
        assert!(
            matches!(&e, Error::Render { at, .. } if at == "variables.all[1].a"),
            "{e:?}"
        );
        let alone = "[template]\nname = \"t\"\n[variables]\nx = \"{{ nope }}\"\n";
        let alone = TemplateSpec::parse(alone).unwrap();
        let e = render(&alone, &files, &answers(true)).unwrap_err();
        assert!(e.to_string().contains("variables.x"), "{e}");
        assert!(
            matches!(&e, Error::Render { source, .. } if source.kind() == ErrorKind::UndefinedError),
            "{e:?}"
        );
    }

    #[test]
    fn when_must_give_a_boolean() {
        let spec = |when: &str| {
            TemplateSpec::parse(&format!(
                "[template]\nname = \"t\"\n[files.x]\nwhen = {when:?}\n"
            ))
            .unwrap()
        };
        let files = tree(&[("x", "")]);
        assert!(
            render(&spec("{{ click }}"), &files, &answers(true))
                .unwrap()
                .contains_key("x")
        );
        assert!(
            render(
                &spec("{% if click %}true{% else %}false{% endif %}"),
                &files,
                &answers(true)
            )
            .unwrap()
            .contains_key("x")
        );
        assert!(
            render(&spec("{{ not click }}"), &files, &answers(true))
                .unwrap()
                .is_empty()
        );
        for bad in ["click", "{{ name }}", "{{ [1] }}"] {
            let r = render(&spec(bad), &files, &answers(true));
            assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{bad}");
        }
        let r = render(&spec("{{ click }}"), &tree(&[("y", "")]), &answers(true));
        assert!(
            matches!(r, Err(Error::InvalidTemplate(_))),
            "[files] key with no file"
        );
    }

    #[test]
    fn refuses_bad_renderings() {
        let spec = TemplateSpec::parse("[template]\nname = \"t\"\n").unwrap();
        let a = answers(true);
        for path in [
            "../x",
            "/etc/x",
            "a//b",
            "./a",
            "a\\b",
            "C:/x",
            "{{ name }}/../../x",
            ".tpl3k/cache/x",
            ".TPL3K/project.lock",
        ] {
            let r = render(&spec, &tree(&[(path, "")]), &a);
            assert!(matches!(r, Err(Error::InvalidPath(_))), "{path}");
        }
        let r = render(&spec, &tree(&[("x.j2", "{{ undefined }}")]), &a);
        assert!(matches!(r, Err(Error::Render { .. })));
        let r = render(&spec, &tree(&[("x.j2", ""), ("x", "")]), &a);
        assert!(matches!(r, Err(Error::PathCollision { .. })));
        let r = render(
            &spec,
            &tree(&[("{{ name }}", ""), ("my-app/x", ""), ("my-app-2", "")]),
            &a,
        );
        assert!(matches!(r, Err(Error::PathCollision { .. })));
        let mut files = tree(&[("x.j2", "")]);
        files.get_mut("x.j2").unwrap().content = vec![0xff];
        assert!(matches!(render(&spec, &files, &a), Err(Error::NotUtf8(_))));
        // No file loader: a template cannot include another file.
        let r = render(
            &spec,
            &tree(&[("x.j2", "{% include 'y' %}"), ("y", "")]),
            &a,
        );
        assert!(matches!(r, Err(Error::Render { .. })));
    }

    const SERVICES: &str = "name = \"app\"\non = false\nservices = [\"api\", \"web\"]\n\
        envs = [\"dev\", \"prod\"]\n[ports]\napi = 1\nweb = 2\n";

    fn paths(spec: &str, files: &[(&str, &str)]) -> Result<Vec<(String, String)>, Error> {
        let spec = TemplateSpec::parse(&format!("[template]\nname = \"t\"\n{spec}")).unwrap();
        let answers = toml::from_str(SERVICES).unwrap();
        let out = render(&spec, &tree(files), &answers)?;
        Ok(out.keys().map(|p| (p.clone(), text(&out, p))).collect())
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn checks_refuse_answers_together() {
        let check = |checks: &str, answers: &str| {
            let spec = format!(
                "[template]\nname = \"t\"\n[variables]\non_github = \"{{{{ ci == 'github' }}}}\"\n{checks}"
            );
            let spec = TemplateSpec::parse(&spec).unwrap();
            let layers = toml::from_str("a = { x = 1 }").unwrap();
            check_answers(&spec, &toml::from_str(answers).unwrap(), &layers)
        };
        let checks = r#"
[[checks]]
when = "{{ 'zizmor' in tools and not on_github }}"
error = "zizmor needs GitHub, not {{ ci }}"
[[checks]]
when = "{{ tools | unique | list | length != tools | length }}"
error = "a tool is there twice"
"#;
        assert!(check(checks, "ci = \"github\"\ntools = [\"zizmor\"]").is_ok());
        assert!(check(checks, "ci = \"gitlab\"\ntools = [\"ruff\"]").is_ok());
        // All the reasons at once.
        let err = check(checks, "ci = \"gitlab\"\ntools = [\"zizmor\", \"zizmor\"]").unwrap_err();
        assert_eq!(
            err.to_string(),
            "the template \"t\" refuses these answers:\n\
             - zizmor needs GitHub, not gitlab\n- a tool is there twice"
        );
        // A mistake in the error's text, and an earlier layer's export.
        let text = "[[checks]]\nwhen = \"{{ layers.a.x == 1 }}\"\nerror = \" not {{ c }}\\n\"\n";
        let err = check(text, "ci = \"x\"").unwrap_err();
        assert!(err.to_string().ends_with(":\n- not {{ c }}"), "{err}");
        // A base rendered again from the lock is not checked.
        let spec = TemplateSpec::parse(&format!("[template]\nname = \"t\"\n{text}")).unwrap();
        assert!(render(&spec, &tree(&[("a", "")]), &toml::Table::new()).is_ok());
        assert!(
            TemplateSpec::parse(
                "[template]\nname = \"t\"\n[[checks]]\nwhen = \"true\"\nerror = \" \"\n"
            )
            .is_err()
        );
        // Not a condition.
        let text = "[[checks]]\nwhen = \"{{ ci }}\"\nerror = \"no\"\n";
        let err = check(text, "ci = \"x\"").unwrap_err();
        assert!(matches!(err, Error::InvalidTemplate(_)), "{err}");
    }

    #[test]
    fn file_rules_name_a_file_or_match_some() {
        let name = "d/{% if 'web' in services %}a.toml{% endif %}.j2";
        let check = |key: &str, rule: &str| {
            let spec = format!("[files.\"{key}\"]\n{rule}\n");
            paths(&spec, &[(name, ""), ("[id.ts", ""), ("e/{{ 'x' }}.md", "")])
        };
        let merge = "strategy = \"merge\"";
        for key in ["d/*.toml", "d/a.toml", "**/*.md", "e/*", "[id.ts"] {
            assert!(check(key, merge).is_ok(), "{key}");
        }
        for key in ["d/*.yml", "d/b.toml", "x/**", "e/{{ y }}.md", "e/*.txt"] {
            let r = check(key, merge);
            assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{key}: {r:?}");
        }
        let r = check("d/{a,b", merge);
        assert!(matches!(r, Err(Error::Glob { .. })), "{r:?}");
        // What cannot be known from the name is never refused.
        for (name, key) in [
            (
                "s/{% for s in services %}{{ s }}{% endfor %}/main.py",
                "s/api/*",
            ),
            ("{{ 'config' }}/a.toml", "config/*.toml"),
            ("{%if true%}a.toml{%else%}b.yml{%endif%}", "*.toml"),
            (
                "{% if true %}a.toml{% endif %}{% if false %}b{% endif %}",
                "*.toml",
            ),
            ("{% if true -%} a.toml {%- endif %}", "a.toml"),
            ("a {%- if true %}.toml{% endif %}", "a.toml"),
            ("{# note #}a.toml", "a.toml"),
        ] {
            let r = paths(&format!("[files.\"{key}\"]\n{merge}\n"), &[(name, "")]);
            assert!(r.is_ok(), "{name} {key}: {r:?}");
        }
        // A source path is only that, even when it reads as a glob.
        let spec = "[template]\nname = \"t\"\n[files.\"[id].ts\"]\nstrategy = \"create-only\"\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        render(
            &spec,
            &tree(&[("[id].ts", ""), ("i.ts", "")]),
            &toml::Table::new(),
        )
        .unwrap();
        let of = |path: &str| spec.rule(path, path, |r| r.strategy);
        assert!(of("[id].ts").is_some() && of("i.ts").is_none());
        // Whether and how often a file is generated: one source path only.
        for rule in ["when = \"{{ true }}\"", "for = \"s in services\""] {
            let r = check("d/*.toml", rule);
            assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{rule}: {r:?}");
        }
    }

    #[test]
    fn tojson_writes_quotes_and_escapes() {
        // In a .json or .yml too, only what goes through the filter is escaped.
        let body = r#"{{ ['a "b"', 'c\\d'] | tojson }} {{ {'k': true} | tojson }} {{ 'e "f"' }}"#;
        let out = paths("", &[("x.json.j2", body), ("x.yml.j2", body)]).unwrap();
        for (path, text) in out {
            let (list, rest) = text.split_once("] ").unwrap();
            let list: Vec<String> = serde_json::from_str(&format!("{list}]")).unwrap();
            assert_eq!(list, ["a \"b\"", "c\\d"], "{path}");
            assert_eq!(rest, r#"{"k": true} e "f""#, "{path}");
        }
        // A typo is an error, as everywhere else.
        let r = paths("", &[("x.j2", "{{ nope | tojson }}")]);
        assert!(matches!(r, Err(Error::Render { .. })), "{r:?}");
    }

    #[test]
    fn python_methods_and_urlencode_as_copier_templates_use_them() {
        let body = "{{ 'https://x/'.rstrip('/') }} {{ 'a-b'.split('-') | join('+') }} \
                    {{ 'Ab'.lower().startswith('a') }} {{ 'a b&c' | urlencode }} \
                    {% for k, v in {'k': 1}.items() %}{{ k }}={{ v }}{% endfor %}";
        let out = paths("", &[("x.j2", body)]).unwrap();
        assert_eq!(out[0].1, "https://x a+b True a%20b%26c k=1");
        // A typo is an error, in a method or a filter too.
        let typos = [
            "{{ nope.rstrip('/') }}",
            "{{ 'a'.rstrip(nope) }}",
            "{{ nope | urlencode }}",
            "{{ {'q': nope} | urlencode }}",
            "{{ 'a'.nope() }}",
        ];
        for typo in typos {
            let r = paths("", &[("x.j2", typo)]);
            assert!(matches!(r, Err(Error::Render { .. })), "{typo}: {r:?}");
        }
    }

    #[test]
    fn a_loop_in_a_name_gives_one_path_per_item() {
        let service = "{% for s in services %}{{ s }}{% endfor %}";
        // A folder, with the variable in its files; two loops nest; a file, its suffix inside.
        let file = format!("svc/{service}/main.j2");
        assert_eq!(
            paths("", &[(&file, "{{ s }} of {{ name }}")]).unwrap(),
            pairs(&[
                ("svc/api/main", "api of app"),
                ("svc/web/main", "web of app")
            ])
        );
        let file = format!(
            "{service}/{{%- for e in envs -%}}{{{{ s }}}}-{{{{ e }}}}.yaml{{%- endfor -%}}.j2"
        );
        let out = paths("", &[(&file, "")]).unwrap();
        let names: Vec<_> = out.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            names,
            [
                "api/api-dev.yaml",
                "api/api-prod.yaml",
                "web/web-dev.yaml",
                "web/web-prod.yaml"
            ]
        );
        // A table's names and values.
        assert_eq!(
            paths(
                "",
                &[(
                    "{% for n, p in ports | items %}{{ n }}{% endfor %}.j2",
                    "{{ p }}"
                )]
            )
            .unwrap(),
            pairs(&[("api", "1"), ("web", "2")])
        );
        // Jinja's `-` trims; `.tpl3k` is only tpl3k's at the root.
        let name = "x/{% for s in ['.tpl3k'] -%} {{ s }} {%- endfor %}";
        assert_eq!(
            paths("", &[(name, "")]).unwrap(),
            pairs(&[("x/.tpl3k", "")])
        );
        // No item, no file.
        assert_eq!(
            paths("", &[("{% for s in [] %}{{ s }}{% endfor %}", "")]).unwrap(),
            []
        );
    }

    #[test]
    fn a_for_rule_gives_one_path_per_item() {
        let rule = |r: &str| format!("[files.\"{{{{ s }}}}/x\"]\n{r}\n");
        let file = [("{{ s }}/x.j2", "{{ s }}")];
        assert_eq!(
            paths(&rule("for = \"s in services\""), &file).unwrap(),
            pairs(&[("api/x", "api"), ("web/x", "web")])
        );
        // A filter; `when`, for each item.
        for r in [
            "for = \"s in services | reject('eq', 'web')\"",
            "for = \"s in services\"\nwhen = \"{{ s != 'web' }}\"",
        ] {
            assert_eq!(
                paths(&rule(r), &file).unwrap(),
                pairs(&[("api/x", "api")]),
                "{r}"
            );
        }
    }

    #[test]
    fn a_name_an_if_empties_is_skipped() {
        let files = [
            ("{% if on %}docs{% endif %}/a/b", ""),
            ("{% if on %}cli.py{% endif %}.j2", ""),
            ("{% if not on %}kept{% endif %}", ""),
            (
                "{% for s in services %}{% if s != 'web' %}{{ s }}{% endif %}{% endfor %}/x",
                "",
            ),
        ];
        let out = paths("", &files).unwrap();
        assert_eq!(out, pairs(&[("api/x", ""), ("kept", "")]));
        // An empty value: still an error, also in an `if`.
        for name in ["{{ '' }}/x", "{% if not on %}{{ '' }}{% endif %}/x"] {
            let r = paths("", &[(name, "")]);
            assert!(matches!(r, Err(Error::InvalidPath(_))), "{name}: {r:?}");
        }
    }

    #[test]
    fn refuses_bad_loops() {
        for name in [
            "{% for s in services %}{{ s }}{% endfor %}.yaml",
            "x-{% for s in services %}{{ s }}{% endfor %}",
            "{% for s in services %}{{ s }}",
            "{% for s in services %}{% for e in envs %}{{ e }}{% endfor %}{% endfor %}",
            "{% for s services %}{{ s }}{% endfor %}",
            // Not a list, a name already taken, names that are not one, or twice the same.
            "{% for s in name %}{{ s }}{% endfor %}",
            "{% for s in ports %}{{ s }}{% endfor %}",
            "{% for name in services %}{{ name }}{% endfor %}",
            "{% for a, b in services %}{{ a }}{% endfor %}",
            "{% for s in ['a/b'] %}{{ s }}{% endfor %}",
            "{% for s in ['..'] %}{{ s }}{% endfor %}",
            "{% for s in ['a', ''] %}{{ s }}{% endfor %}",
            "{% for s in ['a', 'a'] %}{{ s }}{% endfor %}",
            "{% for s in ['a', 'A'] %}{{ s }}{% endfor %}",
            "{% for s in services if s != 'web' %}{{ s }}{% endfor %}",
            "{% for s in services %}{{ s }}.yaml.j2{% endfor %}",
        ] {
            let r = paths("", &[(name, "")]);
            assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{name}: {r:?}");
        }
        let looped = "{% for s in services %}{{ s }}{% endfor %}";
        let both = format!("[files.\"{looped}\"]\nfor = \"e in envs\"\n");
        let r = paths(&both, &[(looped, "")]);
        assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{r:?}");
        let rule = "[files.\"{{ s }}\"]\nfor = \"s in ['a/b']\"\n";
        let r = paths(rule, &[("{{ s }}", "")]);
        assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{r:?}");
        let r = paths("[files.x]\nfor = \"services\"\n", &[("x", "")]);
        assert!(matches!(r, Err(Error::InvalidTemplate(_))), "{r:?}");
    }
}
