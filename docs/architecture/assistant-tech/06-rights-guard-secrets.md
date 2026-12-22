# Technical specification 6: rights, guard and secrets

Status: **in service in part**. Planned: temporary rights, provider keys in the vault, rotation of the vault
key, a one-time entry link. Product specification: [assistant-engine.md](../assistant-engine.md)
(sections 6.3, 7).

**What this document does not promise.** A persona may be granted a general shell (`bash`) and local MCP
programs. Neither is confined: both run with the account the service runs as. The limits on files apply to
the file tools only (section 3).

## 1. Rights

- A **persona's rights** are in its definition file, `config/personas/<id>.md`, edited by the owner. They are
  read at each call.
- A **workflow's rights** are `grant_right` rows of each approved version: one per tool of a `tool` step, and
  one `execute` row per persona allowed to call it.
- Approving a new version does not revoke the rights of the old one: its unfinished runs keep them
  ([ADR 0024](../../adr/0024-workflow-modification.md)).
- **The owner withdraws** a workflow's right, or an « Always » rule, in Administration › Droits. The
  withdrawal covers every version and applies at the next call. The right comes back only through a card that
  names it.
- The tools of an `agent` step have no row of their own: the approved version is the grant.
- **A refusal after a withdrawal does not count** toward a workflow's three failures: one withdrawal must not
  invalidate a workflow.

**Temporary rights** are planned: given to a persona through a card, until a date or the end of one exact
task. Such a right never authorizes another task, never survives its task, and never revives when the task is
reopened. Its expiry is compared at the moment of the call, not by a cleanup job.

## 2. The guard

| Path | Checked before the call |
| --- | --- |
| `tool` step of a workflow | the version's right, in the transaction that records the call and issues a permit; then the persona's own grant and its written permission rules. What would ask the owner is refused |
| `agent` step of a workflow | the tool is listed in the approved step; file tools stay in the persona's folder; `fetch` needs a written rule for each address; a workflow tool needs the persona's `execute` right. Each call is recorded before it starts. No permission question is asked |
| Persona's conversation or task | the tool gate, then the harness's permission decision |

A **permit** is a value that only the guard's transaction can create. The function that calls the tool takes
it by value, so a forgotten check does not compile, and one permit serves one call.

**The tool gate** (`crates/assistant/src/grants.rs`) is the assistant's policy on every action of a persona's
session. The harness consults it when it offers a tool, before the permission decision, before a skill is
read, before a question to a human, before an « Always » rule is saved, and immediately before a tool runs.

- **It only narrows.** It grants nothing that the harness would refuse.
- **It fails closed**: an error or an unknown session is a refusal.
- **It does not replace the permission decision.** The decision alone would not be enough: several calls run
  without asking it (a read inside the folder, an « allow » rule, the tools that drive a subagent), and a
  withdrawn right must reach the next call.
- **It is not a wrapper around each tool.** A refresh of an MCP server's tools would install unwrapped ones,
  and loading a skill or asking a question is not a tool call.
- A session with a gate refuses the harness's two modes that skip permissions (yolo and bypass).
- A subagent shares its parent's gate.

In the owner's conversation, a permission question becomes a card the owner answers in the web app. In a turn
the owner is not part of, it stops the turn and the task ends `blocked`.

**Changing the harness for the assistant.** WithNav's `nav` runs on the same harness. A change made for the
assistant is a new option that is off for `nav`, which must keep the same outcomes and the same order of
events. Different behaviour for the assistant is written on its side, never by moving a default of `nav`.

## 3. Fixed floor and the persona environment

**File tools** (`read`, `grep`, `glob`, `write`, `edit`) are confined.

- **Refused everywhere, without a card**: a credential; the assistant's configuration, definitions, data and
  backups; WithNav's folders and those of the assistant's earlier names; a search that would reach one of
  them; a `glob` pattern that climbs out; a write into a skill or agent folder (`.agents`, `.claude`,
  `.opencode`, `.skills`); a path whose link leads elsewhere or nowhere.
- **Inside the persona's folder**: the permission decision applies as in `nav`.
- **Outside it**: in the owner's own conversation, the call may raise the owner's card. A write is then
  allowed once, never by a lasting rule. In a turn without the owner it is refused.
