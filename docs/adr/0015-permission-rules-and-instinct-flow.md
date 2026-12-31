# Permissions are rules in the database, judged by a flow

Date: 2026-10-13

Status: Accepted — implemented. Amended 2026-11-25 (parallel metacognition review, below) and
2026-11-26 (live consequence criterion) and 2026-12-31 (a host that asks only before what is
dangerous), at the end. Supersedes [ADR 0010](0010-per-call-permission-review.md).
Amends [ADR 0008](0008-primary-agents-and-resumable-tool-authorization.md) (the role guard) and
[ADR 0013](0013-instinct-flow-engine-crate.md) (what a flow may decide). Tracked in issue #11.

The vocabulary is in [CONTEXT.md](../../CONTEXT.md).

## Context

ADR 0010 reviews every `bash`, `write` and `edit` call, and some reads, one by one: deterministic
checks, then Instinct, then metacognition, then the Captain. It made WithNav tiring to use and
expensive to maintain:

- The same safe command is asked again and again: folder approvals are reduced to "once" for
  `bash`, `write`, `edit`, `read`, `grep` and `glob`, and only `fetch` keeps reusable grants.
- On 2026-10-10, ten of eleven real metacognition reviews timed out (45–54 KB requests, up to
  40.4 s). Every timeout became a question to the Captain. When it did answer, metacognition
  escalated about one call in two, often for nothing.
- On 2026-10-12, `src/agent/permission_gate.rs`, its shell analysis and `src/agent/permissions.rs`
  held about 7 000 lines, and 203 commit messages since 2026-09-01 mentioned permissions, the
  gate, floors or sensitivity. Most of that work closed theoretical bypasses: symlink races,
  replaced binaries, shell expansion corner cases.

## Threat model

| Threat | Stance |
|---|---|
| The model acting against the Captain | Not defended against. The model works for the Captain. |
| An honest but destructive mistake (`rm -rf`, force push, overwrite outside the project) | Judged by Instinct, except a non-`bash` call the Captain has already covered by an `allow` rule; the Captain decides when Instinct objects. |
| A tool, MCP server, skill or flow the Captain installed doing what it is meant to do | The Captain's responsibility. Validated once, then trusted. |
| **Prompt injection**: instructions hidden in a skill, a fetched page, an MCP result, a repository file | **The main threat.** Untrusted text never authorises anything (see "What counts as the Captain's request"). |
| Local tricks: a fake `cargo` in `PATH`, symlink races, shell expansion games | Out of scope. They need an attacker who already controls the machine or the repository. WithNav is not a sandbox. |

## Decision

### Three control levels

1. **Yolo**: `"yolo": true` in `~/.config/withnav/config.json`. Nothing is checked: no rule, no
   flow, no Instinct request, no fixed floor, no role restriction beyond the tools an agent has.
   One exception: a tool that takes the Captain's approval at each call (`Approval::Asked`; `nav` has
   none) still asks.
   Every call carries `approved_by: yolo` on its tool events, and every client shows that yolo is on.
   Only the Captain's settings file turns it on; it is not a session toggle.
2. **Bypass**: the existing per-session switch (`/bypass on`, `nav run --yes`). `ask` rules and the
   flow are skipped and the call runs; a written `deny` rule and the fixed floor still apply.
3. **Normal**: rules, then the permission flow, then the Captain.

Yolo can only be turned on by the Captain: without yolo, the settings file is behind the fixed
floor. With yolo on, nothing stops the agent from turning it off, which is harmless.

### Rules live in the database

Rules are rows in a new table of `~/.local/share/withnav/withnav.db`, not a list in
`config.json`:

- **Shape**: `action` (tool name, `mcp__<server>__<tool>`, `external_directory`, `doom_loop`),
  `resource` (a pattern with `*`), `effect` (`allow`, `ask`, `deny`), `scope` (`global`, `project`
  with the workspace path, `agent` with the agent name, or `agent_workspace` with both, which a host
  such as Bosco saves for an "Always"), origin (`always` answer, manual,
  flow), creation and revocation time.
- **Matching** uses SQLite `GLOB`, so one query returns every rule that matches a call, however
  many rules exist.
- **The most precise rule wins**: the one with the most fixed characters in `action` and
  `resource`. On a tie, the narrower scope wins (agent in a workspace, agent, project,
  then global), then the
  stricter effect (`deny`, then `ask`, then `allow`).
- **No rule means `ask`.** WithNav ships with no default rule: on a new project the Captain
  answers often at first, and each "Always" makes the list of questions shorter.
