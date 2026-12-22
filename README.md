<h1 align="center"><img src="https://raw.githubusercontent.com/pa-decarvalho/tpl3k/main/docs/assets/banner.png" alt="templator3000" width="100%"></h1>

<p align="center">
  <strong>Generate a project from a template, then keep it up to date.</strong>
</p>

<p align="center">
  <a href="https://pa-decarvalho.github.io/tpl3k/"><strong>Documentation</strong></a> ·
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#write-a-template">Write a template</a> ·
  <a href="https://github.com/pa-decarvalho/tpl3k/blob/main/docs/design.md">Design</a> ·
  <a href="https://github.com/pa-decarvalho/tpl3k/blob/main/CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <a href="https://github.com/pa-decarvalho/tpl3k/actions/workflows/test.yml"><img alt="Test" src="https://github.com/pa-decarvalho/tpl3k/actions/workflows/test.yml/badge.svg"></a>
  <a href="https://crates.io/crates/tpl3k"><img alt="crates.io" src="https://img.shields.io/crates/v/tpl3k"></a>
  <a href="https://github.com/pa-decarvalho/tpl3k/blob/main/LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-blue"></a>
</p>

> **Alpha**: until 1.0.0, any release can change or remove features, in the
> commands, the files in `.tpl3k/` and the templates. Pin the version you
> use, in CI first.

