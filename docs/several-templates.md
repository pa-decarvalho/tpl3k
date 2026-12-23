# Several templates

One project, three templates: `base` for what every project has, `python`
for the package, `ci` for its checks in GitHub Actions or GitLab CI. They are
tpl3k's own [examples](https://github.com/pa-decarvalho/tpl3k/tree/main/examples),
run by its tests:

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/base \
    gh:pa-decarvalho/tpl3k//examples/python \
    gh:pa-decarvalho/tpl3k//examples/ci \
    --project web-shop -a project_name=web-shop
```

The three are asked in one screen, a tab each, and generated together. The
name, without a prefix, goes to `[shared]`: every template that asks it sees
it. `tpl3k add` adds a template later. The manifest:

```toml
# .tpl3k/project.toml
[shared]
project_name = "web-shop"

[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k.git"
path = "examples/base"
version = "^0.19.0"

[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k.git"
path = "examples/python"
version = "^0.19.0"

[[layers]]
src = "https://github.com/pa-decarvalho/tpl3k.git"
path = "examples/ci"
version = "^0.19.0"
```

## Several templates in one repository

The examples share one: each is a folder, given after `//`, as deep as you
want. A template can also have its own repository, and its own versions:

```console
$ tpl3k init https://gitlab.example.com/templates//lang/python \
    https://gitlab.example.com/ci-template
```

- `gh:<owner>/<repo>//<path>` and `gl:` work too. In the manifest, the folder
  goes in `path`, not in `src`.
- Everything is read in that folder: its `.tpl3k/`, its `template/`. The
  layer's name is the folder's last part (`python`), or `name`.
- The versions are the repository's tags, the same for all its templates: a
  release may bring nothing new to one of them.
- A template that moves to a folder, or to another repository: change `src` and
  `path` in the manifest, keep the layer's name (`name = "…"`), then
  `tpl3k sync`. The files and your changes stay. It counts as a first sync of
  that layer: its questions are shown again, its `generate` hooks run, its
  migrations do not. Run `tpl3k upgrade` before the move.
- A `tpl3k` older than 0.19 refuses the manifest: "unknown field `path`".

## Who writes what

| File | Layers | How |
| --- | --- | --- |
| `.editorconfig`, `taskfile.yml` | `base` | one layer |
| `README.md` | `base` | `create-only`: yours after the first sync |
| `src/`, `tests/`, `scripts/`, `.taskfiles/python.yml` | `python` | one layer |
| `.github/workflows/checks.yml`, or `.gitlab-ci.yml` | `ci` | one layer |
| `.gitignore` | all three | `append`: one block each |
| `pyproject.toml` | `python`, `ci` | `deep-merge` |

## A value for the next layers

`python` works out the package's name and exports it:

```toml
# python: .tpl3k/template.toml
[variables]
package_name = "{{ project_name | replace('-', '_') }}"

[exports]
package_name = "{{ package_name }}"
python_version = "{{ python_version }}"
```

`ci`, after it in the manifest, reads it under that layer's name and does not
ask it again:

```toml
# ci: template/pyproject.toml.j2
[dependency-groups]
dev = ["pytest-cov>=6"]

[tool.coverage.run]
source = ["{{ layers.python.package_name }}"]
```

Both templates give `pyproject.toml` the same strategy:

```toml
[files."pyproject.toml"]
strategy = "deep-merge"
lists = "union"
```

In the project, `pytest-cov` lands next to `python`'s `pytest`:

```toml
[dependency-groups]
dev = ["pytest>=8", "ruff>=0.12", "pytest-cov>=6"]

[tool.coverage.run]
source = ["web_shop"]
```

## YAML: one file each

`tpl3k` does not merge YAML. Task and GitLab CI do not need it: one layer
writes the main file, which includes the others'.

```yaml
# base: template/taskfile.yml
includes:
  python:
    taskfile: .taskfiles/python.yml
    optional: true
```

## Upgrade

`tpl3k upgrade` takes every template, `tpl3k upgrade ci` only one
(`--latest` past the range, as from `^0.19.0` to 0.20.0). Your own
lines stay: a dependency in `pyproject.toml`, a line of `.gitignore` outside
the blocks, a job in `.github/workflows/checks.yml`.