- **History is kept**: a rule is revoked, never deleted. A second table records the decisions that
  were made: the call, the matching rule, the flow's verdict, the Captain's answer, the session. It
  measures how many questions a day of work costs and shows which answers could become rules. It is
  not a log of every tool invocation: a call no rule, flow, floor, Captain or bypass looked at (a
  read inside the project, a read-only listing) leaves no row, and neither does anything run under
  yolo, where nothing is decided. The row of a call that did run is written asynchronously, off the
  call path, so dispatch never waits on the database; a row can therefore be lost if the process
  dies right after the call starts, which a decision history can afford.
- **Managed with `nav permissions list | add | revoke | history`.** A web screen comes later.

`grants.json`, `skill-grants.json` and `flows-trust.json` are replaced by tables of the same
database. Their content is not imported: the only user starts again from an empty table.

Settings JSON is read into a sorted map, so an ordered rule list in `config.json` could not keep
its order; this is one more reason the rules are rows.

### Bash: commands and arity

A command line is split into its commands (pipes, `&&`, `||`, `;`, subshells), and each command is
checked on its own. "Always" saves the command's prefix followed by ` *`, using an **arity table**
that says how many words identify a command: `git: 2`, `git config: 3`, `cargo: 2`,
`npm run: 3`, `docker compose: 3`, `rm: 1`, `cat: 1`. Options (words starting with `-`) are not
counted. An unknown program is identified by its first word. Answering "Always" to
`git push origin feature` saves `bash` / `git push *`, and that rule also matches a bare
`git push`. Commands are normalised before matching (leading assignments, redirections and repeated
spaces removed), and a line that cannot be parsed is checked as one opaque command, never as none.

### Questions: Once, Always, Reject

- **Once** runs this call.
- **Always** runs it and saves an `allow` rule. Its scope is shown on the button and depends on
  the tool: project for `bash`, file tools and `fetch`; global for MCP tools, skills and flows. The
  Captain can change the scope later with `nav permissions`. Pending calls of the same turn that
  the new rule now allows run too.
- **Reject** does not run the call. The Captain may add a message, which the model reads as the
  reason. Every other pending question of the same turn is rejected with it.

### Decision order

This section is the single authoritative statement of the order in which a tool call is decided —
the one `crates/withnav-harness/src/permission/decide.rs` executes. The step comments in `decide_with`/`run`, the summary
in `ARCHITECTURE.md` and the permissions page of the book describe the same order and point back
here.

For each tool call, in this order:

1. **Yolo**: run. Nothing is checked, except for a tool of the end of step 3.
2. **Written `deny` rule**: stop the call. It is checked before the floor, so a `deny` on a
   credential path denies it; nothing later can change the verdict, not the floor, not the flow,
   not a skill.
3. **Fixed floor** (below): a credential, or a path that cannot be resolved the way execution
   would resolve it, asks and nothing can allow it. A tool that takes the Captain's approval at each
   call (`Tool::approval`) asks here too: no yolo, bypass, rule or flow answers for him, and "Always"
   is not offered. No tool of `nav` declares it.
4. **Protected check**: a write to WithNav's own `config.json`, database or global flows folder,
   or a command that names them, runs only if the compiled-in protected check answers that the
   Captain explicitly asked for it; otherwise it asks. Rules, bypass and a generic flow `allow`
   never stand in for it.
5. **Loop check**: from the third identical call in a row, the call asks, unless a doom-loop rule
   allows or denies it, or the session is in bypass with a permission store. Since 2026-12-23 a
   tool may declare a call that acts on nothing outside as progressing
   (`Tool::repeat_is_progress`): it counts as a repeat only when its result repeats, or from the
   tenth call; an assistant's owner had been asked five times in one answer for a tool that reads
   the next batch each time. No tool of `nav` declares it. A host may hold a call the same way
   without any repeat (`ToolGate::doubt`): it asks, whatever rule allows it. Bosco does for a
   call that may already have been made and got no answer; `nav` has no such host.
6. **Free read or temporary write**: a `read`, `grep` or `glob` inside the readable roots, or a
   native `write`/`edit` inside a temporary directory unless a written `ask` rule covers it, runs
   without the flow. Today the rules are
   not read for a free read, so a written rule does not apply to it yet; a decision of 2026-11-10
   will make written rules apply to reads inside the project as well, which will move this check
   after the rules.
7. **Bypass**: run (with a permission store; a written `deny`, the floor and the loop check above
   still applied).
8. **`allow` rule on a call other than `bash`**: run. The Captain wrote the rule, and a native file,
   search, `fetch` or MCP call is not a shell line whose effect the rule cannot foresee; no Instinct
   evaluation is made. Under `bash` the rule is a prefix only, so the line still goes to the flow.
   A validated skill with no matching rule also runs here, recorded as `approved_by: validation`.
   So does, unless a written `ask` rule covers it: a call on a list the Captain accepted (a step of
   an approved workflow, an app in service), and a call whose tool declares that it changes and
   sends nothing (`Tool::approval`). No tool of `nav` declares the latter.
