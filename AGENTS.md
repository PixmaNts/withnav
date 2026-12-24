# AGENTS.md

Guidance for AI agents working in WithNav (formerly Navai / `rust-agent`).

## Read first

[`ARCHITECTURE.md`](ARCHITECTURE.md): what runs, which module owns what, the data flows, and where
new code goes. Check its "Where new code goes" list before writing a helper or a test harness: the
one you need probably exists.

[`docs/README.md`](docs/README.md): the index of every other document, with its state (current
or specification).

## Branches and pull requests

- `main`: releases only, each one tagged `vX.Y.Z`. Never commit to it directly.
- `develop`: the integration branch. Every change reaches it through a pull request.
- Work happens on a branch off `develop`: `feat/<name>` for a feature, `fix/<name>` for a bug,
  `refactor/<name>`, `docs/<name>` or `test/<name>` otherwise. One topic per branch; short names in
  kebab-case.
- While working, run the suite with `cargo nextest run --workspace --features test-support`: every test
  of every program in parallel. Leave `CARGO_INCREMENTAL` unset and keep one target directory per
  worktree. A debug build calls itself `<version>-dev`; `WITHNAV_STAMP=1` gives it its branch and
  commit, at the price of a rebuild at each edit.
- A pull request into `develop` is ready when `cargo build --workspace --bins`, `cargo test --workspace --features test-support`,
  `cargo clippy --workspace --all-targets --features test-support -- -D warnings`, `cargo fmt --check` and, if the extension changed,
  `npm run compile` in `vscode-withnav/` all pass. Its description says what changed for the
  Captain, and how it was verified.
- A release: bump the version in `Cargo.toml` and `vscode-withnav/package.json`, move the
  `Unreleased` entries of `CHANGELOG.md` under the new version, merge `develop` into `main`, tag
  `vX.Y.Z`, push the tag. The tag triggers `.github/workflows/release.yml`, which builds the static
  Linux binaries and the VSIX packages and publishes the release with them (`scripts/package-vsix.sh`
  builds the same files locally into `dist/`).
- Parallel agents work in separate git worktrees, one branch each, and never edit another
  branch's files.

## Working rules of the project

- **Before 1.0 there is one user and nothing to migrate for others.** Breaking changes are fine. Delete
  code that no longer serves, with its tests. The data formats of a released version still upgrade.
- **Trust the owner and the model by default** ([ADR 0015](docs/adr/0015-permission-rules-and-instinct-flow.md)).
  The risk worth designing for is untrusted input, such as a mail or a web page, that steers an agent
  holding tools. A finding that needs an attacker already on the owner's machine is a note, not a
  blocker. One review round.
- **The assistant and nav are one platform**; nav is its specialization for code. Reuse the harness.
  When both need something, move it to a shared crate.
- **Ask the owner first.** Publishing a release, merging into `main` and installing on his servers need
  his explicit agreement.
- **Never run `git stash`.** The stash is shared by every worktree.
- **Delete, do not label.** An outdated document or dead code is deleted, not marked as historical or
  archived: git keeps it. First move what is still true to a living document.
- **Finish, show, stop.** No endless polishing.

## Agent skills

### Issue tracker

GitHub issues hold what must be followed and published. Drafts are local markdown files under
`.scratch/<feature-slug>/`, ignored by git. See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage roles, each label string equal to its name. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `CONTEXT.md` + `docs/adr/` at the repo root. See `docs/agents/domain.md`.
