# Contributing to WithNav

WithNav is a pair-programming system in Rust: you keep the keyboard, and several models of
different speeds watch, complete, judge and discuss. See the [README](https://github.com/PixmaNts/withnav#readme) for what it does
and [`ARCHITECTURE.md`](https://github.com/PixmaNts/withnav/blob/develop/ARCHITECTURE.md) for how the code is laid out.

## Questions and help

Ask in [GitHub Discussions](https://github.com/PixmaNts/withnav/discussions/new?category=q-a)
(Q&A), not in issues.

## Reporting bugs

Use the [bug report form](https://github.com/PixmaNts/withnav/issues/new?template=bug_report.yml).
A good report has the WithNav version (`nav --version`), your OS, how you installed it, the steps
that reproduce the problem, what you expected and what happened. Attach the output of
`nav doctor --offline --json` when configuration may be involved. It makes no network calls.

For a security problem, do not open an issue: see [`SECURITY.md`](https://github.com/PixmaNts/withnav/blob/develop/SECURITY.md).

## Proposing features

Use the [feature request form](https://github.com/PixmaNts/withnav/issues/new?template=feature_request.yml).
For a large idea, start a thread in
[Discussions](https://github.com/PixmaNts/withnav/discussions) first, before writing code.
Read [`CONTEXT.md`](https://github.com/PixmaNts/withnav/blob/develop/CONTEXT.md) for the vocabulary and [`docs/adr/`](https://github.com/PixmaNts/withnav/tree/develop/docs/adr) for decisions
already taken.

## Development setup

From the repository root.

**Rust core** (`nav`, `nav lsp`). The minimum supported Rust version is 1.98 (`rust-version` in
`Cargo.toml`).

```sh
cargo build --release --bins
```

**Web client** (`webui/`). Its build output `webui/dist/` is committed and embedded in the binary,
so `cargo build` does not need Node. You only need it when you change the web client.

```sh
cd webui && npm ci && npm run dev
```

After a change, run `npm run build` there and commit `webui/dist/` with the source.

**Bosco** (`crates/bosco`, Linux only). The personal assistant is a second product on the same
engine; its [README](https://github.com/PixmaNts/withnav/blob/develop/crates/bosco/README.md) says how to run it. Its web page is in
`crates/bosco/web`, and its build output `dist-single/` is committed and embedded in the same way.

```sh
cargo build -p bosco -p bosco-n1-worker
cd crates/bosco/web && npm ci && npm run build
```

**VS Code extension** (`vscode-withnav/`). Its side panel is built from `webui/src`, so the web
client's packages are needed too.

```sh
(cd webui && npm ci) && cd vscode-withnav && npm ci && npm run compile
```

The repository has no `.vscode/launch.json`, so there is no ready-made F5 configuration. To try
the extension, build and install it as described in the [install guide](https://withnav.dev/docs/install.html)
(`npm run package`, then `code --install-extension vscode-withnav/withnav-*.vsix`). Releases also
publish platform-specific VSIX files for linux-x64 and linux-arm64 that bundle a static `nav`
binary, and a universal VSIX that uses `nav` from your `PATH` or the `withnav.serverPath` setting.
Releases also publish a `win32-x64` VSIX bundling `nav.exe` for native Windows x64.

## Branching

- `main` holds releases only, each tagged `vX.Y.Z`. Never commit to it.
- Branch off `develop`: `feat/<name>`, `fix/<name>`, `refactor/<name>`, `docs/<name>` or
  `test/<name>`. One topic per branch, short kebab-case names.
- Open a pull request into `develop`.

More detail, including how releases are cut, is in [`AGENTS.md`](https://github.com/PixmaNts/withnav/blob/develop/AGENTS.md).

## Commit style

Conventional commits, as in the history: `feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`,
with an optional scope (`fix(permissions): ...`). Write in English, in the imperative mood
("add", not "added").

## Pull request checklist

A pull request is ready when these pass, run from the repository root:

```sh
cargo build --workspace --bins
cargo test --workspace --features test-support
cargo clippy --workspace --all-targets --features test-support -- -D warnings
cargo fmt --check
```

`test-support` compiles the test points that many integration tests need.

If you changed the extension, or `webui/src` which its side panel is built from:

```sh
(cd webui && npm ci) && cd vscode-withnav && npm run compile && npm test
```

If you changed the web client:

```sh
cd webui && npm run typecheck && npm test
```

If you changed Bosco's page:

```sh
cd crates/bosco/web && npm run typecheck && npm test
```

[`docs/testing.md`](https://github.com/PixmaNts/withnav/blob/develop/docs/testing.md) says what each
level of tests covers and what a release needs on top. CI runs more than the commands above: also nav
alone (`cargo test -p withnav --features test-support`), the crate boundaries
(`python scripts/ci/check_bosco_boundaries.py`) and release builds. The full list is
[`.github/workflows/ci.yml`](https://github.com/PixmaNts/withnav/blob/develop/.github/workflows/ci.yml).

In the description, say what changed for the user and how you verified it.

### Where a test goes

Unit tests live in the source file they test (a large set may sit beside it, as `tests.rs` or a
`tests/` module), a crate's functional tests in its `tests/` folder, and integration tests in
`tests/` at the workspace root. Do not create a folder for a single test file.

### Known traps of the test suite

- **Build the N1 worker before testing Bosco alone.** Its tests start the
  `bosco-n1-worker` binary, which `cargo test -p bosco` does not build. Run
  `cargo build -p bosco-n1-worker` first; without it they stop with "the built bosco-n1-worker
  was not found".
- **Test from a clean clone or worktree.** Some Navigator tests run without a workspace root, so they
  read the `.withnav/` folder of the checkout itself. That folder is ignored by git: what you keep
  there, such as your own intent record, can change the result on your machine only.

## Changelog

Add a line under `Unreleased` in [`CHANGELOG.md`](https://github.com/PixmaNts/withnav/blob/develop/CHANGELOG.md). Documentation-only changes
do not need one.

## Code of Conduct and security

- Taking part means following the [Code of Conduct](https://github.com/PixmaNts/withnav/blob/develop/CODE_OF_CONDUCT.md).
- Report vulnerabilities privately, as described in [`SECURITY.md`](https://github.com/PixmaNts/withnav/blob/develop/SECURITY.md).