- The path checked is the one the tool will use, links resolved. It is checked again when the call runs, and
  a call whose path now leads to another file is refused. A hostile change between that check and the write is
  out of scope.
- A session has no temporary folder where a write would skip the decision.
- Whether the owner is present is fixed by the host, never read from a session or a model.

**`bash`** may be granted to a persona by name; no built-in persona holds it. It starts in the persona's
folder but is **neither confined to it nor a sandbox**: a command can read, write and reach the network as the
service's account can. A persona calls it in the owner's own conversation only, through the permission flow;
its card is answered once, never « Always ».

**`fetch`** may be granted the same way. It reads any http(s) address, the local network included, after the
same permission flow.

**An approved `agent` step** may list `bash`, `write`, `edit` and `fetch`. The card names them and says they can
act outside. The approved version is the permission: nobody is asked at run time. The file tools stay in the
persona's folder and `fetch` follows written rules
([ADR 0037](../../adr/0037-workflow-native-tools-and-text.md)); `bash` has no such limit.

**MCP servers** are HTTP servers or **local programs**, declared by the owner in `config/persona-mcp.json` or on
the page, which shows a program's exact command and asks for a confirmation. A program gets a small base
environment and its declared variables, and runs with the service's account.

**Never granted**: `request_secret`, which stores values in the harness's plain-text store, the editor's tools,
and the harness's own memory tools.

So the fixed floor of the product specification (7.4) holds for the file tools. It is not a limit on `bash` or
on a local MCP program. Grant them as you would give access to the account.

## 4. Owner identity and cards

- **Only the owner answers a card**: in a paired browser, or with a Telegram button pressed by the owner's
  account in a configured chat. The API's bearer token only reads.
- **Only an authenticated owner speaks as the owner.** A message becomes the owner's words (`OwnerText`) after
  a paired browser's request with its header and origin, or a Telegram message of the configured owner. The
  bearer token is a machine credential: a script that holds it must not speak as the owner.
- **Expiry is judged when the answer is processed.** An answer counts only for a pending card, bound to exactly
  what it showed, and applies once.
- Telegram answers the questions of `ask` steps only.

## 5. Network exposure of the web app

`assistant serve` listens on the local machine by default (`--listen`, `--public-origin`). The session cookie is
`HttpOnly` and `SameSite=Strict`, and `Secure` when the public origin is `https`: an unconditional `Secure` would
break a plain HTTP listener on a private network. A change made from the page needs an `Origin` equal to the
configured one. Forwarded headers are never read, and there is no trusted-proxy setting.

## 6. Secrets

[ADR 0033](../../adr/0033-encrypted-secrets-vault.md) is the reference for the vault, its key and its states.

### 6.1 What is in the vault

The owner's **named secrets**, typed in Administration › Secrets in a paired browser. A configuration uses one by
its name: `{secret:NAME}` in `config/persona-mcp.json`, for HTTP headers and program environments, and the
Telegram token as a last resort. A named secret has no scope and no expiry date.

**Provider keys are not in the vault.** Keys typed in Administration are stored in clear in `config/auth.json`
(mode 0600). A key may also come from a systemd credential or the environment.

The Telegram token and the vault's own key are best delivered outside the vault, so that a locked vault does not
silence Telegram.

### 6.2 Masking

The answers of an MCP server are cleared of the values declared for that server, raw or JSON-escaped. Base64,
percent-encoded and hexadecimal forms are not recognised, and the other values of the vault are not searched
for. **Masking is not a confidentiality boundary**: a service can return a secret in a form nobody recognises.
Giving a secret to a server means trusting that server with it.

### 6.3 Planned

- **Provider keys in the vault.** They may then reach only the transport that sends the request, never a tool, a
  transcript, an event or a log.
- **Rotation of the vault key**: both keys given at one start, and everything encrypted again in one
  transaction before the workers start.
- **A one-time entry link** sent on Telegram: for a paired browser, bound to one name, used up by the submitted
  form and not by a page load, so that a link preview consumes nothing.