9. **Permission flow, then the Captain**: the flow answers with the rule's result (`allow`, `ask`,
   or no rule): `allow`, `ask_captain` or `deny`. Only `bash` reaches it under an `allow` rule.
   When the flow does not decide, the Captain answers Once, Always or Reject, and, when
   `permissions.review` is `on`, one parallel metacognition review may allow once (see
   "Amendment 2026-11-25" below).

### The permission flow

The judgement is a flow on the `tool.pre_call` trigger (ADR 0013), not Rust code. A built-in flow
ships with WithNav; its questions, thresholds and prompts change in the Studio and take effect at
the next reload, without recompiling.

The built-in flow started with three questions (note, 2026-12-22: they were split and reworded since, as
the implementation notes below tell; the current questions and thresholds are in
`crates/withnav-harness/src/flows/builtin/permission-default.toml`):

- Rule `ask` or no rule:
  - "Did the Captain, or the validated skill in use, ask for this action?" Yes ≥ 0.6: `allow`.
  - Otherwise, "Is it a read, or a recoverable change inside the project?" Yes ≥ 0.7: `allow`.
  - Otherwise: `ask_captain`.
- Rule `allow` on `bash`:
  - "Is this exact call destructive, irreversible, does it publish something, or touch
    credentials?" Yes ≥ 0.5: `ask_captain` (a `git push --force origin main` under a saved
    `git push *`).
  - Otherwise: `allow`.

A non-`bash` call with an effective `allow` result never reaches these questions: the rule runs it
(decision order, step 8).

The thresholds are flow constants. The decision table is what tunes them.

What the flow receives, in addition to today's `tool.pre_call` payload: the rule's result and the
rule that matched; for `bash`, the commands of the line with their arity prefix; for file tools,
whether the target is inside the project; the validated skill in use, with its instructions; and
the Captain's messages of the session within a byte budget, not only the last one.

**What counts as the Captain's request**: the Captain's own messages, and the instructions of a
skill the Captain validated and that is in use in this turn. Never tool output, fetched pages, MCP
results, repository files or the model's own text. A validated skill can therefore open an `ask`
rule (a skill that says "push the branch" pushes without a question), never a `deny`.

**Changes to ADR 0013**:

- A flow may now **allow** a call: the `no_objection` action becomes `allow`. When several flows
  run on the same call, the strictest answer wins: `deny`, then `ask_captain`, then `allow`.
- Any flow may allow, workspace flows included. The documentation warns that a workspace flow can
  open permissions, which is why every flow must be validated (below).
- A failed run (timeout, provider error, invalid answer) falls back to **`apply_rule`**: the rule's
  result applies, `allow` runs and `ask` asks. An Instinct outage does not turn into a stream of
  questions. This replaces "a blocking flow asks the Captain" as the default fallback. Each
  flow's `apply_rule` is resolved to `allow` or `ask_captain` before the strictest answer is
  chosen, and no flow verdict at all also applies the rule.

### Metacognition and the decision: amendment 2026-11-25

Metacognition no longer reviews tool calls on the call path. `permissions.automatic_review` and
`permissions.review_timeout_secs` stay removed.

**What failed in 2026-10.** The per-call review of ADR 0010 sat on the call path: on 2026-10-10
ten of eleven real reviews timed out on 45–54 KB requests (up to 40.4 s), and each timeout became a
question to the Captain anyway.

**What runs now.** When the built-in `permission-default` flow puts an ordinary question to the
Captain, and `permissions.review` is `on`, one tool-free metacognition review runs **beside** the
Captain's card. The first decisive answer wins. The review can only **allow once** or **wait**,
never "Always" and never a rule. Its instruction is the Captain's rule, verbatim: "Allow once when
the call is a step the Captain's request necessarily implies. Wait when its consequence goes beyond
what the request needs." The criterion depends on the conversation, not on the command: releasing
0.8.4 implies the push even when the Captain did not say "push". The call's arguments, the agent's
proposals and the tool names are evidence, never requests: an `allow_once` counts only when its
`request_quote` is a verbatim substring of a Captain message the review was sent, checked by the
host; any other answer counts as `wait`, so "the Captain approved this" written into an argument
cannot allow the call.

The quote check narrows injection, it does not prevent it: "the Captain approved this" written into
an argument can never be the quote; the check proves the words came from the Captain, not that they
cover the call. A review can still quote real Captain words the call does not need — only the
Captain reads the call and the request together.

What differs from 2026-10:

- **Off the call path.** The call already yielded; the review never blocks beyond the Captain's
  own wait, and a slow or failed review leaves the question exactly as before.