`tpl3k` renders a template into your project, records what it wrote in a
lock file, and on the next template release merges the changes into the
files you have edited since: your edits stay, conflicts are marked like Git's.
An alternative to [Copier](https://copier.readthedocs.io/), in one binary,
with no Python to install.

Several templates can be stacked on one project, as layers, and share variables and files: see [Several templates](https://pa-decarvalho.github.io/tpl3k/several-templates/).

<img src="https://raw.githubusercontent.com/pa-decarvalho/tpl3k/main/docs/assets/init.gif" alt="tpl3k init of two templates: the questions' screen, a tab each, then the files written">

A template to look at or to start from: [tpl3k-template-example](https://github.com/pa-decarvalho/tpl3k-template-example).
Two to use together, the GIFs': [tpl3k-template-base](https://github.com/pa-decarvalho/tpl3k-template-base) and [tpl3k-template-python](https://github.com/pa-decarvalho/tpl3k-template-python).

## Install

| With | Command |
| --- | --- |
| [mise](https://mise.jdx.dev) | `mise use -g github:pa-decarvalho/tpl3k` |
| Cargo | `cargo install tpl3k` |
| Python ([uv](https://docs.astral.sh/uv/), pipx, pip) | `uvx tpl3k`, or `pipx install tpl3k` |
| A binary | download it from the [releases](https://github.com/pa-decarvalho/tpl3k/releases) (Linux, macOS, Windows) |

Tab can complete the commands: see [Shell completion](https://pa-decarvalho.github.io/tpl3k/commands/#shell-completion).

## Quick start

Generate a project from a template on GitHub; `tpl3k` shows the template's
questions in one screen, their defaults filled in:

```console
$ tpl3k --trust init https://github.com/pa-decarvalho/tpl3k-template-example --project my-app
$ cd my-app
```

`--trust`: this template runs commands, `git init` after the first sync and
a migration at some upgrades. tpl3k runs a template's commands only when you
trust it: `--trust` for one command, or its source in `trusted_sources` of
`~/.config/tpl3k/config.toml` for good. Without it, tpl3k shows the commands
and writes nothing. See [Trust](https://pa-decarvalho.github.io/tpl3k/templates/#trust).

Commit everything, `.tpl3k/` included: `project.toml` says which template
and which answers, `project.lock` what was generated from it.

```toml
# .tpl3k/project.toml
[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k-template-example"
version = "^2.0.0"
[layers.answers]
project_name = "my-app"
use_click = true
```

Later, when the template has a new release:

```console
$ tpl3k outdated     # which templates have a newer version
$ tpl3k --trust upgrade   # raise the version within the range, then sync
$ tpl3k status       # each generated file: unchanged, changed, deleted or in conflict
```

<img src="https://raw.githubusercontent.com/pa-decarvalho/tpl3k/main/docs/assets/upgrade.gif" alt="tpl3k upgrade of a project: each layer in its tab, base from 0.1.0 to 0.2.0 with its new question">

A file changed on both sides is merged; overlapping changes are written
between `<<<<<<< local` and `>>>>>>> template`; a binary file keeps yours,
and the template's version goes to `<path>.tpl3k-new`. Fix the file (and
delete the `.tpl3k-new`): tpl3k sees it is fixed, and the next `tpl3k sync`
records it.

In CI, `tpl3k check` fails when the project drifted from its template or a
conflict is open.

## Commands

| Command | What it does |
| --- | --- |
| `init [<src>...]` | Create `.tpl3k/project.toml`; with templates (the layers, in order), ask their questions, then sync |
| `sync [<name>]` | Bring the project in line with the manifest; with a name, only that layer's files. `--no-input` |
| `add <src>` | Add a layer (`--name`, `--version`; a Git release gets `^X.Y.Z`), ask its questions, then sync |
| `remove <name>` | Remove a layer, then sync: its unchanged files are deleted, the changed ones kept |
| `diff [<path>]` | Show what a sync would change, and the commands it would run |
| `status` | Each generated file: unchanged, changed, deleted or in conflict. `--format json` |
| `outdated` | List the templates that have a newer version. `--format json` |
| `upgrade [<name>]` | Raise the version within the manifest's range (`--latest`: past it); in a terminal, change the answers in the questions' screen (`--no-input`: not); then sync |
| `check` | Fail (exit 3) on drift or an open conflict, for CI. `--format json` |
| `completions <shell>` | Print the completion script of a shell |

`--offline` never fetches. Exit codes: `0` success, `1` error, `2` conflicts written, `3` drift
or an open conflict (`check`).

A project that already exists, made with Copier or by hand:
[Adopt an existing project](https://github.com/pa-decarvalho/tpl3k/blob/main/docs/adopt.md).

## The project manifest

`.tpl3k/project.toml`:

```toml
[shared]               # answers shared by every template that asks them
project_name = "my-app"

[[layers]]
src = "https://github.com/acme/templates-python"   # a Git URL, or a local path
version = "^1.4"       # a semver range on the tags; or branch = "..."; or rev = "..."
[layers.answers]
python_version = "3.12"

[files."README.md"]    # the project decides, per file or glob
strategy = "create-only"
```

Strategies: `merge` (default), `overwrite`, `create-only` (written once,
then never updated), `ignore`. The Git command does the fetching: your SSH keys
and credential helpers apply.

## Write a template

A template is a Git repository (or a folder) with `.tpl3k/template.toml` and
a `template/` folder. Its releases are its `X.Y.Z` tags (`v` optional).

```toml
# .tpl3k/template.toml
[template]
name = "python"

[questions.project_name]
type = "string"        # string, int, bool, choice, multichoice, list, table
help = "Project name"
validate = "^[a-z][a-z0-9-]+$"
default = "my-app"

[questions.use_click]
type = "bool"
default = false

[variables]            # never asked: a value, or a text with {{ }}
package_name = "{{ project_name | replace('-', '_') }}"

[files."src/{{ package_name }}/cli.py"]
when = "{{ use_click }}"   # generated only when true
```

- `.j2` files are rendered with [minijinja](https://github.com/mitsuhiko/minijinja)
  (Jinja2 syntax) and lose the suffix; the others are copied as is, so the
  `{{ }}` of a CI file needs no escaping. File and folder names are always
  rendered.
- Try it in a scratch folder: `tpl3k init ./my-template --project /tmp/out`.
- A full example: [tpl3k-template-example](https://github.com/pa-decarvalho/tpl3k-template-example).
  Two templates that go together, for several layers:
  [tpl3k-template-base](https://github.com/pa-decarvalho/tpl3k-template-base) and
  [tpl3k-template-python](https://github.com/pa-decarvalho/tpl3k-template-python).

## Learn more

- [The documentation](https://pa-decarvalho.github.io/tpl3k/): the project
  manifest, writing a template, every command.
- [docs/design.md](https://github.com/pa-decarvalho/tpl3k/blob/main/docs/design.md): how sync, merges and Git sources work,
  and the decisions behind them.
- Contributing: the work and the open questions are
  [issues](https://github.com/pa-decarvalho/tpl3k/issues).

License: [MIT](https://github.com/pa-decarvalho/tpl3k/blob/main/LICENSE).
