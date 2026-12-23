# Example templates

Three [tpl3k](https://github.com/pa-decarvalho/tpl3k) templates that go
together, one folder each. The table below says where each feature is; two are
not used, `folder` and a migration's `after` commands.

| Template | What it brings |
| --- | --- |
| [`base`](base) | What every project has: README, `.gitignore`, `.editorconfig`, tasks |
| [`python`](python) | A small Python package. It works alone too |
| [`ci`](ci) | Its checks, in GitHub Actions or GitLab CI. It needs `python` before it |

```console
$ tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/base \
    gh:pa-decarvalho/tpl3k//examples/python \
    gh:pa-decarvalho/tpl3k//examples/ci --project my-app -a project_name=my-app
```

It needs tpl3k 0.19 or later. `--trust`: `python` runs `git init` after the
first sync, and a migration at an upgrade. One screen asks every question, its
default filled in, a tab per template.

[`answers.toml`](answers.toml) answers them so that every file is generated, but
the GitHub Actions one (GitLab's instead):
`--answers-file examples/answers.toml`, with a clone of this repository.

Their versions are tpl3k's own releases: a project made with 0.19.0 gets
`version = "^0.19.0"`, and `tpl3k upgrade --latest` takes it to 0.20.

tpl3k's tests generate and upgrade a project from them, on each pull request.
How they work together: [Several templates](../docs/several-templates.md). To
start your own, copy a folder: [Write a template](../docs/templates.md).

## Each feature, and where

In `python`, unless another template is named.

| Feature | Where |
| --- | --- |
| A question of each type: `string` (with `validate`), `choice`, `bool`, `int`, `float`, `multichoice`, `list`, `table` | `[questions]` |
| A table asked field by field, each field a question; a `float` | `coverage`: `fail_under`, `show_missing` |
| A list of tables, as many as the user adds | `scripts`: a `name` and a `target` each |
| Values never asked: a plain one, one worked out from the answers | `[variables]`: `build_requires`, `package_name` |
| A choice shown by its label, its value kept | `ruff_rules`: `{ value = "E", label = "E: pycodestyle errors" }` |
| An example in the empty field; an answer over several lines | `placeholder`: `author`; `multiline`: `description` in `base` |
| A question asked only on a condition | `when`: `docs_title`, with `use_docs` |
| A secret: typed masked, never stored, given by `TPL3K_SECRET_PYPI_TOKEN` | `pypi_token`, in `.env`, with `use_pypi` |
| Answers that do not go together | `[[checks]]`, in `template.d/checks.toml`: a project named `click` that uses Click |
| Values for the project's next templates | `[exports]`, read in `ci` as `layers.python` |
| A question two templates ask, answered once in `[shared]` | `project_name`, in `base` and `python` |
| A check that reads another template's answers | `[[checks]]` of `ci`: GitLab with Python 3.14 refused |
| YAML several templates add to | `taskfile.yml` in `base` includes `.taskfiles/python.yml` |
| Oldest tpl3k accepted | `min_tool_version` |
| Messages after the first sync and after an upgrade | `message_after_generate`, `message_after_upgrade` |
| Commands between two releases: a file renamed | `[[migrations]]`: `scripts/run.sh` to `scripts/start.sh` |
| A command after the first sync | `[[hooks]]`: `git init`, `on = "generate"` |
| The manifest in several files | `.tpl3k/template.d/` |
| The questions' screen: its title, its colours | `[screen]`, in `template.d/theme.toml` |
| A variable in a folder's name | `template/src/{{ package_name }}/` |
| A variable in a file's name | `template/tests/test_{{ package_name }}.py.j2` |
| One folder per item of a list | `template/services/{% for service in services %}{{ service }}{% endfor %}/` |
| One file per item | `template/deploy/{% for environment in environments %}{{ environment }}.yaml{% endfor %}.j2` |
| One file per item, with a filter | `for`: `services/{{ service }}/README.md`, not for `legacy` |
| A folder generated on a condition, in its name | `template/{% if use_docs %}docs{% endif %}/` |
| A file generated on a condition | `when`: `cli.py`, with `use_click` |
| Conditions, loops and a macro in a file | `template/pyproject.toml.j2` |
| A part several files include, never generated itself | `.tpl3k/includes/greeting.j2`, in `__main__.py` and `cli.py` |
| Macros several files import | `.tpl3k/includes/python.j2`: `docstring`, in `__init__.py` and the services' `main.py` |
| A list or a text with its quotes: `tojson` | `keywords`, `ruff_rules` and `urls` in `pyproject.toml.j2` |
| Python's methods, `urlencode` | `url.rstrip('/')` in `pyproject.toml.j2`, `project_name \| urlencode` in `docs/index.md.j2` |
| Rendered (`.j2`, [MiniJinja](https://github.com/mitsuhiko/minijinja)) or copied as is | `.taskfiles/python.yml` keeps its `{{ }}` |
| The executable bit | `template/scripts/start.sh.j2` |
| `merge`, the default strategy | `src/`, `tests/`, `start.sh` |
| A rule for several files, with an exception | `[files."scripts/*"]`, then `scripts/start.sh` |
| `create-only`: written once | `README.md` in `base` |
| `overwrite`: always the template's | `template/scripts/check.sh` |
| `append`: a block in a file others write too | `.gitignore`, in all three |
| `deep-merge`: tables merged with other templates' | `pyproject.toml`, in `python` and `ci`, with `lists = "union"` |
