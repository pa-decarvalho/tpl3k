# Several templates

One project, three templates: `base` for what every project has, `python`
for the package, `ci` for the GitLab pipeline. Here each has its own repository
and its own releases; they can also share one, [a folder
each](#several-templates-in-one-repository). Their sources:
[tests/fixtures/layers](https://github.com/pa-decarvalho/tpl3k/tree/main/tests/fixtures/layers),
run by tpl3k's own tests. Two templates to try for real:
[tpl3k-template-example](https://github.com/pa-decarvalho/tpl3k-template-example) and
[tpl3k-template-example-ci](https://github.com/pa-decarvalho/tpl3k-template-example-ci),
made to go on top of it (it reads the example's layer under its default name,
`tpl3k-template-example`).

```console
$ tpl3k init https://gitlab.example.com/templates/base \
    https://gitlab.example.com/templates/python \
    https://gitlab.example.com/templates/ci \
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
src = "https://gitlab.example.com/templates/base"
version = "^1.0.0"

[[layers]]
src = "https://gitlab.example.com/templates/python"
version = "^1.0.0"

[[layers]]
src = "https://gitlab.example.com/templates/ci"
version = "^1.0.0"
```

## Several templates in one repository

A template can be in a folder of its repository, given after `//`, as deep as
you want:

```console
$ tpl3k init https://gitlab.example.com/templates//base \
    https://gitlab.example.com/templates//lang/python
```

```toml
[[layers]]
src = "https://gitlab.example.com/templates"
path = "base"
version = "^1.0.0"

[[layers]]
src = "https://gitlab.example.com/templates"
path = "lang/python"
version = "^1.0.0"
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
| `src/`, `tests/`, `.config/ruff.toml`, `.taskfiles/` | `python` | one layer |
| `.gitlab-ci.yml`, `.gitlab/ci/python.yml` | `ci` | one layer |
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

`ci`, after it in the manifest, reads it and asks nothing:

```toml
# ci: template/pyproject.toml.j2
[tool.poetry.group.test.dependencies]
pytest-cov = "^6.0.0"

[tool.coverage.run]
source = ["{{ layers.python.package_name }}"]
```

Both templates give `pyproject.toml` the same strategy:

```toml
[files."pyproject.toml"]
strategy = "deep-merge"
```

In the project, `pytest-cov` lands next to `python`'s `pytest`:

```toml
[tool.poetry.group.test.dependencies]
pytest = "^8.3.4"
pytest-cov = "^6.0.0"

[tool.coverage.run]
source = ["web_shop"]
```

## YAML: one file each

`tpl3k` does not merge YAML. GitLab CI and Task do not need it: one layer
writes the main file, which includes the others'.

```yaml
# ci: template/.gitlab-ci.yml
include:
  - local: .gitlab/ci/*.yml
```

```yaml
# base: template/taskfile.yml
includes:
  lint:
    taskfile: .taskfiles/lint.yml
    optional: true
```

## Upgrade

Each template is released on its own; `tpl3k upgrade` takes them all,
`tpl3k upgrade ci` only one. Your own lines stay: a dependency in
`pyproject.toml`, a line of `.gitignore` outside the blocks, a job in
`.gitlab/ci/python.yml`.
