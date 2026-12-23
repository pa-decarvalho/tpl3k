# Design

How `tpl3k` works and why. How to use it is in the other pages.

## Goals

`tpl3k` generates projects from one or more templates and keeps them up to
date. It is an alternative to Copier, for three things:

| With Copier | With tpl3k |
| --- | --- |
| The answers live in a generated file, not meant to be edited | `.tpl3k/project.toml`, made to be edited, by hand or by the commands, is the only source of truth |
| `copier update` needs a clean Git repository | A lock and the last rendering of each file: a 3-way merge file by file, whatever the state of Git |
| Several templates on one project are hard to combine | Ordered layers, shared variables, one owner per file or a strategy made to share it |

- Declarative: edit the manifest, then `tpl3k sync`. A question is asked only
  when an answer is missing.
- Idempotent: a second sync writes nothing.
- Never destructive: a file changed locally is not overwritten silently
  (`overwrite` says it); the worst case is a conflict to fix.
- Predictable: `diff` shows what would be written and run.
- Runs on Linux, macOS and Windows (there, without the executable bit: #162).

Not in v1:

- Reading a `copier.yml`.
- A template registry: a source is a Git repository or a local folder, with
  one template in it.
- Running a template's code by default: migrations (#159) and hooks (#160)
  run only for a source the user trusts, and are shown before they run.
- `deep-merge` for YAML: the Rust crates do not keep its comments reliably.
  Each layer writes its own file and one includes the others, see
  [Several templates](several-templates.md).

Planned: environment variables the project allows (#161).

### Migrations (#159)

A release's `[[migrations]]` run commands, as Copier's: `version`, then
`before` (before the files are written) and `after` (after them, and after the
lock). Rejected: renames declared without commands (`renamed_from`): simpler
and with no trust needed, but a template can only rename, not convert a file;
the freedom of a command was preferred.

- Run by the sync that moves a layer from one release to a later one, those
  above the old release and up to the new one, by version. None at the first
  sync, nor without a release on both sides (a local folder, a branch, a
  commit): as Copier, which needs tags.
- Rendered with the answers; run at the project's root in the system's shell
  (`sh -c`, `cmd /C`), with `TPL3K_VERSION_FROM` and `TPL3K_VERSION_TO`.
- Trust: `--trust`, or a prefix of the source in `trusted_sources` of
  `~/.config/tpl3k/config.toml` (`$XDG_CONFIG_HOME` when set, on every system).
  Else refused before anything runs or is written, with the commands shown:
  a migration skipped would leave the project half moved. The same trust will
  do for hooks (#160).
- A file a `before` command moved, same content, to a path the new release
  generates: its lock entry takes that path's source, so the plan follows it
  as a move by hand (#112) and the 3-way merge keeps the local changes. Else
  it would be a new file, and a conflict.
- A failing command stops the sync: before, no file written, but the commands
  before it ran, so the manifest edited by `upgrade` stays and
  `tpl3k sync` runs them again (they must be safe to run twice, as Copier
  asks); after, the files and the lock are written, the commands left are
  listed. With conflicts, the `after` commands wait, listed: they would read
  the markers. Only the layers being synced (`sync <name>`) run theirs.
  `diff` lists the commands and never runs them, nor does `check`.
- The trusted prefix is matched on the `src` without `git+`; a `src` with a
  `..` or `.` segment, or `%2e`, is never trusted by the list: Git resolves
  them, and could fetch outside the prefix.

### Messages (#168)

`message_after_generate` and `message_after_upgrade` in `[template]`, as
Copier's `_message_after_copy` and `_message_after_update`: rendered with the
answers, printed at the end of the sync (also with conflicts). Text needs no
trust, unlike a hook running `echo`; its control characters are dropped, so
that it cannot drive the terminal. Upgrade: the layer's locked commit
changed, even with no file changed (a local folder has none: never). Printed
also after a failed command. Rendered only by a sync, so `diff` and `check`
never fail on one. No message before a sync: the plan already shows what it does.

### Hooks (#160)

`[[hooks]]`, as Copier's `_tasks`: a `command`, an optional `when`, and `on`,
`"sync"` (default) or `"generate"` (the layer's first sync only).

- After a sync that changes a file of the layer (written, merged, moved,
  deleted, its mode), or its first one. Copier runs its tasks at every
  update; here a sync that changes nothing runs none, so that `tpl3k sync`
  stays cheap to run again.
- In order, layer by layer, after the migrations' `after` commands, with the
  same shell, trust, conflict and failure rules; `TPL3K_LAYER` and
  `TPL3K_FIRST` in their environment.
- Trust is checked once the plan says which hooks run: a sync that runs none
  needs none. When migrations run, every hook that may run is checked first
  with them: no refusal once a `before` command changed the project.
- The first sync of a layer, or of another template under its name (its
  `src` or `path` changed): `on = "generate"` hooks run, `TPL3K_FIRST` is `true`.

## Code

Two crates:

- `crates/tpl3k-core`: pure, no file, process or terminal. Files in memory
  (`Tree`) come in, values come out, so the merge logic is tested without a
  disk.
  - `model/`: the manifest, the template, the lock.
  - `resolve.rs`: the answers and which version a layer asks for.
  - `render.rs`: a template and its answers to a `Tree`.
  - `plan.rs`: the layers put together, then compared with the lock and the
    project: a `Plan`, its `Action`s and the new lock.
  - `deep_merge.rs`: TOML and JSON.
- `crates/tpl3k`: the command. It reads the project and the templates (a
  folder, or Git in `git.rs`), asks the questions, prints the plan and is
  the only one to write.

Git is the `git` command, not a library (`gix`): the user's SSH keys and
credential helpers work as they are, and `tpl3k` asks for no credentials. Do
not write any in a source's URL: it goes as is into the manifest and the
lock, which are committed.

Tests: the logic in `tpl3k-core`, in memory, with random cases (`proptest`)
for the two promises that matter most, a second sync changes nothing and no
local change is lost; the command in `crates/tpl3k/tests`, on temporary
projects and Git repositories made from `examples/` and `tests/fixtures`.

The example templates (#261) are in this repository, `examples/`, and the
tests generate and upgrade a project from them: they follow each feature in the
same pull request. Before, two repositories of their own, behind tpl3k by a
release and not tested with it. The price: their versions are tpl3k's.

Security (#180): `mise run lint` also runs cargo-deny (RustSec advisories,
licenses, sources; `.config/deny.toml`) and zizmor (the workflows and
Dependabot), on every pull request; cargo-deny also weekly, so a
vulnerability published after a release fails a run. GitHub emails who last
changed the cron line, and turns the schedule off after 60 days without a
commit; no issue is opened automatically. A yanked crate is an error. cargo-deny alone: it holds cargo-audit's advisories.
Updates (#184): Renovate opens the version updates, run by
`mise run renovate:operate` in `operate.yml` with `.config/renovate.json`
(no GitHub app; the secret `RENOVATE_TOKEN`): the crates, the pinned actions and the tools of
`.mise/config.toml`, which Dependabot cannot read; weekly, a PR per kind
(majors apart), a version taken a week after its release; Renovate's own
security PRs off. Dependabot keeps only the security
updates (`open-pull-requests-limit: 0`), as soon as an advisory is out; the
repository's alerts and security updates are on. The `security` skill reviews tpl3k's own
rules (trust, paths, sandbox, terminal, secrets); the `review` skill runs it
when a pull request touches them.

Linters (#183), each a task of `mise run lint`: jactionlint (the
workflows' syntax and the shell of their `run:`; actionlint's maintained
fork, actionlint being deprecated in mise's registry; profile `correctness`,
zizmor does security), shellcheck (the tasks' scripts), gitleaks (secrets
in the whole history), committed (crate-ci, as typos;
`.config/committed.toml`: the PR title in CI, the squashed commit, else the
last commit's subject; in `lint.yml`, rerun when the title is edited; no
Node, unlike commitlint). `unsafe_code = "forbid"` for the workspace. No `!`
or `BREAKING CHANGE` before 1.0.0 is our rule, not a check: a breaking change
must stay possible after. Left for when needed:
cargo-shear, taplo, rumdl, lychee; trivy with a Docker image (#31).

## Templates

A template is a folder (a Git repository from #9 on): `.tpl3k/template.toml` and a
`template/` folder, rendered by `tpl3k-core` in memory, then written by the CLI.

```toml
[template]
name = "python"
min_tool_version = "0.3"   # this tpl3k version or later

[questions.project_name]
type = "string"            # string, int, bool, choice, multichoice, list, table
help = "Project name"
validate = "^[a-z][a-z0-9-]+$"   # regex, for a string

[questions.python_version]
type = "choice"
choices = ["3.11", "3.12", "3.13"]
default = "3.12"

[variables]                # never asked, in order, may use earlier values
package_name = "{{ project_name | replace('-', '_') }}"

[exports]                  # read by the later layers as layers.python.package_name
package_name = "{{ package_name }}"

[files."src/{{ package_name }}/cli.py"]   # source path without .j2
when = "{{ use_click }}"   # rendered only when this gives true (else false)
```

- Exports (#71): rendered after `[variables]`, they are in the context of
  the layers after this one as `layers.<name>.<key>`; a missing or later
  layer is an undefined value, so a render error before any write.
  `layers` is reserved. The lock keeps each layer's exports, so that a base
  rendered again from the lock sees what the earlier layers gave.

- Renamed names (#148): one list of old and new names (`RENAMED`,
  `crates/tpl3k-core/src/error.rs`), read when a template or the project's
  manifest has an unknown name: `[computed] is now [variables]`. One line
  per rename, no error of its own. An entry stays for a major version:
  a name renamed in 2.0.0 leaves the list in 3.0.0; those of the alpha in
  2.0.0. After 1.0.0, a rename is a breaking change, so the users who
  upgrade need the message more than during the alpha.
  Rejected: a message per rename (code to keep), no message at all (the
  error lists the new name, but not that it is the same thing).
- `[shared]` (#142): the project's answers shared by its layers. It was
  `[vars]`, a name too close to a template's `[variables]` for answers; a
  manifest with `[vars]` is refused with the new name (alpha). Rejected:
  `[answers]`, as each layer already has `answers`; `[shared_answers]`,
  long.
- Answers: the layer's `answers`, then `[shared]`, then the question's
  `default`, then a prompt. Without a terminal, a missing answer is an error;
  a `table` answer is never asked. Every answer is checked against its type,
  its `choices` and its `validate`; so are the defaults, when the template
  loads.
- `placeholder` and `multiline` on a `string` (#170), as Copier's: for the
  prompt only, the answer is the same text. `multiline` is inquire's editor
  prompt (`$VISUAL`, `$EDITOR`), `e` to open it.
- A choice's label (#169): `{ value = ..., label = "..." }` in `choices`,
  next to plain values, as Copier's mapping of labels to values. Each label
  is beside its value: no key to copy, so no typo, and a number keeps its
  value (a table keyed by the choice's text, tried first, needed `"3"` for
  `3` and turned `3.10` into `3.1`). Read once, the template keeps `choices`
  a list of values, as every check of an answer reads it, and the labels
  beside it. Two choices shown the same are an error.
- A large template splits `template.toml` into `.tpl3k/template.d/*.toml`
  (#129): the same tables but `[template]`, so that all that is about a tool
  is in one file. Read after `template.toml` in alphabetical order, the same
  from a folder and from Git; a key in two files is an error, never an
  override. Rejected: a list of files in `template.toml`, as Copier's
  `!include`: one more thing to write.
- `min_tool_version` is read alone, before the rest of `template.toml` and
  `template.d/` (#134): what a newer tpl3k added is not an unknown name for
  an older one, which says the version it needs. Without it, the error on an
  unknown name says both causes: a typo, or a newer feature.
- A question's `when` (#140): rendered with the answers of the questions
  before it (not `[variables]`, worked out after all of them). False: not
  asked, its default, or no variable at all, so that a file using it fails
  instead of rendering an empty text, as in Copier. An answer in the project
  or its `[shared]` is ignored but kept: the manifest is the user's.
- `[variables]` (#141): the values a template never asks, any TOML value;
  a text in it, also inside a list or a table, is rendered with the answers
  and the variables before it. It replaced `[computed]`, which took only
  texts (`port = 8080` was an error); `[computed]` is refused with the new
  name, as the project is in alpha. Rejected: a second table next to
  `[computed]` (two tables for nearly the same thing), and `[computed]`
  taking any value (a wrong name for a plain value).
- `[[checks]]` (#122): answers that cannot go together, each with a `when`
  and an `error`, rendered after `[variables]` and before any write. All the
  errors of a layer are shown at once; the questions just asked are asked
  again. A check says what is wrong (`when` true: refused), so that `when`
  means "applies" here too. Only the manifest's answers are checked, not a
  base rendered again from the lock: after `sync <name>`, it can pair the
  new exports of a layer with the old answers of another.
- A text that is only `{{ expr }}` (a variable, a `when`) is evaluated
  as an expression and keeps its type: a variable's `false` stays false. Any
  other text renders to a string. `when` must give true or false, and each
  `[files]` key must name a file, or be a glob that can match one.
- A glob in a template's `[files]` (#124) matches the generated path, as in
  the project's manifest: a source path holds `{% if %}` and `{{ }}`, and
  braces mean something in a glob. Only for `strategy` and `lists`: `when`
  and `for` decide whether and where the file is generated. Among the
  template's rules, the last that matches and sets the field wins, an exact
  path or not. What a glob matches depends on the answers, so the check for
  typos only refuses one that no source path can give: it compares what is
  certain, a name's text before its first tag and after its last.
- Only `.j2` files go through minijinja, which drops the suffix; the others
  are copied as is, so the `{{ }}` of GitLab CI or Helm need no escaping.
  File and folder names are always rendered.
- The engine is sandboxed: no environment, undefined variables are errors.
  The output is deterministic: a Git layer's base is rendered again from the
  lock.
- `{% include %}` and `{% import %}` (#123) read only the template's
  `.tpl3k/includes/`, by their path in it, from the files already read in
  memory with the rest of the template, from the same commit. The loader is a
  lookup in that map: no disk, so no user file, no `..` or absolute path, not
  the template's own `template/`; a part that includes itself is an error
  (MiniJinja's depth limit). A `.tpl3k` or `.tpl3k/includes` that is a
  link is refused, from Git or a folder: it would read elsewhere. A file that
  is not UTF-8 (a `.DS_Store`) is left out. The parts are never generated. No auto-escape:
  MiniJinja would quote what an included `.yml` or `.json` prints, by its
  name.
- Filters and methods (#119): MiniJinja's, `urlencode`, and Python's
  methods (`minijinja-contrib`'s `pycompat`, no other feature): a fixed set
  that follows tpl3k's version (`min_tool_version`). `tojson` and `urlencode`
  refuse an undefined value, as the rest does. Never `random` nor the date (a
  base renders again the same), nor plugins (#174).
- A rendered path is relative, `/` separated, without `.`, `..`, empty parts
  (a name an `{% if %}` empties is skipped instead, #91),
  `\` or `:`, and is not under tpl3k's own `.tpl3k/`; two files rendering to one path, or a file to the folder of
  another, are an error.
- The executable bit is kept; symlinks are refused.
- A template is tried with `init` in a scratch folder: `render <src> <dest>`
  (a rendering without manifest nor lock) was removed by #237, `init` does the
  same with the screen, and a `sync` then shows the template's changes.

## Sync

`tpl3k sync` brings the project in line with `.tpl3k/project.toml`. `tpl3k-core` plans
(pure), the CLI shows the plan (`diff`) or applies it.

- `init` and `add` take `--answer <key>=<value>` (`-a`, repeatable) and
  `--answers-file <toml>` (#167), Copier's `--data` and `--data-file` named
  after what they hold, the answers (`--var` would mean `[variables]`,
  `--set` the command `set` then, removed by #210): the new
  layer's answers, written in the manifest before the first sync, read as
  TOML (`8080` an integer, `true` a boolean), else as text; `--answer` wins over the file. `--no-input`
  there too (#237), as on `sync` and `upgrade`: without a terminal nothing is
  asked already, but one flag everywhere a question can be asked is simpler. No `--defaults`: a question
  with a default is never asked. An answer no question takes is kept, as
  in the manifest.
  `init` takes several templates (#217), the layers in that order, one
  screen: `<layer>.<key>` (a table named as the layer in a file) is that
  layer's answer, a key without a prefix goes to `[shared]` with several
  templates (the layer's with one). The prefix counts only when it names one
  of the command's layers, so a question whose name holds a dot still works.
  The user preferred the prefix, `[shared]` is the simpler default: both.

- `.tpl3k/project.lock` (written by the tool, committed) holds what the last sync
  applied: each layer with its answers (defaults included), each generated
  file with its owner, strategy, source path, the hash of the template's
  rendering (the base of the next sync), its executable bit and whether a
  conflict is open.
- The template changing a file's executable bit is a change of the file: the
  bit is set on the local file (`chmod`), even when its content stays. The
  local file's own bit is not tracked; on Windows, `chmod` does nothing.
- The base's content is kept in the project's cache (`.tpl3k/cache/`, ignored
  by Git), named by its hash: see the decision below.
- Per file, base (lock), target (new rendering) and local:

  | Case | Action |
  | --- | --- |
  | new, no local file | write |
  | new, local file equal | track it |
  | new, local file different | merged with an empty base: conflict markers (`create-only`: tracked as is; `overwrite`: replaced) |
  | local = base | write the target |
  | target = base, or local = target | nothing |
  | changed on both sides | 3-way merge; `overwrite` writes |
  | deleted locally | kept deleted, said once; `sync --restore <path>` writes it again |
  | no longer rendered | deleted if local = base, else kept and no longer tracked |

- An answer that changes a file's path moves it (#112): the lock's source
  path and layers say it is the same file. The local file goes to its new
  path, then the table applies there, with the old base; a deleted file
  stays deleted. Only when it is certain: one path gone and one new for that
  source, nothing at the new path, no conflict left without markers (its
  `.tpl3k-new` is next to it), and no loop (an item replaced by another is
  another file). A change of case alone, also by the template, is always a
  move: macOS and Windows have one file under both names. Else the new file is written and the old one, when
  changed, kept. The user's own files in the old folder stay there. Moved by
  hand before the sync, or by a sync that was interrupted: the same.
- The merge (`diffy`, the same output as `git merge-file`) works on LF line
  endings and gives back the local file's (CRLF if it has any, else LF). Overlapping changes
  are written between `<<<<<<< local` and `>>>>>>> template` markers. A
  binary file changed on both sides is kept; the template's version goes to
  `<file>.tpl3k-new`. Either way the conflict stays open in the lock, and
  `sync` exits with code `2`.
- Markers never nest (#100): a file that still has them is left as it is
  when a new version conflicts again, and so is its lock entry. The sync
  after the fix merges that version; from a fresh clone it has no base, as
  the lock's commit has moved on: fix conflicts before the next upgrade. A version that merges cleanly
  around the markers is written. Rejected: refusing the whole sync, as
  `git merge` does (one file would block the others).
- Strategies: `merge` (default), `overwrite`, `create-only` (written once,
  never updated), `ignore`. The template sets them per source
  file; the project's `[files."<glob>"]` rules win, the last match first.
- A `create-only` file no longer rendered goes like any other (#120): deleted
  if unchanged, else kept with a message. Only a known
  rendering of the template is deleted: one that was there before tpl3k, with
  its own content, is kept, and so is any when the rendering is not in the
  cache (a fresh clone).
  Before, it stayed without a word, and what reads it (mise, a CI) went on.
- Every write goes to a temporary file renamed over the target; the lock is
  written last and only when it changed: an interrupted sync can be run
  again, and a second sync writes nothing.
- The lock's paths are checked like rendered ones: a lock cannot make sync
  touch a file outside the project.
- Answers given at a prompt are saved in the layer's `answers`, so the next
  sync does not ask again; `--no-input` never asks.
- `tpl3k status` reads only the lock and the project: each generated file is
  `unchanged`, `changed`, `deleted` or in `conflict`.
- `tpl3k diff [<path>]` renders and plans as a sync, then shows the unified
  diff of what would be written or deleted, and the commands a sync would
  run. It replaced `sync --dry-run` (#237): one way to preview.
- A conflict is closed once no line is a conflict marker and
  `<path>.tpl3k-new` is gone, seen when the lock is read (`status`, `check`,
  `sync`, which writes the lock). The command `resolve` that closed it was
  removed (#237): a step that Git needs (`git add`) and tpl3k does not, the
  fixed file is enough. `check` reports the lock as drift until a sync
  records it.
- `tpl3k check` (for CI) never asks; it exits with code `3` when a sync would
  change something (a file or the lock) or a conflict is open.
- `--format json` for `status`, `outdated` and `check`, an option of those
  three only (#237): global, it was shown in every command's help.
- Exit codes: `0` success, `1` error, `2` conflicts to fix, `3` drift.
- Several layers (#70): each is rendered in the manifest's order with its
  own answers, version and lock entry, then the renderings are put
  together into one target, merged with the project file by file. A path
  two layers render is settled by `owner` (#67); a layer removed from the
  manifest goes like a file no longer rendered: its unchanged files
  deleted, the changed ones kept and reported.
- `sync <name>` (`sync --layer <name>` before #237, named as `upgrade
  <name>` and `remove <name>` are) still renders every layer, so a collision is found,
  but writes only that layer's files; the other layers' files and lock
  entries stay as they were.
  `--restore` with it stays in that layer: a deleted file of another one is an
  error that gives the command for its layer (#82), not restored anyway, which
  would mix the two options.
  A layer left out can still ask its missing answers at a prompt, saved in the
  manifest (#80): rendering it needs them, and the next full sync does not ask
  again (but for a secret, never saved). Rejected: failing there, which stops
  a sync where nothing is wrong; not saving them, which asks again each time.

- A project that already exists needs no option (#109): its files have no
  base, so the "new" rows of the table apply. Rejected: `init --adopt`, a
  second way to do the same.
- Starting over needs no command either (#172): without the lock, the same
  rows apply. Rejected: Copier's `recopy`.

## Git sources

- `src = "git+<url>"` (any URL or path `git` takes; `https://…` and
  `ssh://…` work without the prefix). The `git` command does the work: its
  SSH keys and credential helpers apply. The URL comes after `--`: a
  manifest's `git+--upload-pack=<command>` would otherwise run the command
  on `sync`, without trust.
- `gh:<owner>/<repo>` and `gl:<group>/<project>` on `init` and `add` (#171),
  as Copier's: expanded to `https://github.com/<owner>/<repo>.git` there, so the manifest
  keeps the full URL. One form of each source: `trusted_sources`, the cache
  and a review see the URL; a manifest's `gh:` stays a local path. Not a
  hostname of one's own (a company's GitLab): its URL is as short.
- Several templates in one repository (#257): `path`, the template's folder in
  `src`, everything read under it; `<src>//<path>` on the command line, as
  Terraform's modules. Two keys in the manifest and the lock, so that `src`
  stays a URL that Git and Renovate take. In the lock `path` comes after
  `commit`: Renovate's pattern reads `name`, `src`, `resolved_version` in a
  row. The versions are the repository's tags, shared; not tags per template
  (`python-1.2.0`), until someone needs them. A repository is fetched once per
  command. `trusted_sources` can also name a folder, `<src>//<folder>`, by
  whole parts: `//base` is not `//base-evil`.
- What the layer asks for: `version` (a tag, `v` prefix optional either
  way, else a semver range against the `[v]X.Y.Z` tags; a bare `X.Y.Z` is
  that version only, not `^X.Y.Z`), `branch` or `rev`, one of the three. No
  constraint: the highest release tag, else the default branch.
- A relative source is read from the project's root. Messages never show
  credentials written in a URL.
- `init` from a Git template resolved to a release writes `version =
  "^X.Y.Z"`, as `cargo add` does: `upgrade` then keeps compatible versions
  (the same major; the same minor for 0.x).
- A layer's first generation (`init`, `add`, its first `sync`) asks, in a
  terminal, every question, its default filled in, as Copier does (#195);
  only an answer that differs from the default goes to the manifest, so that
  a default stays the template's and is not frozen in the project. Later
  syncs ask only a new question without a default. Without a terminal or
  with `--no-input`, the defaults. Ctrl-C stops tpl3k (a default is not
  taken in silence). At first (#121) a question with a default was never
  asked: a first-time user saw no prompt. Rejected: `--ask-all`, which only
  helps those who know it. Those questions are in one ratatui screen (#201,
  part of #200), the same on Linux, macOS and Windows: a table of every
  question with its default, its answer and whether it was seen; popups to
  type a text (`validate` checked before it closes), pick one or several
  choices, and type a list item by item; Cancel and Generate buttons, by ↓
  past the last row or a click (the mouse is captured: selecting text needs
  Shift in most terminals); Ctrl-S generates, Esc twice quits (#222). Every
  layer generated for the first time is in the same screen, one tab each
  (#206): `sync::prepare` reads every template first, then renders the
  layers in order; Tab, Shift-Tab, `[`, `]` or a click switch tabs, a layer with nothing to ask is marked `✓`. Generate
  checks every tab first; a `[[checks]]` refusal (which may use an earlier
  layer's exports) reopens the screen on that layer's tab, every answer
  typed kept, and an inquire prompt of another layer is not asked again.
  Two new layers that ask a question of the same name ask it in each tab,
  each layer keeping its own answer: simple and predictable; `[shared]`
  already shares a value on purpose. Rejected: asking it once and writing
  it in each layer, or in `[shared]` (#206). An update shows the new
  questions of a layer in the same screen (#208), a question with a default
  too (in a terminal only): an update is when the user discovers what the
  template gained. A question is new when the lock has no answer for it,
  the manifest and `[shared]` neither, and its `when` holds: also one a
  `when` hid until now, which must be answered then. The layer's other
  questions are given what a sync gives them (the template's default, else
  the lock's answer), not shown. A layer with none still has its tab, marked
  `✓`, which says there is nothing to answer beside the template's panel
  (#248); only the layers a sync leaves out (`sync <name>`) are dimmed. A
  `[[checks]]` refusal of an updated layer ends the sync with its error (the
  screen shows only the new questions, which may not be what it refuses);
  a new layer's reopens the screen on its tab.
  The screen opens with a templator3000 logo (#220): two lines of half blocks,
  as ratatui's own `RatatuiLogo`, the `0` square not to be read as the `O`.
  The mockups' block letters were left out because they rendered badly in a
  page; these are text in the terminal. Too narrow or too short for it: the
  title on one line, its letters spaced.
  Beside the questions, a panel shows the tab's template (#223): its name, its
  version (the lock's, then the new one, when it moves), its questions, its
  source; the table's columns fit their content. Under 100 columns, no panel.
  The template's name left the header, so the logo fits in 80 columns.
  In every terminal (#227): the screen is drawn in RGB, then its colours are
  mapped to what the terminal has (`COLORTERM`, `TERM`): the 256 colours'
  nearest (the popup a grey apart), or a fixed choice of the 16 for the
  theme's own, on black (the nearest one would make the selected row's
  violet black; a light terminal's background would hide the light text);
  `NO_COLOR`: none, a lit background in reverse video. Windows' terminals
  have RGB without saying so. A table under 60 columns: no DEFAULT nor TYPE.
  Themes (#229), `theme` in the user's config: `3000` (the default),
  `terminal` (the 16 named colours, the terminal's background and text
  colour: its own theme, light or dark, gives the screen its colours, as
  lazygit's or htop's) and `none` (also `NO_COLOR`, `--color never`;
  `--color always` wins over `NO_COLOR`, as a flag over the environment).
  A template's title and colours (#255), `[screen]`: the first layer that has
  one gives both. The user's `theme` wins over the colours, `3000` written
  too. A user's own theme, left out in #229, is the same file in
  `~/.config/tpl3k/themes/`: one format, once templates needed it. Ten
  colours by role, each optional; one that could not be read on its
  background is refused (a contrast under 2.5), so a light theme gives them
  all. Not in 16 colours: the fixed choice stays readable. The title in big
  letters when they fit and each is drawn, else plain; no control nor
  invisible character, and `tpl3k` kept on its right, as a template is not
  trusted to name the tool that asks. The
  theme is read and checked only when the screen opens: a mistake in it
  stops neither a sync that asks nothing nor a trust check.
  The keys (#222), the same everywhere: Esc never quits in one press (a
  second one does, any other key stays; Ctrl-C quits at once), in a popup it
  cancels (a list changed: after a second Esc, so that a stray one loses no
  item); Enter confirms, Ctrl-J (every terminal sends it), Alt-Enter or
  Shift-Enter (kitty's keyboard protocol, where the terminal has it) breaks a
  text's line; Tab and
  Shift-Tab change the layer (`[` `]` kept), the buttons are ↓ past the last
  row; Alt-↑↓ moves a list's item (`J` `K` kept, not shown), Tab keeps the
  list (Enter edits an item there). `j` `k` stay as ↓ ↑, not shown. The key
  line follows the mode, `r reset` in it with tabs too; a `?` help popup
  later, if the line gets too long.
  A text is typed with `ratatui-textarea` (#214), the ratatui organisation's
  continuation of `tui-textarea`, as the editing engine only: the popup draws
  its lines and cursor itself, in the screen's look. A cursor written by hand
  would be ~50 lines for one line, many more for several; the crate brings
  ↑↓ between lines, word moves and undo. A paste comes in one go (bracketed
  paste; without it, as keys): on one line for a text of one line, without
  control characters, a terminal would obey them once the answer is printed.
  To change answers, `upgrade` opens the screen on every layer it moves
  (#210), also without a new release, as `copier update` does: every
  question, filled in with what a sync gives it (the manifest's answer, else
  the template's default, else the lock's); those the lock answered are
  seen, the new ones not. What differs from the default or from the
  manifest's answer goes to the manifest, one put back to its default is
  removed from it (#212), so the project follows the template's again; a `[[checks]]` refusal reopens the
  screen. `[shared]` answers stay out: a same question in two tabs would
  write one value twice; they are changed in the manifest. `--no-input`
  skips the screen. `set` was removed then: in a terminal, `upgrade`; in a
  script, the manifest and `sync`. `sync` keeps the screen to the new
  questions: it runs after a `git pull`, in CI, after `add` and `remove`.
  Without a terminal, or for a refused answer of a layer the screen did not
  show, the prompts stay inquire's. `init` keeps its manifest in
  memory until the questions are answered (#204, #198): a cancel, even at a
  later prompt, writes nothing; another error writes the folder and the
  manifest, to fix and `tpl3k sync`. Its screen's first row is the
  project's folder: changed, the sync is planned again for it with the
  answers given (a relative local source is stored from that folder). A
  folder that already holds a manifest is refused. A local source is given
  whole to Git, so the folder need not exist before Generate. `init` and `add`
  also take `--no-sync` (#121): only the manifest is written, the questions as
  comments under `[layers.answers]`, so that a default stays the template's
  and is not frozen in the project. A question without a default is a comment
  too, marked `required`: `sync` asks it (not a table), or fails with
  `--no-input`.
  A secret question (#166), as Terraform's `sensitive` variables and
  `TF_VAR_<name>`: a `string` of one line, typed masked (dots in the screen,
  inquire's `Password` without it), never stored: not the manifest, the lock
  nor the cache (a file the secret changes, found by rendering again with a
  stand-in, is no base: a Git layer's base is rendered again from its locked
  commit with it; a changed secret or a folder template leaves none, a file
  changed on both sides is a conflict). An invalid secret is refused without
  its text; an `[exports]` value holding one is a warning. The lock shows the
  hash of such a file rendered with a stand-in, the real one is kept in
  `.tpl3k/cache/hidden.toml` and put back when the lock is read (#242): the
  plan never sees the difference. Without the table, a Git layer's base
  rebuilt from its locked commit is also rendered with the stand-in, which
  finds the real hash again. Not covered: a file several layers compose. Rejected: planning with the stand-in in the
  file (finding the secret's text back in a local file is fragile: short
  secrets, edits on its line, two layers with one name); and keeping no
  table at all: without the old file's hash, a changed secret cannot be told
  from a local edit, the file would keep the old secret (`--restore` by
  hand). The table holds no more than the file next to it. Each sync takes it from
  `TPL3K_SECRET_<NAME>` (a character a shell cannot write as `_`), else asks it
  in a terminal (once per run: `init` in another folder), else stops: its default
  never stands in, it would replace what it rendered. The prefix is fixed: a
  template cannot read another variable (`AWS_SECRET_ACCESS_KEY`). Refused as
  an `--answer` or in the manifest (committed, the shell's history). Rejected:
  kept in the cache (a third copy on disk, in Docker contexts and backups);
  Copier's default when unknown; `TPL3K_ANSWER_<NAME>` for every question, a
  second way to do what `--answer` does (which closes #161: `-a name=$VAR`).
  Encrypted files (Ansible Vault, SOPS): #241.
  Tables with fields and lists of tables (#232, points 7 and 8 of #200): a
  `table` or a `list` with `fields`, each a question, checked as one (a
  field's default fills a gap in an answer; a key of no field is refused).
  One level only: a field is no table, has no fields and no `when`, enough
  for a database or a list of services, until a template needs more. In the
  screen, the fields are a form of their own in a popup, the same table and
  keys, Tab or Done to keep it, Esc to drop it (at once: a few fields, unlike
  a list's items); a list's items are rows, as a list's, Enter opening one.
  Without the screen, inquire asks each field, `name.field`, and for a list,
  "add item n?" before each. A table without fields stays never asked;
  editing its free keys is #233.
  These comments stay with their layer: `add` writes
  at the end of the manifest, a prompt or the screen puts the answer in place of
  its comment, `remove` takes the layer's commented answers with it and
  leaves the other comments.
- The lock pins it (`resolved_version`, `commit`): `sync` keeps the locked
  commit while it answers the manifest, and fetches only when the manifest
  asks for something else or the commit is missing. Moving within the range
  is `upgrade`'s job.
- One bare repository per project and source in the user's cache,
  `~/.cache/tpl3k/git/<id>` (`$XDG_CACHE_HOME` when set, on every system),
  never in the project: a bare repository a cloned project brings would run
  its hooks and config (`core.sshCommand`, `url.*.insteadOf`) on the fetch,
  without trust. The id hashes the URL, or for a path the folder it names
  (canonical): a relative path is another repository from another project.
  A relative `XDG_CACHE_HOME` is ignored (XDG says so; it would name a
  folder of the project). No home: an error, not `/tmp`, which other users
  can write. Git 2.30 or newer, for `--end-of-options`. Only the `https`,
  `http`, `ssh`, `git` and `file` transports, whatever the config says: `ext::`
  and `<helper>::` run a program with an address the manifest chose. The
  template is read at the commit (`git ls-tree`, `git cat-file`), no
  checkout. A file's executable bit is its Git mode (`100755`).
- A missing merge base is rendered again from the locked commit with the
  locked answers.
- `tpl3k outdated` lists the Git layers behind: the locked version, the one
  `upgrade` gives (within the manifest's range) and the newest release
  (`--format json` too). A branch layer compares commits; a rev never moves.
- `tpl3k upgrade [<name>]` resolves the layers again within the manifest,
  past the lock, then syncs. `--latest` first writes the newest release in
  `version`: `^X.Y.Z`, or `X.Y.Z` when the old `version` was a bare version,
  its comment kept.
- `--offline` never fetches: what the cache lacks is an error.
- `--verbose` prints each `git` command.

## Decisions

### Every tpl3k file in .tpl3k/ (#32)

A project keeps `.tpl3k/project.toml` and `.tpl3k/project.lock`, a template
`.tpl3k/template.toml` (its files stay in `template/`): one folder, the same in
both, and in it the names say what they are. `--project <dir>` (default `.`)
names the project.

- `.tpl3k/.gitignore` ignores only the local folders, `/cache/` and `/git/`
  (an old `*` is replaced):
  the manifest and the lock are committed. Deleting all of `.tpl3k/` loses
  them; delete `cache/` or `git/` only.
- A template that is itself a tpl3k project holds both files side by side.
- Rendered paths may not write under `.tpl3k/`.
- Rejected: `tpl3k.toml` and `tpl3k.lock` at the root with
  `tpl3k-template.toml` (visible, as `Cargo.toml`), for one place in projects
  and templates alike.

### The name: templator3000, command tpl3k (#2)

The project is templator3000; its command, and the crate that holds it, is
`tpl3k`.

- Everything people type is `tpl3k`: the command, the crates, the PyPI
  package (#34) and the repository (`pa-decarvalho/tpl3k`, renamed from
  `templator3000` in #50, before the trusted publishers that name it).
  templator3000 is the name shown: the banner, the title.

- Checked free in December 2026: crates.io (`tpl3k`, `tpl3k-core`,
  `templator3000`), Homebrew, mise and aqua registries, Linux distributions
  (Repology), no `tpl3k` command elsewhere. `sh1njure/templator3000` on
  GitHub is an unrelated price-file web page.
- The binary's crate is `tpl3k` (was `tpl3k-cli`), so that
  `cargo install tpl3k` works once published, as ripgrep's `ripgrep`.

### Distribution (#2)

From the first release: binaries for Linux, macOS and Windows on the GitHub
releases, installed with mise (`github:pa-decarvalho/tpl3k`), the
`tpl3k` crate on crates.io (which also holds the name), and wheels on PyPI.
The work is in #11.

- Stages: lint and test on pull requests, build on the release one, release
  on main (Releasaurus tags `X.Y.Z`), build and publish on the tag
  (`publish.yml`). Releasaurus must push with
  `RELEASAURUS_GITHUB_TOKEN`: a tag made with the workflow token starts no
  workflow.
- The binaries (`tpl3k-<target>.tar.gz`, `.zip` on Windows, each with its
  `.sha256`) are made by `mise run build` and uploaded by `mise run publish`.
  Linux binaries are static (musl), whatever the distribution's glibc.
  The Mac binaries and wheels are built on `macos-latest`, both targets
  from its arm64, as ripgrep and uv do (#157). GitHub sometimes gives no
  macOS runner in time (0.11.1 took three attempts): `retry.yml` reruns once
  a tag's publication, or the release pull request's build, whose build was
  cancelled; the end of that attempt starts it again, three attempts at most
  (#259). Before, it looped in one job, as a rerun asked with the workflow
  token was thought to start no workflow: it does, so several ran at once.
  The publish tasks skip what a registry already has. Not a run cancelled by
  hand (it ends `cancelled`, not `failure`), nor a build that failed, nor a
  run that is not its branch's last: it would cancel the newer one. The x86_64
  binary is started under Rosetta. Rejected: building them on Linux with
  zig (cargo-zigbuild, `maturin --zig`, tested in #157), two more tools and
  a binary never started on a Mac before it is published.
- Pull requests only lint and test, on Linux and Windows. Not on macOS
  (#133, #157): GitHub often has no macOS runner, the maintainer runs
  `mise run test` on a Mac before every pull request, no test has failed
  there only, and Windows finds the bugs of case too. A macOS-only bug from
  a contributor without a Mac shows at the maintainer's next test run.
  `test`, the required check, waits for both. Rejected: Linux alone on
  ordinary pull requests, as a Windows bug would show only on the release
  one, among several merged changes.
- The release pull request also builds for every platform (#131), so a build
  that breaks is seen before the tag. It also builds the documentation site,
  like the binaries (`zensical:build`); the tag deploys that build (#150).
  `build`, a required check that runs on every pull request, is red when a
  build failed, green when they passed, or did not run on an ordinary pull
  request: auto-merge waits for them. The site is no longer checked on
  ordinary pull requests. A release pull request's build that got no runner is run again by hand. Releasaurus
  updates the release pull request after every merge, also for the commits
  it leaves out of the changelog. Rejected: building on every pull request.
  Their tests compile the same code, but not the musl and
  ARM binaries, the release profile, the wheels and the archives: such a
  break, rare, is found on the release pull request.
- crates.io refuses path-only dependencies: `tpl3k-core` is published
  too, and `tpl3k` depends on it with a `version` (Releasaurus bumps it).
  `mise run cargo:publish`, after the binaries, publishes `tpl3k-core` then `tpl3k`, skipping a version
  already there, so a rerun finishes a partial publish. No token: crates.io's
  trusted publishing (#41), from the `cargo` job.
- One publishing job per registry (#58): `github`, then `cargo`, and `pypi`.
  They wait for `build` (#155): nothing is published unless the binaries
  and the site were both built.
  Only `github` can write to the repository. `cargo` and `pypi` each run in
  a GitHub environment (`crates-io`, `pypi`) that the registry's trusted
  publisher requires: trusted publishing checks the workflow, not the job,
  so without it the crates' build scripts, run by `cargo publish`, could get
  a PyPI token.
- PyPI as uv and ruff: maturin with `bindings = "bin"` wraps the binary in
  one wheel per platform, no Python code. Copier's users already have pip,
  pipx or uv: `uvx tpl3k` runs it with nothing else to install.
  `mise run maturin:build` makes them next to the archives (a musl wheel is
  tagged manylinux and musllinux: the static binary runs on both), and
  `uv:publish` uploads them through PyPI's trusted publishing, no token
  (`uv publish`: `maturin upload` is deprecated, #55); a wheel already on
  PyPI is skipped by name, so a rerun on the tag finishes a partial upload.
- The documentation site (#61): Zensical, `zensical.toml` and the pages in
  `docs/`, as brigade's. `mise run zensical:build` builds it (`--strict`: a
  broken link fails), on the release pull request since #150; `publish.yml`
  deploys it to GitHub Pages on each tag, after the
  registries, so it shows the released version. The `github-pages`
  environment allows the `*.*.*` tags (by default, only the default branch).
- The GIFs of `tpl3k` at work (#225), in the README and the docs: made by
  VHS from scripts, `docs/assets/*.tape`, with `mise run vhs:demo` (the
  tpl3k of the checkout), so a new screen is one command from new GIFs.
  ttyd, which VHS needs, has no macOS build in mise: Homebrew there. Not a
  workflow that remakes them at each release: it would need write rights.
- Later, only when someone asks (#31): a Homebrew tap, an aqua registry
  entry, install scripts, npm, winget, scoop, conda-forge, Docker.

### The generated folder is template/ (#98)

A template's `template/` folder is what it generates; `folder` in
`[template]` names another one. It was `files/`, which did not say whose
files.

- `template/` is the usual name in Copier's templates. `folder`, under
  `[template]`, reads as the template's folder; rejected: `subdirectory`
  (Copier's word, long), `root` (the repository's?), `source` (a layer's
  `src`).
- A path inside the repository, never its root: the template's own README
  and CI would land in every project.
- No folder, or an empty one, is an error: an empty template would delete
  the project's files.
- `files/` is not read any more: few templates exist, and one name is
  simpler than a fallback. A release that has it needs
  `folder = "files"`, or an older tpl3k; its merge bases come from the
  cache only.

### The merge base lives in a cache (#8)

The lock keeps only the base's hash; its content is stored at each sync in
`.tpl3k/cache/<hash>`, in the project. `.tpl3k/.gitignore` (`/cache/`)
keeps it out of Git, as `.ruff_cache` or `.pytest_cache` do.

- Rendering the locked commit again with the locked answers, as first
  planned, needs a Git source: a local folder template has no history, its
  old version is gone. The cache works for both.
- In the project rather than in `~/.cache`: no home folder needed (CI
  containers), the cache goes with the project, no dependency to find it.
  The bases are only data; the Git repositories, which git runs code from,
  moved to `~/.cache` (#180): a Git source needs a home folder.
- Missing base (another machine, fresh clone, `git clean -fdX`): a Git
  source renders it again from the locked commit; a local folder cannot, the
  file is merged with an empty base and every difference is a conflict to
  sort once.
- Rejected: storing the bases in the project (`.tpl3k/base/`), every
  generated file twice in the repository for a rare case.

### Template manifest in TOML (#3)

A template is described by `.tpl3k/template.toml`, not YAML.

- One format for the three files: `project.toml`, `template.toml`,
  `project.lock`; one parser (`toml`, `toml_edit`).
- No YAML pitfalls (implicit types, `no` read as false).
- Being close to `copier.yml` does not matter: compatibility with Copier is a
  v1 non-goal.

### tpl3k writes into the manifest (#4)

`init` and `add` edit `.tpl3k/project.toml` themselves, with `toml_edit`.

- The human still owns the file: they edit it by hand and commit it.
- An edit changes only the keys it targets: comments, order and formatting of
  everything else are kept, checked by a round-trip test.
- Printing a block to paste was rejected: `add` asks the template's questions
  anyway, and copying answers by hand is error-prone.
- `add` and `remove` (#72) edit the manifest, then sync, as `upgrade`
  does. A sync that fails before writing anything (a bad answer, a
  collision) puts the manifest back; one stopped while writing, or at a
  prompt, leaves the edited manifest, and `tpl3k sync` finishes it. `remove` deletes the unchanged files through the sync.
  `--answer`'s value is read as TOML (`true`, `3`, `["a"]`), else as text; a float
  stays text, since `3.13` is mostly a choice. A `float` question (#199)
  takes it: a `float`'s answer that is a whole number, or a number as text,
  is made a float when it is resolved (`resolve::normalize`), so `1` and
  `"0.5"` work as Copier's would; `nan` and `inf`, which TOML allows, are
  refused. The manifest keeps the answer as written (`ratio = "0.5"` from
  `--answer`). No `--no-sync` until someone asks.

### Two layers on one file: the project names its owner (#67)

A path rendered by two layers is an error before any write, naming both
layers, unless both give it `append` or `deep-merge`, the strategies made
to share a file; layers giving it different strategies are an error too,
unless the project's `[files]` sets one. The project settles it in its
manifest:

```toml
[files.".editorconfig"]
owner = "python"   # only this layer writes it; the others' rendering is dropped
```

- An `owner` naming a layer that does not exist, or that does not render a
  path several layers render, is an error. On a path named exactly that only
  another layer renders, a warning: the sync goes on, that layer writes it
  (#81: a `when` the user switches must not break the sync, the warning keeps
  a typo visible). On a glob, it settles only the matched paths that
  several layers render. On an `append` or `deep-merge` file, it gives the
  file to that layer alone instead of sharing it.
- The project decides, not a template: a template does not know which
  others it will be combined with.
- The lock's `owners` holds that layer; for an `append` or `deep-merge`
  file, every layer that renders it. `status` shows them.
- A shared file's merge base is the composed file: the lock's hash and the
  cached base are those of the layers' renderings put together.
- Not in the cache (a fresh clone), it is put together again from the locked
  commits, and used only when its hash is the lock's (#99). The lock does not
  keep `lists`: the three modes are tried. Every owner must be a Git
  source; else it is merged with an empty base, as a local folder's file.
- Rejected: `strategy = "overwrite"` as "the last layer wins" (`overwrite`
  already means "the template's version replaces yours"); the last layer
  always winning, silently (a template upgrade could take a file over).

### append's markers are `#` comments (#68)

`append` writes each layer's block between `# >>> tpl3k:<layer> (managed, do
not edit inside)` and `# <<< tpl3k:<layer>`: the files it is meant for
(`.gitignore`, `.dockerignore`, `.env`; a `.gitlab-ci.yml` whose last key
is `include:`, each block a list of entries) all take `#`. Nothing is lost silently: a broken or missing marker is a
conflict to resolve, and the block of a layer removed or renamed is
deleted when unchanged, else kept and reported, as a file is. A `comment = "//"` key on the file comes when a template needs it.
Rejected for now: a comment syntax chosen by extension (a table to keep up,
surprising for an unknown one).

- How it merges (#73): not a 3-way merge of the whole file, where the
  user's lines right after the last block would conflict with any layer
  added or removed. The user's lines outside the blocks are kept as they
  are; each block is merged with its own base (the last composed file, in
  the cache); a new layer's block goes after the last block, or at the end
  of a file that has none (a `.gitignore` already there). When that file
  holds the layer's lines already, they become its block where they are
  (#109). Layers that give
  the file different strategies are an error unless the project sets one.

### Loops and conditions: in the names first, the config for the rest (#91)

A template repeats a file or a folder per item of a list, and skips one on a
condition, mostly in its names, so that the tree shows where each file goes:

```
template/services/{% for service in services %}{{ service }}{% endfor %}/main.py.j2
template/src/{% if use_click %}cli.py{% endif %}.j2
```

- A path segment that is exactly one `{% for X in Y %}…{% endfor %}` gives
  one segment per item, `X` bound in the body and in every file under it.
  This is tpl3k's own meaning: Copier renders the same name once, the items
  glued together. Two such segments in one path nest (every pair). A
  `{% for` that is not alone in its segment (a suffix, text around it) is
  an error, never glued items. Each item must render to one valid segment,
  or be skipped by an `{% if %}` inside: anything else is an error.
- A name is rendered after `.j2` is dropped; a segment that renders empty
  through an `{% if %}` skips its file, or for a folder everything under it,
  as Copier does. An empty value is still an error. Each segment is rendered
  alone: no tag across a `/`.
- `.tpl3k/template.toml` keeps what a name cannot carry well: `when` and
  `for` (`for = "X in Y"`, per file) with filters or comparisons, then
  `strategy` and `lists`. Windows forbids `| : " < > * ?` in file names, and
  a long expression is unreadable there. Their `[files]` key is the source
  path as written, `{% %}` included; a `for` both in a name and in the config of
  one file is an error.
- `for` takes Jinja's `A, B in Y` too, for a table's `items`. `Y` must give
  a list: a text would give one file per letter. A variable that hides an
  answer or another loop's is an error.
- Accepted: two ways to write one condition or loop. Rejected: names only
  (Windows, readability); config only (the tree no longer shows the
  repeated folder); a loop guessed from an unknown variable in a name (a
  typo would multiply files).

### deep-merge: lists per file, formatting of the first layer (#69)

- Lists: the template picks per file, `[files."pyproject.toml"] strategy =
  "deep-merge", lists = "union"` (`replace`, `extend` or `union`), default
  `replace`; the project can override it in its `[files]`. Layers giving
  one file different modes are an error, unless the project sets one.
  `extend`, not `append`: one word, one meaning, `append` being a strategy.
- Tables merged recursively; for one scalar, the last layer's value wins.
- A layer's rendering that does not parse: an error before any write,
  naming the layer and the path.
- TOML (`toml_edit`): the first layer's document is the base, its comments
  and key order kept; later layers' keys go at the end of their table.
- JSON (`serde_json`, `preserve_order`): two-space indentation, key order
  kept, first layer first. A new `tpl3k-core` dependency; the feature also
  orders the CLI's `--format json` output by insertion, to check then (#74).
- deep-merge composes the layers only: the composed file is then merged with
  the local one as text, three ways, like any file.
- Done in #74: a `.toml` or `.json` path only, else an error; a table a later
  layer adds gets one blank line above its header. `preserve_order` now
  orders the CLI's `--format json` objects as written (`outdated`: `name`,
  `current`, `wanted`, `latest`; `check`: `drift`, `conflicts`), no longer
  alphabetically: kept, it reads better. Under `sync <name>`, a shared
  deep-merge file is composed from every layer's current rendering: a
  layer's part cannot be taken back out of the composed file.
