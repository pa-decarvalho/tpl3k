# Adopt an existing project

A project made by hand or with another tool can start following a template:
`tpl3k init` works in a folder that already has files.

Commit your work first, so that Git shows what changes and can bring it
back. It cannot for a file it ignores, as a `.env`: copy it first if the
template has it too. Then write the
manifest, with the answers that describe the project as it is:

```console
$ tpl3k init gh:pa-decarvalho/tpl3k//examples/python --no-sync
```

It writes the template's questions as comments; answer those that differ:

```toml
# .tpl3k/project.toml
[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k.git"
path = "examples/python"
version = "^0.19.0"
[layers.answers]
project_name = "my-app"
```

Look at what it would change, then apply it:

```console
$ tpl3k diff
$ tpl3k --trust sync
```

`--trust`: the example template runs `git init` after the first sync (at the
root of a Git repository, it changes nothing). See [Trust](templates.md#trust).

## What happens to your files

It depends on the strategy the template gives each file:

| Your file | Result |
| --- | --- |
| does not exist | written |
| same as the template's | kept, and followed from now on |
| empty | filled with the template's text |
| different | a conflict: both versions between markers, to sort once |
| different, binary | a conflict: yours kept, the template's in `<path>.tpl3k-new` |
| different, `create-only` | kept as it is |
| different, `append` | your lines kept, the template's block added, or marked where its lines already are |
| different, `overwrite` | **replaced by the template's** |

To keep a file out of it, say so in the manifest before the sync:

```toml
[files."scripts/check.sh"]
strategy = "ignore"
```

## Sort the conflicts

Fix each file: once its markers are gone, it is no longer a conflict, and the
next `tpl3k sync` records it. To keep your version whole:

```console
$ git restore pyproject.toml
$ tpl3k sync
```

For a binary, delete its `.tpl3k-new` instead of the `git restore`.

From then on, only what changes in the template is merged into your file.

## From Copier

`tpl3k` does not read `copier.yml`: the template is converted first, see
[Write a template](templates.md).

| Copier | tpl3k |
| --- | --- |
| `copier.yml`, the questions | `.tpl3k/template.toml`, `[questions]` |
| `!include` of question files | `.tpl3k/template.d/*.toml` |
| a `validator` that reads other answers | `[[checks]]` |
| `_subdirectory` | `template/`, or `folder` under `[template]` |
| `.jinja` files | `.j2` files |
| `_skip_if_exists` | `strategy = "create-only"`, under `[files."<glob>"]` |
| `.copier-answers.yml` | `.tpl3k/project.toml`, `[layers.answers]` |

Then, in each project:

1. Run `copier update` a last time, so that the project is close to the
   template, and commit.
2. Write `.tpl3k/project.toml` as above, with the answers from
   `.copier-answers.yml` (not its `_commit` and `_src_path`).
3. `tpl3k sync`, and sort the conflicts: the files you never changed have
   none when the converted template gives the same text.
4. Delete `.copier-answers.yml` and commit.