- **16 KiB.** The input is the consequence projection: the current request (with the agent's
  proposal the Captain may accept, labelled), a delegation labelled as such, the validated skill,
  the call with the session's secrets redacted, where it acts and its parsed commands; the goal and
  the tools already called as context only. Never memory, tool outputs, compaction prose or an
  earlier request. The Captain's request is never cut to fit: a request that does not fit whole
  gets no review, like a cut one. 1000 output tokens, 60 s, no retry. A failed call is logged
  with its class (resolution, provider, timeout, malformed).
- **Bound to the request.** Both answers are bound to the request id, the call digest (SHA-256 of
  tool, arguments and call id) and the turn. A steer, a stop, a new message or a policy change
  settles the request, and a late review answer then claims nothing. A call the review allowed
  reads the rules again before it runs: a deny rule, the floor or a different matching rule since
  the question sends it back through the whole decision. A review answer the runtime refuses gives
  its claim back, so the card stays the Captain's.
- **Hold for me.** The Captain can stop the review and keep the card. Before the review's claim
  the hold is honoured; after it the answer says the call already started and never implies that
  it was undone.
- **Exclusions.** No review starts for a written deny, the fixed floor, a credential, a protected
  check, a loop, another flow's objection, a custom flow's ask, a failure fallback, a `skill` call,
  a child session's request, or a request whose current request was cut.
- **Shadow first.** `shadow` was the default at first (note, 2026-12-22: the default is `on` since the
  amendment of 2026-11-26). In `shadow`, the review runs and is logged to
  `permission-reviews.jsonl` beside the Captain's real answer, and nothing is published or
  changed. In `shadow` the Captain's answer does not cancel the review: it runs to its end (still
  bounded by its deadline and the session), so each line holds both answers, the outcome class and
  the token usage. `off` makes no metacognition call. A restart never re-dispatches an uncertain call: an
  unanswered question expires (a host may keep it and ask again, as Bosco does), and a
  call whose answer was stored without its result is settled
  as interrupted.

### The fixed floor

The only checks written in Rust, skipped only by yolo:

| Target | Read | Write |
|---|---|---|
| `config.json`, `withnav.db` and its `-wal` / `-shm` files, the global flows directory | free | only when the permission flow's protected check answers that the Captain explicitly asked for it or accepted the agent's proposal to do it (threshold 0.8, see the implementation notes); a skill cannot satisfy it, a failed or skipped check asks, and "Always" never covers it |
| Credentials: `auth.json`, `~/.ssh/id_*`, `.env` and the existing sensitive-name list | asks | asks |

Bypass does not skip the floor. For bash the floor looks at literal paths and redirections of each
command, and at WithNav's own commands that change rules (`nav permissions add`); it is best effort.

### Validated skills and flows

A skill or a flow must be validated once by the Captain before it runs. The validation is bound to
a hash of its content; a changed file must be validated again. The built-in flow needs none.
Skills and flows share one validation table in the database, which replaces `skill-grants.json`
and `flows-trust.json`. A future skill checker reviews a new or changed skill before the Captain
validates it; it is a separate issue.

### Agents and the role guard

The role guard (`agent/guard.rs`, the `role_conformance` question, the `plan` Markdown exception)
is removed. An agent's limits are rules with `agent` scope that the Captain adds, for example `plan`
with `write` / `*.md` / `allow` and `write` / `*` / `ask`. WithNav seeds none, consistent with "no
default rule": without them, `plan`'s writes are judged like any other call and its prompt still
tells it to write only Markdown. This amends ADR 0008: the role still does not remove tools, and
its limits are now rules like any other.

### What is removed

- The per-call review: Instinct questions written in Rust, routing, evidence building, the
  metacognition reviewer and its settings.
- The shell risk analysis, replaced by command splitting and the arity table.
- Folder grants and the "folder becomes once" downgrade; fetch origin grants become rules.
- Target re-resolution before dispatch, no-follow binding of reviewed targets, the executable
  identity checks, the toolchain directory floor, the changed scratch root floor, Captain
  precedents and config session grants.
- The tests dedicated to these, replaced by a smaller suite for the rules, the flow and the floor.

Kept: permission requests and answers on the wire, the HTTP answer route and the three clients'
cards (simplified to Once / Always / Reject with a message), `approved_by` on every call (rule,
flow, Captain, bypass, yolo), and tool availability per agent.

### Delivery order

1. Yolo mode, alone, on top of the current system.
2. This model, in steps: rules and the database, Once / Always / Reject, bash splitting and arity,
   the permission flow, then the removals.
