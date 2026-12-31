# A workflow step reads with native tools and keeps text

Status: accepted (owner, 2026-12-20: native tools are granted to workflows case by case). Follows
[0034](0034-workflows-as-persona-tools.md) and section 2 of the
[definition specification](../architecture/bosco-tech/03-definitions.md).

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
  permission rules are read at each call. A question to the owner is a refusal. A read needs no
  written rule, inside the folder, outside it or on the web, as in a conversation.
  *(Amended 2026-12-31: until then a file outside the folder was refused and `fetch` needed a rule
  beyond the sites the approval showed; see [0015](0015-permission-rules-and-instinct-flow.md).)*
- **A fetch nobody attends goes only where a rule was written for it** (owner, 2026-12-22). In a
  conversation the owner sees each address; a workflow may take it from a mail or a page, and one
  broad rule would then open his home server. So each request, redirects included, is checked with
  its own full address, and a host that is not public needs a rule that writes it whole. All the
  addresses a name resolves to are judged and the connection can use no others, which also closes
  the answer that changes between the check and the call. No proxy is used, as it would resolve the
  name itself. This holds for the `fetch` of an `agent` step too, which until then ran on the
  approved list of tools alone.
  *(Amended: since 2026-12-24 an approved `agent` step that lists `fetch` reads any public address, and
  since 2026-12-27 a `tool` step reads the public sites its `url` writes in plain, shown among the
  rights of the proposal. Any other address of a `tool` step, and any that is not public, still needs a
  written rule. A written `ask` or `deny` rule refuses in both.)*
  *(Amended 2026-12-31: a `tool` step reads any public address with no rule. The sites its `url`
  writes are still shown and are those between which redirects are followed. An address that is not
  public still needs a rule that writes its host.)*
- **Outside text stays marked.** What a tool, a called workflow or an agent step holding tools hands
  over, and whatever a step computes from it, marks a task's title and data as outside text, as the
  event's does. It is read from the definition, so it is the same for every run; in doubt it is
  outside. Tasks already created are not changed.
- **A read cut before its answer is made again by itself** (owner, 2026-12-30). Each tool says whether
  it only reads; for an MCP tool, that is what its server declares (`readOnlyHint: true`). The answer
  is noted as the call leaves, in a `tool` step, an `agent` step and a task alike. A read cut by the
  network, a silent server or a stop of Bosco leaves again, three times at most in all; then it
  is a failure that says no answer came, without an incident. It leaves again only to a tool that still
  says so as it leaves: a server updated meanwhile may have made it one that acts. A call that may have acted, and an MCP
  tool that declares nothing, never leaves again by itself. `EffectClass::may_leave_again` alone
  decides it.
- **One public name per right.** `native:<name>` beside `<server>/<tool>`: a server id holds no
  `:`. The rights screen lists, withdraws and names both the same way, and a withdrawn native right
  comes back only by a proposal that named it.

## Consequences

Definitions approved before keep their bytes and hash: both forms are additions, and no default is
filled in. No table changed.

The harness gives a direct MCP caller the text blocks of an answer beside its structured content,
redacted, then cut at the size of a session's output. A conversation's answers are unchanged.

`fetch` converts HTML in a child process started from the running program, which must answer the
harness's converter command: the assistant's program answers it before anything else. A page it
cannot convert within its limits arrives as flattened text after the harness's own note. A page
whose decoded text is larger than what is converted says it was cut, and `too_long` applies.

A machine that reaches the web only through a
proxy cannot fetch from a workflow.
