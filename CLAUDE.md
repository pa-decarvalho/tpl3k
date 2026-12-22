# templator3000

`tpl3k`: a Rust CLI that generates and keeps projects up to date from one or
more templates, an alternative to Copier. Design and decisions:
`docs/design.md`. The work and the open decisions are GitHub issues; do not
settle an open decision (label `question`) alone: ask, then note it in
`docs/design.md`.

- Cargo workspace: `crates/tpl3k-core` (pure: no `std::fs`, no
  `std::process`, no terminal; files in memory) and
  `crates/tpl3k` (the `tpl3k` binary, the adapters, the only writes).
- Code, comments, help texts and names in English.
- Keep it simple: a file, a crate or an option only when it is needed.
- Every change starts from an issue: branch `<issue#>-<short-name>` from
  `main`, then a PR that says `Closes #<n>`. Never commit to `main`; the user
  reviews and merges. Tests green on every branch.
- After opening or pushing to a PR, run the `review` skill once before
  handing it over to the user (its own fix pushes do not start another).
- PRs are squash-merged with their title: PR titles use Conventional Commits
  (`feat: ...`, `fix: ...`); issue titles stay plain words.
- The project is in alpha until 1.0.0: a change can break things, said in
  the PR and the docs, never in the title: a `!` or a `BREAKING CHANGE`
  would make Releasaurus release 1.0.0.
- [tpl3k-template-example](https://github.com/pa-decarvalho/tpl3k-template-example)
  shows every feature a template can use. A PR that adds or changes one is
  followed by a PR there (the template and its README's table), once the
  tpl3k release that has it is published. When the change breaks the
  example, that PR is ready before the release. The user decides both
  releases.
- Tools in `.mise/config.toml`, tasks in `.mise/tasks/<tool>/<stage>`
  (`mise run cargo:lint`); `mise run lint` (rustfmt, Clippy, typos, cargo-deny, zizmor,
  jactionlint, shellcheck, gitleaks, committed, renovate)
  and `mise run test` before finishing; CI (`.github/workflows/`) runs them
  on every PR.
- Releases: Releasaurus (`mise run release` on `main`) keeps a release PR
  open; merging it bumps `Cargo.toml`, writes `CHANGELOG.md` and tags `X.Y.Z`
  (no "v").