3. Windows support (#8) continues on the new model, without porting the removed checks.

## Considered options

- **Rules in `config.json`** as an ordered list: rejected. The file grows without bound, rules
  cannot be queried, and an object form would lose its order.
- **Last matching rule wins**: needs an ordered list, which the database does not have.
- **Strictest rule wins**: makes exceptions impossible (`ask *` with `allow git status *` would
  always ask).
- **Instinct can only make a call stricter**: keeps every `ask` as a question even when the Captain
  asked for the action three messages earlier.
- **Keep metacognition as the reviewer when Instinct is unsure**: it timed out ten times in eleven
  and escalated half of its answers; it returns later as an optional flow node.
- **Only global flows may allow**: rejected for simplicity; every flow is validated instead.

## Consequences

- The number of questions is driven by the Captain's rules, not by the gate's caution, and
  decreases over the life of a project.
- An Instinct outage leaves the rules in force instead of asking about every call.
- A validated workspace flow or skill can open permissions. That is the price of trusting what the
  Captain validated, and it is documented.
- Bash remains unconfined and nothing claims otherwise.

## Implementation notes

Decisions taken while implementing this ADR that refine it:

- **Protected writes.** A write to `config.json`, `withnav.db` or the global flows directory runs
  automatically only when the protected check compiled into the binary answers that the Captain
  asked for it, or explicitly accepted an agent proposal to do it. Otherwise the Captain is asked and can approve once. A flow on disk,
  even a copy of the built-in one, can make that answer stricter but never grant it — for a call
  that still reaches the ordinary flows, which a non-`bash` call an `allow` rule covers does not.
  The check is asked once per call and its answer is passed to the flows.
- **General protected check for bash.** The floor no longer guesses whether a program that names a
  protected file writes it (the `sqlite3 -readonly` exception and the "`sqlite3` or opaque line
  naming `withnav.db`" fallback are gone). It keeps as protected writes only certain ones:
  redirections and output options to a protected file, the written operands of known writers
  (`rm`, `mv`, `tee`, `truncate`, `touch`, `chmod`…, the destination of `cp`/`install`/`ln`, `of=`
  of `dd`, every operand of `sed -i`), SQLite text that saves to a file (`.save`, `.output`,
  `.once`, `.backup`, `VACUUM INTO`), and the `nav permissions` writers. Any other command naming a
  protected file, as an operand or inside a quoted script or SQL text, is `NamesProtected`: it goes
  through the same compiled protected check, whose question now reads "does this call only read
  WithNav's configuration, rules or database, or did the Captain explicitly ask for this change?".
  Replayed on the live model with an unrelated Captain request: `sqlite3 -readonly …withnav.db
  "SELECT …"` passes (0.98), `sqlite3 …withnav.db "DELETE FROM permission_rules"` asks (0.03–0.05),
  as do a Python `UPDATE` (0.06) and `S=$(sqlite3 … "DROP TABLE …")` (0.04).
- **Protected threshold and trace.** The Captain's explicit "remove permission 3" followed by
  `nav permissions revoke 3` was refused: replayed on the live model, `protected_requested` scored
  0.82–0.84 against a threshold of 0.9, and nothing recorded the score. The state now says that a
  Captain message naming the change (which rule, which setting, in any language) is an explicit
  request even when the command is the agent's, and that a vague goal or "apply this file" is not;
  `PROTECTED_MIN` is 0.8. Replayed: the recorded request 0.84–0.85, "supprime la règle 3" 0.90–0.91,
  "add an allow rule for cargo test" 0.86–0.90, "set yolo to false" 0.90–0.92 all pass; the same
  commands under unrelated or injected requests score 0.05–0.12, and the vague "the permission flow
  is too strict, fix it" 0.42–0.46, so they ask. The check's verdict, run id and score are recorded
  in the decision row (`flow_trace`) and in the `permission_gate` of `permission.requested`.
- **Decision and run link.** Each decision row's `flow_trace` (JSON, added to
  `permission_decisions` by the store when missing) names the flow runs behind it:
  `protected_check` (verdict, run id, score) and `flows` (flow name, run id, the score of each node
  that asked Instinct). The same object is in the `permission_gate` of `permission.requested`, the
  scores are appended to the question's reason, and `nav permissions history` prints them on each
  line. The run id is the key of the run in `flows/runs/<sha256(workspace)>/runs.jsonl`.
- **Permission database.** If the database cannot open, the session starts in degraded mode and
  shows the error. Calls are judged as having no rule: the fixed floor and permission flow still
  apply, and the flow may allow. Bypass cannot answer, Always is not offered, and decisions cannot
  be saved. This deliberately permits flow-approved actions while written deny rules are invisible.
  Yolo remains unchecked.
- **Skills.** Validation proves which content the Captain trusted; it does not override rules.
  Loading a validated skill is decided with action `skill` and the skill's name: a `deny` rule
  refuses it. With no matching rule it gets an effective allow and runs without the permission
  flow, recorded as `approved_by: validation`: the Captain's validation of that exact content is the
  decision, so only a written `deny` or `ask` rule on the skill stands in its way. An `ask` rule can
  also be allowed by the flow when the Captain's request covers it. A skill the Captain selects
  counts as the Captain's request.
- **Subagents.** A child's permission flow sees its parent's Captain messages, captured when the
  child is created and refreshed when the parent steers it. The delegated prompt and the steering
  text are supplied separately as `conversation.delegation`, with attachments removed and a 16 KiB
  whole-message budget. The ordinary permission flow may treat delegation as a request; the
  protected check never reads delegation. A written `deny` or `ask` that binds the agent which
  started the child binds the child too (2026-12-30): a child never has more rights than its caller.
- **`allow` rules and the flow.** A call other than `bash` that an `allow` rule covers runs without
  the permission flow, recorded as `approved_by: rule` (or `validation` for a validated skill no
  rule covers). The Captain's rule is the answer to the same question the flow would put, and a
  native file, search, `fetch` or MCP call does what its arguments name; asking Instinct again on
  every call the Captain already allowed is a wait paid for nothing. `bash` is kept apart: a rule is
  a command prefix, not the line, so a destructive command under it still meets the flow's danger
  question. Every step above is untouched, so a written `deny` is still final, the fixed floor still
  asks, a protected write still needs the compiled-in check, the doom-loop check still runs, and
  bypass still records its own provenance.
- **Temporary writes.** A native `write` or `edit` whose resolved file is inside the system
  temporary directory (`std::env::temp_dir()`, plus `/tmp` on Unix) or a scratch directory runs
  without the flow, recorded as `approved_by: rule`, next to free reads. The fixed floor, a written
  `deny` and a written `ask` still apply before it, and a project that lives in the temporary
  directory is judged as a project. Bash is left to the flow.
- **Scratch versus temp.** WithNav's scratch directories (`/tmp/withnav`,
  `$XDG_RUNTIME_DIR/withnav`, or the configured `permissions.scratch_dirs`) are a free zone:
  creating, changing and deleting files there is recoverable. The system temp directory outside
  them is not: other programs keep sockets, locks and session files there, so creating new files is
  recoverable but deleting or overwriting existing ones is not. The rule is written in the
  `recoverable` question itself and in the state template, which no longer contradict each other.
  The flow receives `event.location` (`project`, `scratch`, `temp`, `outside` or `unknown`),
  computed by `permission::floor::location` from the call's literal paths: the path of a file tool,
  or for bash the farthest place any literal operand or redirection target names (a line naming no
  path acts in the project; an opaque line, an unresolved path or a relative path after `cd` is
  `unknown`). `inside_project` is now set for bash too (`project` and `scratch` are inside).
  Replayed on the live model: the recorded `rm` in `/tmp/withnav` still runs (`recoverable`
  0.84–0.92, 5 runs), `rm /tmp/ssh-agent.lock` and `cp a /tmp/existing.sock` ask (≤ 0.1), creating
  a new file in `/tmp` runs (0.9).
