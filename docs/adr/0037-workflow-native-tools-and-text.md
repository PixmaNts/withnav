# A workflow step reads with native tools and keeps text

Status: accepted (owner, 2026-12-20: native tools are granted to workflows case by case). Follows
[0034](0034-workflows-as-persona-tools.md) and section 2 of the
[definition specification](../architecture/assistant-tech/03-definitions.md).

## Context

A `tool` step could call MCP tools only, and only those answering with structured content. Reading a
note in the persona's folder needed a whole `agent` step, a billed model turn, to copy a file. Many
tools answer with plain text, which failed the step after the call had been made.

## Decision

- **Text is declared, never guessed.** `text` replaces `result`. It gives a size and says what a
  longer text does: fail the step, or be cut with `truncated` set. Text is not parsed; a `transform`
  step does that. A step that declares fields behaves as before.
- **What a tool left out counts as cut.** A listing stopped at its own limit is refused or marked
  exactly like a text over the size.
- **A closed list of native tools that only read.** `read`, `grep`, `glob` and `fetch`. Nobody
  watches a run and no model judges the step, so tools that write or run commands are refused at
  validation, whatever the persona holds.
- **The same checks as an MCP call.** The right `native:<name>` belongs to the approved version and
  is checked in the transaction that records the call. The persona's definition, grants, gate and
  permission rules are read at each call, and the folder limit is the one of unattended turns. A
  question to the owner is a refusal. A read inside the folder needs no written rule, as in a
  conversation; `fetch` does.
- **A read may be repeated.** It is recorded as an effect of class `read`: a crash repeats it, and a
  missing answer is a failure without an incident. MCP calls keep their rule: never sent twice.
- **One public name per right.** `native:<name>` beside `<server>/<tool>`: a server id holds no
  `:`. The rights screen lists, withdraws and names both the same way, and a withdrawn native right
  comes back only by a card that named it.

## Consequences

Definitions approved before keep their bytes and hash: both forms are additions, and no default is
filled in. No table changed.

The harness gives a direct MCP caller the text blocks of an answer beside its structured content,
redacted, then cut at the size of a session's output. A conversation's answers are unchanged.

`fetch` converts HTML in a child process started from the running program, which must answer the
harness's converter command: the assistant's program answers it before anything else. A page it
cannot convert within its limits arrives as flattened text after the harness's own note.
