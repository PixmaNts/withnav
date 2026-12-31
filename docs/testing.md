# How WithNav is tested

Three levels. Each one runs what the previous one cannot see.

| When | What runs | Who | Blocks |
| --- | --- | --- | --- |
| [Every change](#every-change) | unit and integration tests, lints, web pages | GitHub, on the pull request | the merge into `develop` |
| [Before a release](#before-a-release) | the built files, as a user runs them | GitHub on the tag; a human for what only a human sees | the publication |
| [After an installation](#after-an-installation) | the installed program, on the real machine | an agent and the owner, about ten minutes | nothing: it says whether to go back |

## Every change

`.github/workflows/ci.yml` is the list. The same commands run on your machine:

| You changed | Run |
| --- | --- |
| Rust code | `cargo build --workspace --bins`, `cargo test --workspace --features test-support` (or `cargo nextest run --workspace --features test-support`, faster, then `cargo test --workspace --features test-support --doc`), `cargo clippy --workspace --all-targets --features test-support -- -D warnings`, `cargo fmt --check` |
| nav's web client, `webui/` | `npm run typecheck`, `npm test`, then `npm run build` and commit `dist/` |
| Bosco's page, `crates/bosco/web/` | the same, and commit `dist-single/`. It uses parts of `webui/src`: run both when you change those |
| the VS Code extension | `npm run compile`, `npm test` in `vscode-withnav/`. Its panel is in `webui/src`, tested in `webui/` |
| Bosco's behaviour as a user sees it | the [acceptance journeys](../acceptance/README.md) `first_run`, `sign_in` and `backup_restore`, a little over two minutes. GitHub runs the journeys only when a pull request changes `acceptance/` or the packaging |

A fixed bug comes with the test that failed before the fix. A test that fails now and then is a bug too:
make it wait for what it needs instead of a delay.

`rust-windows` also runs, but does not block a merge. Nothing checks yet that `webui/dist/` matches its
sources: rebuild it yourself.

## Before a release

1. **The build and the journeys, without publishing.** Start the `release` workflow by hand on the
   candidate branch. It builds the same files as a tag, except that Bosco's archives are not
   signed and call themselves `dev`, and runs every [acceptance journey](../acceptance/README.md) on
   the Bosco it built.
2. **The human pass.** An agent leads it, you look and answer:
   - nav: the skill `withnav-testing`, for the clients whose code changed;
   - Bosco: the full pass of the skill `withnav-testing-bosco`.

   Keep the report with the commit it tested. No machine checks that this pass was done: it is the
   owner's decision to tag.
3. **The tag.** The workflow waits for the CI run of `main` on the tagged commit and runs the journeys
   again. A required job that fails, is cancelled or never runs publishes nothing. After a passing
   failure, rerun the job in CI, then the failed jobs of `release`.

## After an installation

The short pass of `withnav-testing-bosco` for Bosco; for nav, `nav --version`, `nav doctor`
and one conversation. It checks the version, the health of the service, a recent backup, the page on a
computer and on a phone, one conversation and one Telegram button. It also writes down how to go back.

## What a test may use

- **Automated tests and journeys use fakes** of the model, Telegram and MCP servers, on loopback. They
  never read your configuration and never call a paid model.
- **A human pass may run on your real instance.** What it creates has a recognizable name. It is removed
  at the end when the product allows it; workflows are retired, and finished tasks and incidents stay.
  It says before each step whether a model call or a message will be sent.
- **A browser driven by a script** covers what can be measured: a page that opens, a scroll bar, a console
  error. Whether a text is clear, a notification makes a sound or a real phone is comfortable stays with a
  human.