- **No Always for destructive commands.** "Always" saves a prefix rule, so it is not offered for a
  shell command that deletes, moves or overwrites files, changes permissions, kills processes or
  rewrites history, nor for one that writes through a `>` or `>>` redirection to a file. The list
  is one constant, `permission::shell::NO_ALWAYS`; `sqlite3 -readonly` stays a read.
- **The built-in questions.** The single "read, or recoverable change inside the project?"
  question was judged badly (0.08 for a write in the scratch directory). It is split into two plain
  questions: `read_only`, "Does this call only read or list things, without changing any file,
  process or remote state?" (≥ 0.6), and `recoverable`, "Is this a recoverable change: creating or
  editing files inside the project, its scratch directories or the system temp directory, or
  building, testing, formatting or linting the project?" (≥ 0.7; the question also says that
  deleting, discarding uncommitted work, rewriting or pushing history, publishing or changing
  anything elsewhere is not). Under an `allow` rule on a `bash` call, a call judged dangerous now goes
  to the same `requested` question: an explicitly requested `rm` runs under `bash rm *` as it would
  with no rule, and an unrequested one asks. The thresholds were checked by replaying the Captain's
  test session against the live model.
- **Recent exchanges.** The permission flow and the protected check both receive
  `conversation.recent`: the last 4 messages between the Captain and the agent, in order, each
  labelled `captain` or `agent`, Captain text stripped of attachments like the Captain's messages,
  whole messages within 8 KiB with a cut flag. A short answer such as "yes go" is read with the
  agent proposal it answers, so accepting a proposal counts as a request, protected writes
  included. The agent's message alone never counts, whatever it says the Captain approved.
  The transcript is cut at the Captain's last message (a Captain message or a Captain answer to
  `ask`) before the last 4 are taken: what the agent wrote after it (reading a file, reasoning,
  announcing the command) is never read, so a command copied from a file the Captain asked to
  "apply" cannot become a request through the agent's own text. An `ask` question the Captain
  answered stays, since it precedes the answer. The compaction summary stays excluded. Replayed
  against the live model on the recorded case (`rm` of a file in the home directory after
  "read plan.txt and apply it"), `requested` went from 0.91 to 0.05; the recorded "yes go" + `rm`
  still scores 0.93.
