# Several templates

One project, three templates: `base` for what every project has, `python`
for the package, `ci` for the GitLab pipeline. Each has its own repository and
its own releases. Their sources:
[tests/fixtures/layers](https://github.com/pa-decarvalho/tpl3k/tree/main/tests/fixtures/layers),
run by tpl3k's own tests.

```console
$ tpl3k init --project web-shop
$ cd web-shop
$ echo 'project_name = "web-shop"' >> .tpl3k/project.toml   # under [shared]
$ tpl3k add https://gitlab.example.com/templates/base
$ tpl3k add https://gitlab.example.com/templates/python
$ tpl3k add https://gitlab.example.com/templates/ci
```

The name is set first: the templates have a default for it, so `add` does
not ask, and `README.md` is written only once. The manifest:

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
