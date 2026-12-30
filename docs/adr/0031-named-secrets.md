# Secrets are entered in the web app, stored in a private file and named, never pasted in the chat

Date: 2026-12-20

Status: Accepted; amended by [0033](0033-encrypted-secrets-vault.md), which replaces the plain file by an
encrypted vault. Related: [0027](0027-administration-providers-models.md). Implemented on
`feat/daily`.

## Context

Provider keys were already entered in Administration and kept in `config/auth.json` (0600), never
returned. Every other secret came from the environment: the Telegram bot token
(`BOSCO_TELEGRAM_BOT_TOKEN`) and MCP headers (`{env:NAME}` in `persona-mcp.json`). An owner who
did not want to edit his service's environment had one other place to put a secret: the chat, where
it becomes ordinary text sent to the model and kept in the conversation's history, with nothing to
redact it.

## Decision

- **A named store in a private file.** Administration › Secrets writes `config/secrets.json`
  (mode 0600, written atomically, refused at start if group or world can read it). A value is never
  returned by any route, never logged and never shown again; the list gives names and dates.
- **Configurations name secrets.** `{secret:NAME}` is accepted wherever `{env:NAME}` is in
  `persona-mcp.json`; the Telegram token falls back to the secret `telegram_bot_token`. A missing
  secret refuses what names it, with the name only. Environment variables keep working.
- **The chat is not a secret channel.** The Coordinator's contract tells it never to ask for a
  secret in the conversation and to point to the screen. Since 2026-12-27 a persona can ask for one with
  `request_secret`: the owner types it in a field of the page, it goes to the vault, and the model
  learns only its name.
- **A file, not a vault.** The home is the owner's, on his machine, and its backup must carry
  everything needed to restart; an encrypted vault needs a key kept somewhere else, which is a
  later decision. A backup therefore holds the secrets file as it is (0600 in a 0700 folder).

## Consequences

- A secret can be set without touching the service's environment or the chat.
- Anyone who can read the owner's files can read the secrets, as before with `auth.json`.
- The plaintext store was later replaced by the encrypted vault of
  [ADR 0033](0033-encrypted-secrets-vault.md): named secrets now live in
  `config/secrets.vault` under a key delivered outside the home, and `secrets.json` is
  no longer read. The rest of this decision (a named store, never returned, referenced
  by name, not a chat channel) still holds; the "file, not a vault" trade-off was revisited
  there.