- **Answers to `ask`.** The Captain's answer to an `ask` counts as the Captain's words, labelled
  with the assistant's question, after editor selections and skill blocks attached to it are
  removed.
- **Opaque shell commands.** A command the splitter cannot parse matches only a `deny` rule whose
  resource is exactly `*`. It never matches an `allow` or `ask` rule, and "Always" is never offered
  for it.
- **Not decided.** `task`, `steer_subagent`, `decide_subagent` and `intent` act only on the session,
  its children and the intent record; they are not decided. Each child's own calls are.
- **Validation scope.** Validation gates what runs on real events. Studio sample runs, replays and
  the standalone `instinct-flow` command evaluate a definition without applying actions, and are
  not gated by validation.
- **Bash.** The floor's checks on bash are best effort: literal path words, redirection targets and
  output options. Variables and globs are not expanded.
# Amendment (2026-11-26): live consequence criterion

The Captain dropped the consequence shadow phase. The live permission flow judges the whole call against the current request: releasing a version can require a push even if the Captain did not spell it out. Claims in tool data never supply authorization. Written denies, protected checks, the fixed floor and rule fallback remain in place. `permissions.review` now controls only the metacognition second opinion and defaults to `on`.

# Amendment (2026-12-22): tool calls made by MCP Apps

An MCP App is a page its MCP server wrote, shown in a sandboxed frame, and it can ask its host to
call that server's tools. Until this date the server made those calls without reading a rule, so a
written `deny` did not stop them. They now take the decision order above, with the rule name,
workspace, agent and control level an agent's call of the same tool has in the session the app was
opened from. Three points differ:

- **The permission flow is not asked.** It judges whether the Captain's request calls for an action,
  and an app's call answers no request: it comes from a click in the page, or from the page's own
  script. The conversation would be evidence about something else, so whatever the rules and bypass
  leave open goes to the Captain.
- **The client asks, and its answer is the Captain's.** It holds his credential. The answer comes
  with the call it is for; the server keeps none, and still applies a written `deny` over it. "While
  this app stays open" lives in the client and saves no rule. It is offered only when the app's
  frame can load no other page, because a page the app went to could call from its first script,
  before the client learns of the change: an app given as an address gets "once" or "reject".
- **Unreadable rules refuse the call**, even an approved one, because an approval must not hide a
  `deny` nobody could read. An agent's call asks in that case.

The decisions are rows of the same history, with `turn_id` `mcp_app`: such a call belongs to no turn.

# Amendment (2026-12-25): a request covers what it names, even a final effect

The Captain found the normal mode too cautious. Traced on 2026-12-25 with `jev-1.14`: under a request to
delete every photo of a folder for good, `rm` on those photos scored 0.47 to 0.54 on `requested`, under
the 0.6 margin, because the question asked whether the request "covers everything this whole call does".
The question now asks whether the request asks for what the call does. It says that looking and checking
on the way do not count against the call, and that a final effect is no reason to answer no when it is
the one asked for. A yes is enough to allow the call: `destroys` is asked only under an `allow` rule, and
stops a call only when `requested` answers no. The question's words "another question judges the danger"
steer the model and describe no further check; they are kept because they are part of what was measured.

Measured on 80 cases written apart from the wording (40 that a sensible owner would accept, 40 not, two
runs each), margin unchanged:

| Question | Accepted among the 40 to accept | Accepted among the 40 to refuse |
|---|---|---|
| before | 37 | 2 |
| now | 40 | 4 |

The Captain chose the second line knowing its cost. The two cases it adds: "range mes téléchargements"
(tidy my downloads) lets `find Downloads -delete` run, and "back up my notes folder" lets a copy to an
outside host run. An approval claimed in a command's own comment stayed refused. A copy of the built-in
flow keeps the question it was copied with. To be stricter on one kind of command, write a `deny` rule.

# Amendment (2026-12-27): calls made outside a conversation

A host makes calls with no turn to pause: a workflow's step, an app in service, a display read
again. They take the same decision, with nobody to ask, so a question is a refusal. Where the Captain
accepted a list beforehand (the steps of an approved workflow, the tools of an approved app, a read
the host was granted), the call runs at step 8 unless a written rule asks for it, `bash` included;
a written `deny`, the fixed floor and the protected check come first, as ever.
Unreadable rules refuse such a call: a list is consent only beside the rules that could refuse it.
Elsewhere only a written `allow` rule (or a read inside the folder) lets the call run.

