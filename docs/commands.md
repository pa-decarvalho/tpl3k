# Commands

| Command | What it does |
| --- | --- |
| `init [<src>...]` | Create `.tpl3k/project.toml`; with templates (the layers, in order), ask their questions in one screen, then sync. `--no-sync`: [only write the questions](getting-started.md#see-every-question-first). `-a`, `--answer <key>=<value>`, `--answers-file <toml>`: [answers without a prompt](getting-started.md#answer-from-a-script), `--no-input`: never ask |
| `sync [<name>]` | Bring the project in line with the manifest; with a name, only that layer's files. `--no-input`, `--restore <path>` |
| `add <src>` | Add a layer (`--name`, `--version`; a Git release gets `^X.Y.Z`), ask its questions, then sync. `--no-sync`, `--answer`, `--answers-file` and `--no-input` as for `init` |
| `remove <name>` | Remove a layer, then sync: its unchanged files are deleted, the changed ones kept |
| `diff [<path>]` | Show what a sync would change, and the commands it would run |
| `status` | Each generated file: unchanged, changed, deleted or in conflict. `--format json` |
| `outdated` | List the templates that have a newer version. `--format json` |
| `upgrade [<name>]` | Raise the version within the manifest's range (`--latest`: past it); in a terminal, change the answers in the questions' screen (`--no-input`: not); then sync |
| `check` | Fail (exit 3) on drift or an open conflict, for CI. `--format json` |
| `completions <shell>` | Print the [completion](#shell-completion) script of a shell |

`init` on a project that already has files: [Adopt an existing project](adopt.md).

`init` and `add` take a short source: `gh:<owner>/<repo>` for GitHub,
`gl:<group>/<project>` for GitLab (subgroups too). The manifest keeps the
full URL, `https://github.com/<owner>/<repo>.git`: write that one in
`.tpl3k/project.toml` and in `trusted_sources`. A local folder whose name
starts with `gh:` is `./gh:…`. After a Git source, `//<path>` names a
[folder of the repository](several-templates.md#several-templates-in-one-repository):
`gh:<owner>/<repo>//python`.

## Options

| Option | |
| --- | --- |
| `--project <dir>` | The project folder, the one that holds `.tpl3k/` (default `.`) |
| `--offline` | Use only what the Git cache (`~/.cache/tpl3k/git/`) has, never the network |
| `--trust` | Let the templates run their commands ([migrations](templates.md#migrations), [hooks](templates.md#hooks)), even if not in `trusted_sources` |
| `-v`, `--verbose` | Show what tpl3k does, each `git` command included |
| `--color <when>` | `auto`, `always` or `never` |

`tpl3k <command> --help` lists a command's own options.

## Git sources

A Git source needs `git` 2.30 or newer, and `HOME` (or an absolute
`XDG_CACHE_HOME`): tpl3k keeps one bare repository per source in
`~/.cache/tpl3k/git/`, never in the project. Deleting that folder is safe:
the next sync fetches again. A project made before 0.13 also has a
`.tpl3k/git/` folder that is no longer used: delete it.

tpl3k fetches only over `https`, `http`, `ssh`, `git` and local paths,
whatever the Git config allows: no `ext::` and no `<helper>::` source,
which would let a manifest run a command.

## Shell completion

Tab completes the commands and their options once your shell loads the
script at startup. Add the line to its configuration:

```sh
# zsh: ~/.zshrc, after compinit
eval "$(tpl3k completions zsh)"

# bash: ~/.bashrc
eval "$(tpl3k completions bash)"

# fish: ~/.config/fish/config.fish
tpl3k completions fish | source

# PowerShell: $PROFILE
tpl3k completions powershell | Out-String | Invoke-Expression

# Elvish: ~/.config/elvish/rc.elv
eval (tpl3k completions elvish | slurp)
```

## Exit codes

| Code | |
| --- | --- |
| `0` | Success |
| `1` | Error |
| `2` | Conflicts to fix (`sync`, `upgrade`) |
| `3` | Drift or an open conflict (`check`) |
