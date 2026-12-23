# Write a template

A template is a Git repository, [a folder of
one](several-templates.md#several-templates-in-one-repository), or a local folder, with:

- `.tpl3k/template.toml`: its name, its questions, its variables and
  its per-file rules, in [several files](#several-files) for a large one;
- `template/`: what it generates, as it will be in the project. The rest of
  the repository (its README, its CI) stays out of the projects.

Its releases are its `X.Y.Z` tags (`v` optional). Full examples:
[examples](https://github.com/pa-decarvalho/tpl3k/tree/main/examples).

## The manifest

```toml
# .tpl3k/template.toml
[template]
name = "python"
min_tool_version = "0.3"   # this tpl3k version or later

[questions.project_name]
type = "string"
help = "Project name"
validate = "^[a-z][a-z0-9-]+$"   # a regex, for a string
default = "my-app"

[questions.python_version]
type = "choice"
choices = ["3.11", "3.12", "3.13"]
default = "3.12"

[questions.use_click]
type = "bool"
default = false

[variables]                # never asked, in order, may use earlier values
port = 8080                # any TOML value; a text may hold {{ }}, also in a list
package_name = "{{ project_name | replace('-', '_') }}"

[exports]                  # read by the layers after this one: layers.python.package_name
package_name = "{{ package_name }}"

[files."src/{{ package_name }}/cli.py"]   # the source path, without .j2
when = "{{ use_click }}"   # generated only when true
```

### Several files

A large template can put a part of it in the `.toml` files of
`.tpl3k/template.d/`, for example all that is about one tool:

```toml
# .tpl3k/template.d/helm.toml
[questions.helm_chart]
type = "string"
default = "chart"

[files."helm.yaml"]
strategy = "create-only"
```

They hold the same tables as `template.toml`, but `[template]`, which stays
there. They are read after it, in alphabetical order, as if they were one
file: a `[variables]` value can use those before it, and the last of the
`[files]` rules that match wins. The same question, value or rule in two
files is an error. Only the `.toml` files directly in the folder are read.

A `tpl3k` that does not know this folder ignores it without a word: set
`min_tool_version` to the release you write the template with.

## The generated folder

`template/` by default; another one with `folder`, a path inside the
repository:

```toml
[template]
name = "python"
folder = "src/skeleton"
```

It holds one file at least: a template with nothing to generate is an error.

### From `files/`

Before tpl3k 0.8, the folder was `files/`; 0.8 does not read it. To update a
template: rename the folder to `template/`, set `min_tool_version = "0.8"`
(an older tpl3k would find nothing to generate, and delete the project's
files) and release it.

In a project, `tpl3k upgrade` then moves to that release (`--latest` when it
is beyond the manifest's range). All its templates must have migrated. Run it
where `.tpl3k/cache/` still is, not in a fresh clone: the old release cannot
be rendered again, so your changes would conflict with the template's.

## Questions

| Type | Answer |
| --- | --- |
| `string` | text; `validate` is a regex it must match |
| `int` | a whole number |
| `float` | a number, `0.5`; a whole number is taken too, `1` as `1.0` (since tpl3k 0.16) |
| `bool` | `true` or `false` |
| `choice` | one of `choices` |
| `multichoice` | a list of `choices` |
| `list` | a list of texts |
| `table` | a TOML table: of its `fields`, asked; without, never asked: given in the project's manifest |

The defaults are checked as the answers are, when the template loads.

### An example, or several lines

Two options of a `string`, for the prompt only:

```toml
[questions.email]
type = "string"
placeholder = "jane@example.com"   # grey in the empty field: an example, not a default

[questions.description]
type = "string"
multiline = true                   # typed in the screen; at a later prompt, `e` opens $VISUAL or $EDITOR
```

A `placeholder` is never the answer: Enter on an empty field gives an empty
text. In the questions' screen, Ctrl-J (or Alt-Enter, Shift-Enter) in a
`multiline` text starts a new line and Enter ends it. A `multiline` answer holds line breaks (the editor's last one is
dropped): put it where they fit, or `{{ description | tojson }}` in a TOML or
JSON string. One or the other on a question, not both: the editor shows no
placeholder. A question with a `default` shows it filled in instead.
An older `tpl3k` refuses them: set `min_tool_version`.

### A secret

A password or a token, for a file Git ignores (`.env`, `.npmrc`):

```toml
[questions.db_password]
type = "string"
secret = true
default = ""
help = "The local database's password"
```

It is never stored: not in `.tpl3k/project.toml` nor the lock, which are
committed, nor in `.tpl3k/cache`. Each sync gets it from the environment
variable `TPL3K_SECRET_<NAME>` (`TPL3K_SECRET_DB_PASSWORD` here), else asks it
in a terminal, typed masked (its `default`, if any, with Enter alone).
Without a terminal (CI, `--no-input`) and without the variable, the sync
stops: its default never replaces it, as it would in the file it rendered.
`check`, `status` and `diff` render the templates too: a CI job that runs
them sets the variable from its own secrets. A name a shell cannot write is
written with `_`: `db-password` is `TPL3K_SECRET_DB_PASSWORD`.

```sh
export TPL3K_SECRET_DB_PASSWORD="$(op read op://dev/db/password)"
tpl3k sync
```

The template never chooses the variable: it reads only `TPL3K_SECRET_*`,
never the rest of your environment. A secret is never an `--answer` nor in
the manifest (`[shared]` included): refused, since both are kept in a file
Git commits (and the shell's history). A secret is a `string` of one line.
What a template writes with it, a file, an `[exports]` value (tpl3k warns:
the lock keeps it) or a hook's command, is the template's to keep private.

The lock does not show the hash of a file a secret changes, which could let
someone guess a weak secret: it shows the hash of that file rendered with a
stand-in. The real one stays on this machine (`.tpl3k/cache/hidden.toml`,
which Git ignores), for `status` and the next sync: a hash of the file, never
the secret, next to the file itself, which holds the secret in clear. With
it, a secret changed later rewrites a file you left untouched. Without it (a fresh clone), `status` sees
that file as changed locally; a sync finds the real hash again from a Git
template. A file several layers write together (`append`) still shows its
real hash.

The files a secret changes are not kept in `.tpl3k/cache`: to merge them, a
sync renders their last version again from the template's locked commit,
with the secret. A secret changed since, or a template in a folder rather
than Git, leaves no such version: a file changed both locally and by the
template is then a conflict (one changed only by the template is written).

### Labels of the choices

A choice written `{ value = ..., label = "..." }` is shown by its label in
the prompt; the manifest keeps the value:

```toml
[questions.ci]
type = "choice"
choices = [
  { value = "gitlab", label = "GitLab CI (recommended)" },
  { value = "github", label = "GitHub Actions" },
  "none",
]
```

A choice without a label shows its value. A table in `choices` is always
a labelled choice: `value`, not a table, and a `label` that is not empty.
Two choices shown the same are an error. `init --no-sync` shows the labels
next to the values.

Set `min_tool_version = "0.14"`: an older `tpl3k` takes the whole table as
the answer, without an error, and the files compare it with `"gitlab"` in
vain.

### Tables and lists of tables

A `table` with `fields` is asked field by field; each field is a question of
its own (`type`, `default`, `validate`, `help`, `choices`...), but a table,
`fields` or a `when`. The table's default is its fields' defaults:

```toml
[questions.db]
type = "table"
help = "The database"

[questions.db.fields.host]
type = "string"
default = "localhost"

[questions.db.fields.port]
type = "int"
default = 5432
```

A `list` with `fields` is a list of such tables, as many as the user adds:

```toml
[questions.services]
type = "list"
default = []

[questions.services.fields.name]
type = "string"
validate = "^[a-z]+$"

[questions.services.fields.port]
type = "int"
default = 8080
```

```jinja
{{ db.host }}:{{ db.port }}
{% for s in services %}{{ s.name }} on {{ s.port }}
{% endfor %}
```

In the questions' screen, Enter on the row opens the fields as a table of
their own, Tab when done; a list shows one row per item, `a` adds one, Enter
opens it. In the manifest, `db = { host = "localhost", port = 6543 }`; a
field left out takes its default. Set `min_tool_version = "0.16"`: an older
`tpl3k` refuses `fields`.

### A question only on a condition

```toml
[questions.use_docker]
type = "bool"

[questions.registry]
type = "string"
when = "{{ use_docker }}"   # the answers of the questions before it
```

When `when` gives `false`, the question is not asked: its value is its
default, and without one the variable does not exist, so using it is an
error. Write `{{ registry if use_docker else '' }}` in a file or a
`[variables]` value. An answer already in the project, or in its `[shared]`,
is ignored and left there: it is used again once the question is back.
`init --no-sync` shows the condition above the question.

### Answers that do not go together

`[[checks]]` refuses a combination of answers: when `when` gives `true`,
`tpl3k` shows `error` and generates nothing.

```toml
[[checks]]
when = "{{ 'zizmor' in tools and ci != 'github' }}"
error = "zizmor needs ci = \"github\", not {{ ci }}"
```

Both can use the answers, the `[variables]` and the earlier layers'
exports. All the errors of a template are shown together, and the questions
asked in the terminal are asked again. The template's own defaults are
checked only then, not when it loads: try it with them. A `tpl3k` too old to
know `[[checks]]` refuses the template.

In a project, answers that must change together are changed in
`.tpl3k/project.toml`, then `tpl3k sync`, or together in `tpl3k upgrade`'s
screen.

## The questions' screen

A template can give the screen its name and its colours. In `template.toml`,
or in a file of its own:

```toml
# .tpl3k/template.d/theme.toml
[screen]
title = "ACME PLATFORM"

[screen.colors]            # the ones to change; the others stay the default's
background = "#14141c"
popup = "#120a2c"
selection = "#2b1055"      # the selected row
text = "#eef1f6"
label = "#c9ced6"          # the questions' names
muted = "#8a90a0"          # the defaults, the help
accent = "#ff3d8b"         # the questions' frame, the current tab, the button
secondary = "#22d3c5"      # the popups' frame, the answers changed
highlight = "#ffd23f"      # the headers, the keys
error = "#ff5555"
```

These colours are the default's.

- The title is 40 characters at most: letters, digits, spaces and ASCII
  punctuation. It is in big letters when the terminal has the room and each
  character has one (`A` to `Z`, `0` to `9`, `-`, `.`), else in plain text.
  `tpl3k` stays on its right, with its version under it when the title is big.
- A text colour too close to `background`, `popup` or `selection` is an
  error: for a light theme, give them all. Checked as written: 256 colours
  round them, try yours with `TERM=xterm-256color COLORTERM=` too.
- With several templates, the first one that has a `[screen]` gives both.
- The user's `theme` wins over the colours
  ([getting started](getting-started.md)). They need 256 colours or more: a
  terminal of 16 keeps the default's.

The same file in `~/.config/tpl3k/themes/` is a user's theme. An older tpl3k
refuses a template with a `[screen]`, wherever it is: set `min_tool_version`
to the release you write the template with.

## Several layers

A project can stack templates. A question of the same name in several of
them gets one answer from the project's `[shared]`. A value one template
gives the others goes in its `[exports]`: the templates after it in the
project's manifest read it as `layers.<name>.<key>`, in files, paths,
`[variables]` and `when`. Reading a layer that is not before this one is an
error, before anything is written. `layers` is reserved: no question or
variable takes that name. A layer name with a `-` is read with
brackets: `layers["python-template"].package_name`. A template that reads
`layers` is tried in a project that has the layers before it.
A full example: [Several templates](several-templates.md).

## Files

- `.j2` files are rendered with [minijinja](https://github.com/mitsuhiko/minijinja)
  (Jinja2 syntax) and lose the suffix; the others are copied as is, so the
  `{{ }}` of a GitHub Actions or Helm file need no escaping.
- To write a list or a text with its quotes in a JSON, TOML or YAML file, use
  `tojson`: `run = {{ commands | tojson }}` gives `run = ["make", "echo \"ok\""]`.
  As in Jinja, `<`, `>`, `&` and `'` are written `\u003c`...: the same text
  once read. In TOML, not for a table: JSON's `{"a": 1}` is not TOML.
- The filters are [MiniJinja's](https://docs.rs/minijinja/latest/minijinja/filters/)
  (Jinja2's but `center`, `filesizeformat`, `forceescape`, `random`,
  `striptags`, `truncate`, `urlize`, `wordcount`, `wordwrap`, `xmlattr`), with
  `tojson` and `urlencode`. Python's methods work as in a Copier template:
  `{{ url.rstrip('/') }}`, `.startswith()`, `.split()`, `.items()`; as in
  Jinja2, `{{ cfg.get('port') }}` without such a key writes `None`: give it a
  default, `.get('port', 8080)`. Nothing
  that changes from one render to the next (`random`, today's date): a sync
  renders a file's last version again to merge it.
- File and folder names are always rendered: `src/{{ package_name }}/`.
- `[files."<source path>"]`: `when` (generated only when it gives true),
  `for` (see below) and `strategy` (see [Strategies](project.md#strategies)).
- `[files."<glob>"]`: `strategy` and `lists` for every generated path it
  matches, as `[files."config/*.toml"]` (`*` goes through folders too, as in
  the project's manifest). The last rule that matches wins: put the
  exceptions after. `when` and `for` need a source path, not a glob. A rule
  that can match no file is an error, as far as the names tell: what a
  `{{ }}` or an `{% else %}` gives is not known.
- The executable bit is kept; symlinks are refused. From Git, it is the
  file's mode in the commit (`100755`); from a local folder, the bit on
  the disk.
- On Windows, a file has no executable bit: record it in Git instead, and
  the template gives it from there.

  ```console
  git add --chmod=+x template/scripts/start.sh
  git commit -m "start.sh is executable"
  git ls-files -s template/scripts/start.sh   # 100755 …
  ```

  A local folder template read on Windows gives no executable file: test the
  bit in a project that reads the template from Git, at your branch (else the last tag, without your
  commit):

  ```toml
  # .tpl3k/project.toml of a test project
  [[layers]]
  src = "git+../my-template"
  branch = "main"
  ```

  A project generated on Windows does not keep the bit in its own commits
  yet ([#162](https://github.com/pa-decarvalho/tpl3k/issues/162)).

### One file or folder per item

A `{% for %}` as a file's or a folder's name gives one per item of a list:

```
template/services/{% for service in services %}{{ service }}{% endfor %}/main.py.j2
template/k8s/{% for env in envs %}{{ env }}.yaml{% endfor %}.j2
```

With `services = ["api", "web"]` and `envs = ["dev", "prod"]`:

```
services/api/main.py
services/web/main.py
k8s/dev.yaml
k8s/prod.yaml
```

- The variable (`service`) is also there in the file, in the names below the
  folder, and in the file's `when`.
- The loop is the whole name, an extension inside it; only `.j2` comes after.
  Two loops in one path give every pair.
- For a table, `{% for name, port in ports | items %}`.
- An item removed from the list is a file no longer generated: deleted, or
  kept when you changed it.
- An item that gives no valid name (empty, with a `/`), two that give the
  same one (upper and lower case are the same on macOS and Windows), or a
  variable whose name is already taken, is an error.

A name that an `{% if %}` leaves empty is skipped, with all that is under it
for a folder; in a loop, that item is:

```
template/{% if use_docs %}docs{% endif %}/index.md
```

Windows forbids `| : " < > * ?` in file names, and long names are hard to
read. With a filter or a comparison, write it in the manifest, per file:

```toml
[files."services/{{ service }}/main.py"]
for = "service in services | reject('eq', 'legacy')"
when = "{{ use_services }}"
```

The list is read before `when`, so it must exist even when `when` is false.
Each name between two `/` is rendered alone: a tag cannot start in one and
end in the next.

The engine is sandboxed: no environment variables, and an undefined variable
is an error. A value that is only `{{ expr }}` keeps its type: a variable's
`false` stays false.

### Parts several files share

A part written once, in `.tpl3k/includes/`, and used by several files with
`{% include %}`, or its macros with `{% import %}`:

```jinja
{# .tpl3k/includes/ci/setup.yml #}
      - uses: actions/checkout@v6
      - run: uv sync

{# .tpl3k/includes/jobs.j2 #}
{% macro job(name, command) %}
  {{ name }}:
    steps:
{% include "ci/setup.yml" %}
      - run: {{ command }}
{% endmacro %}

{# template/.github/workflows/ci.yml.j2 #}
{% import "jobs.j2" as jobs %}
jobs:
{{ jobs.job("test", "task test") }}
{{ jobs.job("lint", "task lint") }}
```

A part is named by its path in `.tpl3k/includes/`. It sees the same answers
and variables as the file that includes it, and is never generated itself.
Only these files can be included: nothing outside the template, nothing of
`template/`. A `tpl3k` older than 0.13 finds nothing to include there: set
`min_tool_version`. A part is a UTF-8 text file: another one, as a
`.DS_Store`, is left out.

`[variables]` replaces `[computed]`, which accepted only texts: a template
that still has `[computed]` is refused, with the new name.

## Try it

Generate a project from it in an empty scratch folder, its questions in the
screen (`--trust` when it has [hooks](#hooks) or [migrations](#migrations)):

```console
$ tpl3k init ./my-template --project /tmp/out
```

Change the template, then `tpl3k sync --project /tmp/out` shows the change
as a project would get it.

## Release it

Tag it `X.Y.Z` and push the tag: projects with a range that takes it see it
in `tpl3k outdated`, and get it with `tpl3k upgrade`.

### Messages

Text for the user, rendered with the answers and printed at the end of the
sync:

```toml
[template]
name = "python"
message_after_generate = """
Next: `uv sync`, then `task test`.
{% if use_docs %}The docs: `task docs`.{% endif %}
"""
message_after_upgrade = "Read CHANGELOG.md for what changed."
```

`message_after_generate`: after the layer's first sync (`init`, `add`, or a
new `src` or `path`). `message_after_upgrade`: after a sync that moved a Git layer to
another commit (`upgrade`, a new `version`), even when no file changed; never
for a local folder. Printed also when a migration or a hook failed. A message
is text, not code: it needs no [trust](#trust), and its control characters
are dropped. Empty once rendered: nothing printed.

A `tpl3k` older than messages refuses the template ("unknown field"): set
`min_tool_version`.

### Migrations

A release that renames or moves things can carry commands for the projects
that upgrade to it, as Copier's migrations:

```toml
# .tpl3k/template.toml
[[migrations]]
version = "2.0.0"   # run when a project goes from below 2.0.0 to 2.0.0 or later
before = ["git mv src/app.py src/{{ package_name }}.py"]   # before the files are written
after = ["uv run scripts/migrate_config.py"]                # after
```

- They run at the sync that changes a layer's release (`upgrade`, or a
  `version` changed in the manifest), by version, each at most once: never at
  the first generation, and never for a local folder, a branch or a commit
  without a release tag.
- The commands are rendered with the answers and the variables, and run at the
  project's root in the system's shell (`sh -c`, `cmd /C` on Windows), with
  `TPL3K_VERSION_FROM` and `TPL3K_VERSION_TO`. Write them so that they can run
  again: a sync stopped by an error runs them again.
- A file that a `before` command moves, its content unchanged, to a path the
  new release generates keeps its local changes: tpl3k merges the release
  into it there, as for a file moved by hand.
- A `before` command that fails stops the sync before the files are written;
  the commands before it ran, and the manifest keeps its new version: fix, then
  `tpl3k sync` runs them all again. An `after` command that fails: the files
  and the lock are written, and tpl3k lists the commands left to run by hand.
- With conflicts, the `after` commands do not run (they would read the
  markers): tpl3k lists them, to run once the conflicts are resolved.
- A command that renders to nothing, as a false `{% if %}`, does not run.
- `diff` lists them and runs nothing, nor does `check`.

They run only for a source the user trusts: see [Trust](#trust).

A `tpl3k` older than migrations refuses the template with "unknown field
`migrations`": set `min_tool_version` to the release you write it with.

### Hooks

Commands run after a sync that wrote the layer's files, as Copier's tasks:

```toml
[[hooks]]
command = "git init"
on = "generate"        # only the first time the layer is generated

[[hooks]]
command = "uv sync"
when = "{{ use_uv }}"  # optional, rendered with the answers
```

- `on = "sync"`, the default: after each sync that writes, merges, moves or
  deletes a file of the layer, the first one included. A sync that changes
  nothing runs none. `on = "generate"`: only at the layer's first sync
  (`init`, `add`, or a new `src` or `path`).
- In their order, layer by layer, after the migrations' `after` commands; in
  the same shell, with `TPL3K_LAYER` and `TPL3K_FIRST` (`true` at the first
  sync).
- A hook that fails stops the sync: the files and the lock are written, and
  tpl3k lists the commands left to run by hand. With conflicts, none runs:
  tpl3k lists them. `diff` lists them and runs none, nor does `check`.

A `tpl3k` older than hooks refuses the template with "unknown field
`hooks`": set `min_tool_version` to the release you write it with.

### Trust

Migrations and hooks run the template's code on the user's machine: only for
a source the user trusts, `--trust` or `trusted_sources` in `~/.config/tpl3k/config.toml`
(`$XDG_CONFIG_HOME/tpl3k/config.toml` when set), each a prefix of the
manifest's `src` (a `git+` in front is left out on both sides; a `src` with
`..` or `.` in its path is never trusted by the list; a template in a folder is
`<src>//<path>`, so its repository trusts it, or that folder, or one above):

```toml
trusted_sources = ["https://github.com/my-org/"]   # end with "/": not my-org-evil/
```

Else the sync stops before writing anything, and shows the commands.
