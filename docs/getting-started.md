# Getting started

## Generate a project

`tpl3k init` takes a template, asks its questions, and writes the project:

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/python --project my-app
$ cd my-app
```

`--trust`: this template runs commands, `git init` after the first sync and
a migration at some upgrades. tpl3k runs a template's commands only when you
trust it: `--trust` for one command, or its source in `trusted_sources` of
`~/.config/tpl3k/config.toml` for good. Without it, tpl3k shows the commands
and writes nothing. See [Trust](templates.md#trust).

Commit everything, `.tpl3k/` included: `project.toml` says which template
and which answers, `project.lock` what was generated from it. Git ignores
the local folder, `.tpl3k/cache/`.

```toml
# .tpl3k/project.toml
[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k.git"
path = "examples/python"
version = "^0.19.0"
[layers.answers]
project_name = "my-app"
use_click = true
```

`init` writes `version = "^X.Y.Z"` for the release it used, as `cargo add`
does: later upgrades keep compatible versions (the same major; the same
minor for `0.x`).

### See every question first

In a terminal, `init` and `add` show every question in one screen, its
default filled in. Change what you want, then Generate. Several layers
generated for the first time (a manifest written by hand, or `add` with
`--no-sync`) are in the same screen, one tab each; Generate checks them all
and generates them together. A template with nothing to ask has its tab
too, marked `✓`: it shows the template, and the buttons.

| Key | Does |
| --- | --- |
| ↑ ↓, a click | choose a question; ↓ past the last one, the Cancel and Generate buttons |
| Enter | edit it: a text, a choice, a list item by item; a yes/no flips |
| ← → | the previous or next choice |
| `r` | back to the default |
| Tab, Shift-Tab, a click on a tab | the next or previous layer |
| Ctrl-S | generate |
| Esc | asks, a second Esc quits: the answers are lost |
| Ctrl-C | quits at once |

In a popup, Enter confirms and Esc cancels, leaving the answer as it was
(a list changed asks for a second Esc). A text of several lines takes a new
line with Ctrl-J, in every terminal, or Alt-Enter or Shift-Enter where the
terminal passes them on. A list: Alt-↑ ↓ moves an item, `a` adds one, `d`
deletes one, Tab keeps the list.

In a text, the cursor moves (← →, Home, End, ↑ ↓ between lines, Ctrl-← → by
word), Delete and Backspace erase, Ctrl-U undoes and Ctrl-R redoes, and a paste arrives in one
go (on one line for a text of one line).

On the right, when the terminal is wide enough, the template of the tab: its
name, its version, its questions and where it comes from.

The screen is in the year 3000 theme, in the colours your terminal has: all
of them when `COLORTERM` says `truecolor` (and on Windows), else the 256 of
`xterm-256color`, else the 16 of any terminal. Another theme, in
`~/.config/tpl3k/config.toml`:

```toml
theme = "terminal"  # your terminal's own colours, on its own background
# theme = "none"    # no colour
# theme = "light"   # your own: ~/.config/tpl3k/themes/light.toml
```

Your own theme is a file with the `[screen]` of a template, its
[title and colours](templates.md#the-questions-screen). A template can bring
its own; the `theme` you set wins over its colours (`"3000"` too), and your
file's title over its title.

`NO_COLOR` or `--color never` give `none` too: the selected row is in
reverse video. In a narrow terminal (the table under 60 columns), it leaves
out the defaults and the types. Git Bash's own terminal (mintty) may not pass the keys on: use
Windows Terminal, or `--no-input`.

With `init`, the first row is the project's folder, `--project` (`.` by
default): change it there if you like. Nothing is written before Generate:
a cancel leaves no folder and no manifest. A folder that is not empty is
said; its files are kept, or become conflicts, as at any sync.

A question shown or hidden by another's answer (`when`) follows it as you
type, and `validate` is checked before the popup closes. Only an answer that differs from the default goes to the manifest: keep a
default and the project follows the template's, when a new release changes
it (an answer changed in `upgrade`'s screen is frozen). Without a terminal, or with `--no-input`, the
defaults are taken. When a new release of a template adds questions, the
next sync (or `upgrade`) shows them in the same screen, `NEW QUESTIONS`,
their default filled in; without a terminal it asks only a new question
without a default. To change your answers, run `tpl3k upgrade`: in a
terminal it shows every question, your answers filled in, also without a
new release (`--no-input`: not). In a script, edit `.tpl3k/project.toml`,
then `tpl3k sync`.

To read and answer them in a file instead, stop before the sync:

```console
$ tpl3k init gh:pa-decarvalho/tpl3k//examples/python --project my-app --no-sync
```

The manifest then holds the template's questions, as comments:

```toml
[layers.answers]
# Project name: lowercase letters, digits and dashes
# project_name = "my-app"

# Lowest Python version supported ("3.12", "3.13", "3.14")
# python_version = "3.12"
```

Remove the `#` before a name to answer it, then run `tpl3k --trust sync`. A line left
as a comment follows the template, even when its default changes later. A
question without a default says `required`: `sync` asks it when it is left so (but a `table` is
never asked: answer it there). `tpl3k add --no-sync` does the same
for one more template.

### Answer from a script

`--answer <key>=<value>` (`-a`, repeatable) and `--answers-file <toml>` answer
the template's questions on `init` and `add`, before the first sync:

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/python \
    --project my-app -a project_name=my-app -a python_version=3.13
```

A value is read as TOML: `8080` an integer, `true` a boolean,
`["a", "b"]` a list, anything else a text.

A file holds the same answers, in TOML:

```toml
# answers.toml
project_name = "my-app"
python_version = "3.13"  # 3.13 without quotes works too: kept as written
use_click = true
keywords = ["cli", "templates"]

# A table: a question that is never asked
[urls]
Homepage = "https://example.com"
```

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/python \
    --project my-app --answers-file answers.toml -a use_click=false
```

An `--answer` wins over the file: here `use_click` is `false`. The answers go into the manifest, as
if written there. Without a terminal tpl3k asks nothing: a question left
without an answer or a default is an error.

Since tpl3k 0.16, `init` takes several templates too, the layers in that order, asked in one
screen (a tab each). An answer without a prefix then goes to `[shared]`, seen
by every template that asks it; `-a <layer>.<key>=<value>`, or a table named
as the layer in the file, is that layer's only. With the three
[examples](https://github.com/pa-decarvalho/tpl3k/tree/main/examples):

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/base \
    gh:pa-decarvalho/tpl3k//examples/python \
    gh:pa-decarvalho/tpl3k//examples/ci --project my-app \
    -a project_name=my-app -a ci.ci_platform=gitlab
```

![tpl3k init of three templates: the questions' screen, a tab each, then the files written](assets/init.gif)

A layer's answer wins over `[shared]`, also one from the file over an
`--answer` without a prefix.

## Edit it

The files are yours: change them, delete them. `tpl3k status` says, for
each generated file, whether it is `unchanged`, `changed`, `deleted` or in
`conflict`.

## Update it

When the template has a new release:

```console
$ tpl3k outdated     # which templates have a newer version
$ tpl3k upgrade      # raise the version within the range, then sync
$ tpl3k status       # each generated file: unchanged, changed, deleted or in conflict
```

![tpl3k upgrade of a project: each layer in its tab, from 0.18.0 to 0.19.0, a new question, then a migration](assets/upgrade.gif)

`tpl3k diff` shows what a sync would write, and the commands it would run;
`tpl3k upgrade --latest` goes past the range, to the newest release: from
`^0.19.0` to 0.20.0, for example.
A release whose [migrations](templates.md#migrations) or
[hooks](templates.md#hooks) run commands needs `--trust` here too, unless
its source is in `trusted_sources`.

For each file, `tpl3k` compares three versions: what the template generated
last time (the base, from the lock), what it generates now, and your file.

- Only the template changed it: the new version is written.
- Only you changed it: it is kept.
- Both changed it: the changes are merged. Changes that overlap are written
  between markers, as Git's:

  ```text
  <<<<<<< local
  your lines
  =======
  the template's lines
  >>>>>>> template
  ```

- A binary file changed on both sides keeps yours; the template's version
  goes to `<path>.tpl3k-new`.
- A file you deleted stays deleted (`tpl3k sync --restore <path>` brings it
  back); a file the template no longer generates is deleted, unless you
  changed it.
- A file whose path changes with an answer (`src/my_app/` becomes
  `src/web_shop/`) moves there with your changes. The files you added to the
  old folder yourself stay: move them. One exception: the files a template
  repeats per item of a list do not move, the changed ones stay where they
  were.

## Resolve a conflict

`sync` and `upgrade` exit with code `2` when they wrote a conflict. Fix the
file: keep what you want, remove the markers; for a binary, delete the
`.tpl3k-new`. That is all: `tpl3k status` no longer shows it in conflict, and
the next `tpl3k sync` records it in the lock (commit it).

## Start over

A project without its lock is [an existing project](adopt.md) for `tpl3k`. To
get the templates' files back as if for the first time, for example after a
messy merge:

1. Run `tpl3k upgrade`: starting over takes the newest version
   `project.toml` allows, but runs no migration and leaves the files a newer
   template dropped.
2. Commit, and copy the files Git ignores, as a `.env`.
3. Delete `.tpl3k/project.lock` and the files you want as the template has
   them. Those you keep are treated
   [as in an existing project](adopt.md#what-happens-to-your-files): remove
   their conflict markers first.
4. Run `tpl3k sync` (`--trust` if the templates have hooks). The answers in
   `project.toml` stay; at a prompt, the other questions are asked again.

The hooks run as after a first `init`; if the sync writes a conflict, they are
only listed, for you to run once it is solved.

## Check it in CI

`tpl3k check` never asks and changes nothing; it fails (exit code `3`) when
the project drifted from its template (a sync would change something) or a
conflict is still open:

```yaml
# .github/workflows/test.yml
- run: tpl3k check
```
