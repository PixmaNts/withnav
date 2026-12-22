# Security policy

## Supported versions

Only the latest release (the newest `vX.Y.Z` tag on `main`) receives security fixes. `develop` is
the integration branch, not a support channel.

## Reporting a vulnerability

Report privately through GitHub Private Vulnerability Reporting:
<https://github.com/PixmaNts/withnav/security/advisories/new>

Please do **not** open a public issue, pull request or discussion for a vulnerability.

Include as much of this as you can:

- the affected version and your operating system;
- how you installed it (VSIX, `nav` or `assistant` binary, built from source, Nix);
- a description of the problem;
- steps to reproduce it;
- the impact, if you know it.

## What to expect

- Acknowledgement within 72 hours.
- Triage (confirmed or not, severity, plan) within 7 days.
- Coordinated disclosure: we agree on a date with you, fix first, then publish an advisory. You are
  credited in the advisory unless you prefer to stay anonymous.

## Scope

In scope:

- the Rust core (`nav`, `nav lsp`);
- the VS Code extension;
- the web client (`webui/`);
- the personal assistant (`crates/assistant`): its server and web page, browser pairing, the encrypted
  vault, Telegram, the webhook source, the N1 worker and the updater;
- the website and documentation;
- CI and release infrastructure.

Out of scope:

- vulnerabilities in third-party models or providers reached with your own API keys;
- issues that require physical access to your machine;
- theoretical issues with no concrete exploit path in a local-first tool.

## Threat model

WithNav is a local-first tool for one person. Its realistic risks are prompt injection (instructions
hidden in a file, a web page, a mail or a tool result that steer an agent holding tools) and
supply-chain issues. Permission rules, a permission flow and then the user's answer decide the tool
calls of an agent. This is **not a sandbox**: `bash` is not confined to the workspace, and the user can
turn the checks off. See the [permissions guide](https://withnav.dev/docs/permissions.html).

Facts that matter when you assess impact:

- One WithNav server per data directory serves the terminal, the browser, the editor and `nav run`. The
  first client starts it in the background, and it keeps running until `nav serve stop`.
- That server listens on `127.0.0.1` only. No option makes it listen on another address.
- Every request that reads or changes your data requires the credential of a paired browser, or the
  server's own token, new at each start and stored in `server/owner.json` of the data
  directory, readable by your user only. A client checks that the server holds the token before
  sending it. Requests with a foreign `Host` or `Origin` are refused. Only the health check, the greeting,
  the pairing exchange, the page's own files and the single-use address of an MCP App need no token.
- `nav web` puts a single-use code in the address, valid 60 seconds. The page trades it for its own
  credential, valid 12 hours, which cannot stop the server or pair another browser.
- Secrets that nav keeps for a workspace are stored in plain text, in a file only your user can read.
- The assistant is a separate server with its own data. It listens on `127.0.0.1:8711` by default;
  `--listen` can choose another address. It speaks plain HTTP: do not expose it on an untrusted
  network, and put a trusted HTTPS proxy in front of it for remote use. Browsers must be paired. Its
  named secrets are in an encrypted vault, whose key is kept outside its data.
- WithNav has no telemetry. It contacts the model providers and MCP servers you configure, and the
  addresses an agent fetches. The assistant also contacts Telegram when you set it up, the sources you
  approve, and GitHub to look for its own updates.
