# WithNav — VS Code extension

[Repository](https://github.com/PixmaNts/withnav) · [Report an issue](https://github.com/PixmaNts/withnav/issues)

WithNav pair-programming companion client. Launches the `nav lsp` language server over stdio,
renders its end-of-line remarks, offers inline suggestions from the reflex layer, forwards
diagnostics and user feedback, and hosts the Cognition chat view.

## What it shows

- **Remarks**: short end-of-line comments from the metacognition, with a verdict (useful, noise,
  dismissed).
- **Suggestions**: ghost text from the reflex layer, as native inline completion. Turn them off with
  `withnav.reflex.enabled`.
- **The Nav panel**: the conversation, in the WithNav container of the secondary side bar (view id
  `withnav.chat`, named "Nav"). It shows the same chat screen as `nav web`, in the colours of your VS
  Code theme. **WithNav: Open Settings**, or the gear in its title bar, edits the models of layers and
  agents, permissions, subagents, watchdogs and the theme.

## The Nav panel

### Tabs and the session list

- Several conversations run at once, each in its own tab with its draft, images, scroll position,
  agent and model. A dot says where each one stands: waiting for you, error, running or done. **+** in
  the title bar opens a tab; `/new [agent]` starts over in the same one. Close a tab with its cross, a
  middle click or the Delete key.
- The tabs come back after a reload of the window, and a restarted `nav` takes their conversations up
  again.
- **☰** (**WithNav: Show Sessions**) lists the workspace's conversations with their agent and model.
  It searches them by title or id and filters them: All, Active, Waiting for you, Errors; those waiting
  for you come first. From 900 pixels wide, the list is a column beside the conversation, and ☰ hides
  it. Delete a conversation from its row (the bin, or the Delete key) or with **WithNav: Delete
  Conversation…**; both ask first.

### The editor

- The box above the composer says what a message takes along from the editor: the open file, the
  selection and the open files. Untick it to send the message alone; the choice is remembered. A
  command never carries it.
- A path in the conversation, such as `src/a.py:6`, opens the file at that line, from the text, inline
  code, a link or a tool line. In running text it needs a folder in it.
- A conversation started here is one the editor shows: Nav can open a file in it.

### Writing to Nav

- **Agents and models:** the agent button, or `/agent`, opens a menu of the primary agents with their
  descriptions; the model button opens the models, grouped by gateway, with their variants. Both are
  searched by typing, and **Ctrl+Alt+F** stars the one under the cursor so that it comes first, in every
  project. **Ctrl+Alt+A** folds or unfolds all model groups. Tab on an empty message switches between
  work and route planning. A change is for this conversation and this agent; `config.json` keeps its
  own.
- **Commands:** type `/` for the list: `/model`, `/variant`, `/agent`, `/compact`, `/context`,
  `/bypass`, `/goal`, `/remember`, `/memory`, `/forget`, `/skills`, `/skill`, `/stop`, `/new`, `/help`
  and one `/<server>:<prompt>` per MCP prompt. Tab, Enter or a click completes a command; Enter then
  runs it. `//text` sends the literal `/text`. A refused command stays in the composer with the reason.
- **Delegate** asks Nav to do the work of this message itself.
- **Images:** attach, paste or drop them, at most eight per message. A thumbnail opens at full size
  beside the chat.
- **Context gauge:** the next request against the model's window; hover it for the breakdown, the
  input budget and the last request's count.

### The conversation

- Each turn says how long it took, and the strip how many messages the conversation has. Code blocks
  have **Copy**, a `diff` block is coloured, and a `mermaid` block is shown as its source.
- **Authorisations:** a card shows the reason and the command (or the file path and its content), with
  Allow once / Always / Reject and an optional message. Always is offered only when the call can save a
  reusable rule. A card never takes the keyboard, and sending a message while one waits asks first.
- A turn out of steps or held by the guard offers **Continue** and **Stop**.
- **Bypass:** the shield in the strip, **WithNav: Toggle Bypass Permissions** or `/bypass on` turn
  [bypass](https://withnav.dev/docs/permissions.html#bypass) on for the conversation on screen; the
  first time asks for confirmation. YOLO and unavailable rules are badges beside it.
- **Secrets:** when an agent asks for one, a card takes the value outside the chat. The key button in
  the strip lists and revokes the conversation's [secrets](https://withnav.dev/docs/secrets.html).
- **Subagents:** open one from its line or from the session list: its whole transcript takes the
  conversation's place, and **Back** or Escape returns. Stopping or continuing it asks for
  confirmation; its authorisations are answered in the parent conversation.
- **MCP Apps:** a tool that comes with one has **Open App**, which opens it in a sandboxed panel beside
  the chat.

## Requirements

- VS Code 1.106 or later.
- **Linux x64 and arm64:** install `withnav-linux-x64-<version>.vsix` or
  `withnav-linux-arm64-<version>.vsix` from the GitHub Release. It bundles a static `nav`; nothing
  else to install. A `withnav.serverPath` you set wins over the bundled binary.
- **Universal package** (`withnav-<version>.vsix`, no binary; macOS, Nix, development): put a `nav`
  binary on `PATH`, or set `withnav.serverPath` to its absolute path. The extension appends `lsp`;
  do not put the subcommand in the setting. Old `withnav-lsp` and `navai-lsp` paths use `nav` in
  the same directory, with a one-time notice to update the setting. Update this `nav` with the
  extension: before 0.11.1, it runs the tool calls of an MCP App without asking you.
- **Windows x64:** `withnav-win32-x64-<version>.vsix` bundles `bin/nav.exe`. Explicit paths with
  spaces need no shell quotes; the LSP starts directly. The `bash` tool needs Git for Windows. See
  the [Windows install notes](https://withnav.dev/docs/install.html#native-windows-x64).
- The "WithNav" output channel starts with the line `Using nav binary (...)`: setting, bundled or
  path.
- Node.js 22.12 or later to build.

## Build and package

```
(cd webui && npm ci)    # the panel is built from webui/src
cd vscode-withnav
npm ci
npm run compile
npm run package
code --install-extension withnav-*.vsix
```

`npm run package` bundles with esbuild the extension and its runtime dependency
(`vscode-languageclient`) into `out/extension.js`, the panel's page into `out/web/` and the settings
page into `out/`, so the `.vsix` ships no `node_modules` (`.vscodeignore` excludes them).
`vsce package` triggers `npm run compile` via the `vscode:prepublish` hook.

`scripts/package-vsix.sh <linux-x64|linux-arm64|win32-x64|universal>` (from the repository root)
writes the release packages into `dist/`. Linux variants build a static `nav` with `cargo-zigbuild`
and `zig` (or reuse `NAV_BINARY`) and ship it as `bin/nav`. Windows uses a native MSVC build and
ships `bin/nav.exe`; under Git Bash, pass the prebuilt executable via `NAV_BINARY`. Universal
packages contain neither executable; stale bundled binaries are cleared for every variant.

## How it works

- Activation: `onStartupFinished`; the client uses document selector `[{ scheme: "file" }]`.
- The panel talks over HTTP and SSE to the WithNav server that `nav lsp` connects to. Its page never
  holds the server's address or token: the extension relays its requests, to that server only.
- Server notifications handled: `withnav/remark`, `withnav/clear`, `withnav/status`.
- Client notifications sent: `withnav/feedback`, `withnav/diagnostics` (debounced 500 ms
  per uri, `file` scheme only, excluding Nav's own diagnostics), `withnav/intent`.
- Settings use `withnav.*`; explicit `navai.*` values are honored when the new key is unset, with a one-time migration notice. Configuration lives under `withnav.*` settings, sent as `initializationOptions` and via
  `workspace/didChangeConfiguration`. Setting `withnav.enabled` to false stops the server;
  toggling it back on restarts it (a failed start is retried on the next settings change).
- If the server binary can't start, the status bar shows `$(error) WithNav` with the reason
  in the tooltip — the extension stays alive.

## Commands and keybindings

| Command | Key | Action |
| --- | --- | --- |
| `withnav.markUseful` | Ctrl+Alt+Y | Rate the current remark "useful", then clear it |
| `withnav.markNoise` | Ctrl+Alt+N | Rate the current remark "noise", then clear it |
| `withnav.dismiss` | Ctrl+Alt+D | Send "dismissed", then clear it |
| `withnav.setIntent` | click status bar | Tell Nav your current goal |
| `withnav.focusChat` | command palette ("WithNav: Focus Nav Chat") | Open and focus the Nav chat view |
| `withnav.showSessions` | view title bar ("WithNav: Show Sessions") | Show or hide the session list |
| `withnav.newConversation` | view title bar ("WithNav: New Conversation") | Open a new conversation in a tab |
| `withnav.deleteConversation` | command palette ("WithNav: Delete Conversation…") | Choose a conversation and delete it |
| `withnav.toggleBypassPermissions` | command palette ("WithNav: Toggle Bypass Permissions") | Turn [bypass](https://withnav.dev/docs/permissions.html#bypass) on or off for the conversation on screen |
| `withnav.openSettings` | view title bar ("WithNav: Open Settings") | Edit WithNav settings |

The three keybindings are active only when a remark is visible (`withnav.remarkVisible` context key).

## Development

- `npm run watch` — rebuild the bundle on change.
- `npm run typecheck` — `tsc --noEmit` type check only.
- `npm test` — extension-host tests against a fake `vscode`; the panel's own tests are in `webui/`.
- Output channel "WithNav" shows the LSP traffic log.

## Settings

| Setting | Default | Description |
| --- | --- | --- |
| `withnav.enabled` | `true` | Enable Nav |
| `withnav.serverPath` | `nav` | Binary (PATH or absolute), launched with `lsp`; when unset, the bundled `bin/nav` is used if present |
| `withnav.idleMs` | `3000` | Idle delay before Nav may speak |
| `withnav.minChangedLines` | `3` | Minimum changed lines to consider speaking |
| `withnav.cooldownMs` | `20000` | Cooldown between remarks on one file |
| `withnav.reflex.enabled` | `true` | Offer inline suggestions from the reflex layer |
| `withnav.chat.fontSize` | `14` | Text size of the panel in pixels, from 11 to 22; the whole panel scales with it |
