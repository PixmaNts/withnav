# WithNav

[![CI](https://github.com/PixmaNts/withnav/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/PixmaNts/withnav/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/PixmaNts/withnav)](https://github.com/PixmaNts/withnav/releases)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

**You set the course. Nav lights the way.** <https://withnav.dev>

## What it is

WithNav is a pair-programming system. You keep the keyboard and stay the author of the code.
Several models of different speeds watch your work, complete it, judge it and discuss it with you:

- **Reflex** completes what you type, as ghost text.
- **Instinct** decides when to speak and runs the permission flow that judges tool calls no rule covers.
- **Metacognition** writes short remarks beside your code and decides watchdog doubts.
- **Cognition** is Nav, the chat you talk to, with agents that read, edit and run commands.

It is one Rust binary, `nav`, with a terminal client (`nav`, or `nav tui`), a browser client (`nav web`), an Agent Client Protocol mode for editors such as Zed (`nav acp`), a
language server and a VS Code extension.

## Install

Download the VSIX for your platform from the
[GitHub Releases page](https://github.com/PixmaNts/withnav/releases) and install it:

```sh
code --install-extension withnav-linux-x64-0.16.0.vsix   # the version you downloaded
```

- `linux-x64` and `linux-arm64` packages bundle `nav`. Nothing else to install.
- The universal package has no binary. Put `nav` on your `PATH` or set `withnav.serverPath`.
- Nix: `nix build .#withnav .#vscode-withnav`, or use `overlays.default`.
- From source: `cargo build --release --bins`.
- `withnav-win32-x64-<version>.vsix` bundles `nav.exe` for Windows x64. The `bash` tool needs
  Git for Windows. See the [Windows install notes](https://withnav.dev/docs/install.html#native-windows-x64).
- For the CLI on Windows, extract `nav-<version>-x86_64-pc-windows-msvc.zip` and add its directory to `PATH`.

VS Code 1.106 or later is required. The extension is not on the Marketplace yet. See the
[install guide](https://withnav.dev/docs/install.html) for details.

## Quick start

1. Describe a gateway and a model in `~/.config/withnav/models.json`.
2. Give the `build` agent that model in `~/.config/withnav/config.json`.
3. Store your API key with `nav auth set <provider>`, or export the variable named in `api_key_env`.
4. Run `nav doctor --offline` to check the setup.
5. Open a project in VS Code and open the Nav chat in the secondary side bar, or run `nav` (the terminal client) or `nav web`.

The [quick start](https://withnav.dev/docs/quick-start.html) has the two files, ready to copy.

## Documentation

The full guide is at **<https://withnav.dev/docs/>**:

- [Install](https://withnav.dev/docs/install.html) and [quick start](https://withnav.dev/docs/quick-start.html)
- [Using Nav](https://withnav.dev/docs/using-nav.html) and the [command line](https://withnav.dev/docs/cli.html)
- [Configuration](https://withnav.dev/docs/configuration.html): models, layers and agents
- [MCP servers](https://withnav.dev/docs/mcp-servers.html): external tools over stdio or HTTP, from `config.json`
- [Permissions](https://withnav.dev/docs/permissions.html): how Nav asks before it acts
- [Troubleshooting](https://withnav.dev/docs/troubleshooting.html), including `nav doctor`

To work on the code, read [`ARCHITECTURE.md`](ARCHITECTURE.md) for how it is laid out and
[`CONTEXT.md`](CONTEXT.md) for the vocabulary. [`docs/README.md`](docs/README.md) lists every document
and says whether it is current, a specification or historical.

## Bosco, the personal assistant

Bosco is a separate program from `nav`: it runs on your Linux machine, keeps a task list and runs
the workflows you approved, and you talk to it from a browser. It is still young. Its guide is in
[English](https://withnav.dev/docs/bosco/en/introduction.html) and in
[French](https://withnav.dev/docs/bosco/fr/introduction.html); Bosco's page is in French.

## Status

WithNav is pre-1.0 and moves fast. Every release and its changes are listed in
[`CHANGELOG.md`](CHANGELOG.md).

## Contributing and community

- Ask questions → [GitHub Discussions (Q&A)](https://github.com/PixmaNts/withnav/discussions/new?category=q-a)
- Report a bug → the [bug issue form](https://github.com/PixmaNts/withnav/issues/new?template=bug_report.yml)
- Contribute → [CONTRIBUTING.md](CONTRIBUTING.md)
- Code of Conduct → [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- Report a security issue → [SECURITY.md](SECURITY.md)

## License

WithNav is dual-licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option.
