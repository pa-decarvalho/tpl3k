# The project

A project keeps its tpl3k files in `.tpl3k/`:

| File | Written by | Committed |
| --- | --- | --- |
| `project.toml` | you, and `init` | yes |
| `project.lock` | `tpl3k`, on each sync | yes |
| `cache/`, `git/` | `tpl3k`: merge bases, fetched templates | no (`.tpl3k/.gitignore`) |

`--project <dir>` names the project folder (default `.`).

## The manifest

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

## Several layers

Each `[[layers]]` entry is a template, rendered in the manifest's order with
its own answers and version; a layer's name is its `name`, else the last part
of its `path`, else of its `src`. Two layers rendering the same path is an error before any
write, naming both, unless both give it `append` or both `deep-merge`:
the project gives the file to one of them.

```toml
[files.".editorconfig"]
owner = "python"   # only this layer writes it; the others' version is dropped
```

On a glob, `owner` settles only the paths several layers render. On a path
named exactly that only another layer renders (the owner's `when` is false,
say), the sync goes on with a warning, as without the rule. A path named
exactly that no layer renders gets a warning too: a typo? Remove a
layer from the manifest and the next sync deletes its files you have not
changed, and keeps and reports the others. `sync <name>` writes only
that layer's files, but renders them all: it can ask another layer's missing
answers, and saves them. A full example:
[Several templates](several-templates.md).

## Answers

For each question of the template, `tpl3k` takes the layer's `answers`,
then `[shared]`, then the question's default, and asks only when none gives
one. What you answer at a prompt is saved in `answers`, so the next sync
does not ask again. Without a terminal (`--no-input`, CI), a missing answer
is an error.

`[shared]` was `[vars]`: a manifest that still has `[vars]` is refused;
rename the table.

Every answer is checked against its question: its type, its choices, its
pattern.

## Sources

`src` is a Git URL (`https://…`, `ssh://…`, or `git+<anything git takes>`)
or a local path, relative to the project's root. The `git` command does the
fetching: your SSH keys and credential helpers apply. A URL's credentials
never show in messages.

`path` is the template's folder in `src`, when it is not at its root:
[several templates in one repository](several-templates.md#several-templates-in-one-repository).

The layer asks for one of:

- `version`: a tag's name (`v` optional), used as is; else a semver range
  against the template's `X.Y.Z` tags, as `"^1.4"` or `">=1, <3"`. A bare
  `"1.4.2"` is that version only.
- `branch`: the branch's last commit.
- `rev`: one commit, which never moves.

Without any, the highest release tag, else the default branch. The lock
pins the commit: `sync` keeps it while it answers the manifest, and moving
within the range is `upgrade`'s job. `--offline` never fetches.

## Strategies

How a file is updated, per file. The template sets them; the project's
`[files."<glob>"]` rules win, the last match first.

| Strategy | What it does |
| --- | --- |
| `merge` | Default. Three-way merge of the template's changes into yours |
| `overwrite` | The template's version replaces yours |
| `create-only` | Written once, then never updated. When the template no longer generates it: deleted if it is still as the template wrote it, else (or when `tpl3k` cannot tell, as in a fresh clone) kept, and `sync` says so |
| `deep-merge` | A `.toml` or `.json` file several layers add to: tables merged, the last layer's value wins, lists as `lists` says (`replace`, `extend` or `union`; read only with `deep-merge`); then merged with yours. One layer alone: its file as written. For `pyproject.toml`, `package.json` |
| `append` | Each layer's lines in its own block, between `# >>> tpl3k:<layer>` and `# <<< tpl3k:<layer>`; your lines outside the blocks stay. For `.gitignore`, `.dockerignore`, `.env` |
| `ignore` | Never written |

## Safety

- Every write goes to a temporary file renamed over the target, and the lock
  is written last: an interrupted sync can be run again, and a second sync
  writes nothing.
- No path from a template or a lock can touch a file outside the project, or
  in `.tpl3k/`.
- A file you changed is never replaced without a merge, except with
  `overwrite`.