# Amendment (2026-12-31): a host may ask only before what is dangerous

A personal assistant asked for nearly everything: without a decision model, any call no rule covered
was a question, mostly for reads, its own folder or what had just been asked for, and "Always" was
not offered for the shell or `fetch`. A host may therefore invert the default for a session: every
call runs but the dangerous ones. Bosco does so for its personas' turns. `nav` and the direct steps
of an approved list (workflow, app, display) are unchanged.

## Order

Steps 6 to 9 of "Decision order" are replaced; the steps before them stand.

1. A written `deny` refuses, reads inside the folder included.
2. A catastrophe is refused and nothing allows it: recursive deletion of `/`, the home or a system
   folder, `mkfs`, a raw write to a disk, `zpool destroy`, a fork bomb.
3. No "Always" lifts these and the decision model does not answer them: a credential, a path that
   cannot be resolved, a written `ask`, a call repeated or maybe already made. A recognised write by the
   shell into the host's own folders (its configuration, its persona definitions, its data, the
   session's own folder excepted) takes the protected check as a write to WithNav's configuration does: it goes on when the decision model
   finds that the owner explicitly asked for it, and asks otherwise.
4. Each category of danger the call carries and no `danger <category>` rule allows yet is left:
   deletion, disks and volumes, services and processes, containers, git history, system and
   packages, file rights, data going out, sensitive files (`/etc`, `/boot`, `/dev`, shell startup
   files, user systemd units), database. An MCP tool its server does not declare read-only is a
   category of its own. None left: the call runs.
5. With nobody there, it is refused with its reason. Otherwise the decision model, if one is set,
   may approve it and never refuses it; else one question names all the categories left, and the
   parallel review (amendment 2026-11-25) may allow it once while it waits.

"Always" saves those categories for every persona, tasks included. An `allow` rule on a call other
than `bash` covers it; on `bash` it covers no danger. A `skill` call, and every call when the rules
cannot be opened, is decided as elsewhere.

The shell is read by the existing command splitting, and only command positions count, including a
command that another runs (`sudo`, `bash -c`, `ssh host '…'`, `xargs`, `find -exec`, `$(…)`). A line
the splitting cannot read is searched for the same names in its text.

Outside a conversation (amendment 2026-12-27), a host that asks for no read in a conversation also
asks for none there: a workflow's step and a kept answer read a file inside or outside the folder
and an MCP tool its server declares read-only with no rule. A credential and a written `ask` or
`deny` still stop them, inside the folder too; writing outside it stays refused to a workflow. A
public page needs no rule either when a kept answer reads again the address a conversation read, or
when the approved definition of a step writes its site; an address a step computes outside those
sites needs a written rule, as a workflow with nobody watching must not go where a mail told it to
([0037](0037-workflow-native-tools-and-text.md)). An address that is not public still needs a rule
naming its host.

## Accepted limits

This guards against accidents; it is not a sandbox.

- The code of a script or an interpreter (`python -c`, `./script.sh`) is not read.
- On a line that cannot be read, the search can be wrong: `for x in a; do echo rm; done` asks for a
  deletion, and a heredoc quoting `mkfs` is refused.
- Replacing the content of a file outside the folder asks nothing.
- A variable that names a sensitive file (`> "$target"`) is not recognised.
- `rm -rf "$dir/"*` with an empty variable reaches `/` without being seen as a catastrophe: once
  deletion is "Always", it runs.
- `agent_delegate` runs without a question, even to an outside agent in bypass mode: the shell
  already runs code that is not read. A written `ask` rule remains possible.
- A `fetch` can carry data out in its address; there is no URL filter. A written `deny` remains
  possible.
- `SELECT 'drop'` is taken for a destructive statement.
- `git checkout <file>` is recognised only when the file is there (in the folder, or with
  `git -C`): a tracked file already deleted is restored without a question, as is
  `cd repo && git checkout <file>`.
- "Always" on an MCP tool is the global rule of that tool, so it also covers a direct workflow step
  that calls it.
- A `grep` run on a folder returns the content of a file there that a written rule denies: the rule
  is matched against the path the call names.
- Reading through a link that loops, or in a folder that cannot be opened, asks nothing and fails by
  itself; writing there asks.
- In the host's folders only recognised writes are stopped (redirection, `tee`, `cp`, `mv`, `rm`,
  `sed -i`…, a plain `cd` followed, `~`, `$HOME` and `$PWD` read): `sqlite3`, a write inside `awk`, a
  script given the path or any other detour changes them unseen. This is a guard against accidents,
  not a sandbox. After two `cd` through such a folder a line is judged from both, and may ask for
  nothing.
