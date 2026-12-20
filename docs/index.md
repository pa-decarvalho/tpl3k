# templator3000

![templator3000: now with turbo merge!](assets/banner.png)

**Generate a project from a template, then keep it up to date.**

!!! warning "Alpha"
    Until 1.0.0, any release can change or remove features, in the commands,
    the files in `.tpl3k/` and the templates. Pin the version you use, in CI
    first.

`tpl3k` renders a template into your project, records what it wrote in a
lock file, and on the next template release merges the changes into the
files you have edited since: your edits stay, conflicts are marked like Git's.
An alternative to [Copier](https://copier.readthedocs.io/), in one binary,
with no Python to install.

Several templates can be stacked on one project, as layers, and share
variables and files: see [Several templates](several-templates.md).

A template to look at or to start from, with each feature and the file that
shows it: [tpl3k-template-example](https://github.com/pa-decarvalho/tpl3k-template-example).

## Install

| With | Command |
| --- | --- |
| [mise](https://mise.jdx.dev) | `mise use -g github:pa-decarvalho/tpl3k` |
| Cargo | `cargo install tpl3k` |
| Python ([uv](https://docs.astral.sh/uv/), pipx, pip) | `uvx tpl3k`, or `pipx install tpl3k` |
| A binary | download it from the [releases](https://github.com/pa-decarvalho/tpl3k/releases) (Linux, macOS, Windows) |
| [Docker](https://github.com/pa-decarvalho/tpl3k/pkgs/container/tpl3k) | `docker run --rm -it -v "$PWD:/project" --user "$(id -u):$(id -g)" ghcr.io/pa-decarvalho/tpl3k sync` |

With Docker, `-it` gives the questions' screen; in CI, leave it out.

Then `tpl3k --version`.

## How it works

- A template is a Git repository (or a folder) with `.tpl3k/template.toml`,
  its questions, and `template/`, what it generates: [Write a template](templates.md).
- A project says which template, which version range and which answers in
  `.tpl3k/project.toml`, and `tpl3k` records what it generated in
  `.tpl3k/project.lock`: [The project](project.md).
- On each template release, `tpl3k upgrade` merges what changed into your
  files, three ways, as `git merge` does: [Getting started](getting-started.md).

Next: [Getting started](getting-started.md).
