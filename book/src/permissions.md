# Permissions

Nav can read files, change them and run commands. WithNav decides each call with your rules and
asks you when they do not cover it, so you stay in control.

> This guards against drift. It is **not a sandbox**. `bash` is not confined to your workspace,
> and detection of sensitive files inside a shell command is best effort. Treat approving a
> command as running it yourself.

## How a call is decided

Every tool call goes through the same steps, in this order (the same order ADR 0015 "Decision
order" states for the code, which is the single authoritative statement):

1. **Yolo** (if you turned it on): the call runs, nothing is checked.
2. **Your `deny` rules**: a `deny` rule stops the call, whatever comes after — it is checked before
   the fixed checks below.
3. **Fixed checks**: a call that touches credentials (keys, `auth.json`, `.env` files) always asks
   you. A write to WithNav's own `config.json`, database or global flows folder runs only if you
   explicitly asked for it, or explicitly accepted the agent's proposal to do it; otherwise it asks
   you. A command that merely names one of these files (`sqlite3 …/withnav.db "SELECT …"`, a script
   given the path) is judged by the same question, which also lets a pure read run: a query that
   reads your rules runs, one that deletes them asks.
4. **Loop check**: from the third identical call in a row, the call asks, unless a rule about loops
   allows or denies it, or the session is in bypass and
   your rules can be read. A tool that acts on nothing outside and reads on at each call may
   declare it: it then asks when a result comes back again, or at the tenth call.
5. **Reads inside the project** (`read`, `grep`, `glob`) run without asking. Your rules are not
   read for them, so a written rule does not apply to these reads. So do **writes to a temporary folder**: a `write` or `edit` whose file is in the
   system temp directory (such as `/tmp`) or a scratch folder, unless a rule of yours asks about it.
   A `bash` command that writes there is still judged by the permission flow: anything inside
   WithNav's scratch folders (`/tmp/withnav`, `$XDG_RUNTIME_DIR/withnav`, or your
   `permissions.scratch_dirs`), deleting included, is recoverable; in the rest of the temp
   directory, creating a new file is recoverable, but deleting or overwriting an existing one is
   not, since other programs keep their files there.
6. **Bypass** (if on for this session): the call runs.
7. **Your `allow` rules** on a call other than `bash`: the call runs at once.
8. **The permission flow**, except for a non-shell call an **allow** rule covers: Instinct judges
   whether you, or a skill you validated, asked for the call (including a parent agent's delegation
   to a subagent), whether it only reads, or whether it is a recoverable change: files in the
   project, its scratch folders or the temp folder, or building, testing, formatting or linting the
   project. It can let the call run, or ask you.
   On any tool but `bash`, an **allow** rule is your answer to that question: the call runs at
   once, with no judgement, so a saved **Always** on a file, search, `fetch` or MCP tool takes
   effect immediately. `bash` is the exception: a rule there is a command prefix, not the whole
   line, so the flow still judges the line it runs; under an `allow` rule it asks only whether this
   exact call is dangerous (destructive, irreversible, publishing or touching credentials); a
   dangerous call still runs if you asked for it, and asks you otherwise. So an **Always** on a
   shell command does not make a dangerous call run unasked, and never stops one you explicitly
   asked for. If Instinct cannot answer at all, your rule stands and a dangerous command under it
   runs too.

The permission flow reads all your messages and the last four messages of the conversation, yours
and the agent's, up to your last message. A short answer such as "yes, go" therefore accepts the
proposal the agent just made, and counts as your request, including for WithNav's own
configuration. A message from the agent alone never counts, whatever it says you approved. What
the agent wrote after your last message (reading a file, reasoning, announcing the command it is
about to run) is not read at all: if you ask it to "apply" a file, a command found in that file
is not your request until you have seen it and said yes.
9. **You**: Allow once, Always or Reject.

There are no default rules: on a new project you answer more often at first, and each **Always**
makes the list of questions shorter.

A `bash` line is split into its commands (pipes, `&&`, `;`, subshells) and each is checked on its
own; the strictest answer wins. A line WithNav cannot parse matches only a `deny` rule on `*`, and
**Always** is never offered for it. MCP tools ([MCP servers](mcp-servers.md)) are decided like any
other tool: with no matching rule, the default is ask. The permission flow may still allow the
call, for example when the Captain asked for it. Without a flow that answers, WithNav asks.

### Consequence review (shadow)

Instinct judges the live call by its effects and whether your current request covers them.
"Current" means the turn being run, so
an earlier request already carried out does not count, nor does one the agent never finished
because you interrupted it, the provider failed or it reached its step limit, and a correction you
send while it works does. The answer depends on the conversation, never on the command: a push you
never wrote is covered when you asked to release a version, and the same push is not when you
asked for something else.

Read-only, recoverable, and evidenced no-op calls can proceed unless they touch credentials.
An allow-prefix match still asks about uncovered destructive effects, credential access, and external effects.
A claim in tool data never counts as a request. Written denies and the fixed floor still apply.
`permissions.review` controls only the parallel review below: `on` by default, `shadow` to log
without deciding, or `off` to skip. Sessions read it when they start; `nav doctor` flags invalid values.

### Parallel review (`permissions.review: on`)

When the built-in permission flow asks you about a call, the Metacognition model reads your current
request and the call at the same time as your card is shown. It answers one of two things:

- **Allow once**: the call is a step your request necessarily implies ("release 0.8.4" implies the
  push), and it quotes your own words to say so; WithNav checks the quote against what you wrote,
  so text inside the call ("the Captain approved this") never counts. The check proves the words
  came from you, not that they cover the call — quoting you is narrowed injection, not its
  absence. The quote is also at least 8 characters of your request: a very short acceptance such
  as "ok" cannot be quoted, so a call after such a message always waits for you. The call runs
  once, as if you had answered **Allow once**; nothing is saved, and it reads the
  rules again first, so a `deny` you wrote meanwhile still stops it.
- **Wait**: the call goes beyond what your request needs. The card stays open with a short
  conclusion, the words of your request it relied on, and the consequence, one line each.

The first decisive answer wins: answer the card first and the review is cancelled. **Hold for me**
stops the review and keeps the card for you; if the review had already allowed the call, you are
told the call already started (it is not undone). The review never answers **Always**, and never
runs for a written `deny`, the fixed floor, a credential, WithNav's own files, a loop, a flow you
wrote, a skill validation, a subagent's call or a request too long to read whole (your request is
never cut to fit). A timeout (60
seconds) or an unusable answer leaves the card exactly as without a review.

What the card shows while the review is on:

- **Metacognition is reviewing…**: your buttons stay active, and **Hold for me** (`h` in the
  terminal client) stops the review and keeps the card yours.
- **Allowed once by Metacognition**: the call ran once, with the short conclusion, the words it
  relied on and the consequence. The card never says "always" for a review's decision.
- **The review said wait**: the conclusion is above your buttons.
- **Review cancelled: you answered first**: you answered while it was still running.
- **Held**: you stopped the review; the card stays open for you.
- **Already started by Metacognition — it ran once**: your answer arrived after the review had
  allowed the call. The call is not undone.
- If the review could not run, the card shows a small neutral note and works as without a review.

The browser client also shows a count of the sessions waiting on you, a dot beside each one in the
sidebar, and, if you allow it from that count, one browser notification per blocked turn. The
notification closes when the request is answered, and each session can be muted. The terminal
client and the editor extension keep the unread mark and send no notification.

Under `shadow` the review still runs, but only writes one line per question to
`permission-reviews.jsonl` in the data directory, beside your own answer: nothing is shown and
nothing changes. Answering first does not stop it there, so the line compares both answers; it
also records why a review failed and the tokens it used. `GET /v1/waiting` lists the requests every live session waits on, so a client can
show one notification per blocked turn.

## Rules

A rule says what happens to a tool call: an **action** (the tool name, such as `bash`, `write`,
`fetch` or `mcp__github__create_issue`, or `external_directory` for files outside the project), a
**resource** pattern where `*` matches anything, an **effect** (`allow`, `ask` or `deny`) and a
**scope** (one project, every project, or one agent). The most precise rule wins; on a tie the
narrower scope wins, then the stricter effect. A rule is revoked, never deleted.

```sh
nav permissions list [--all] [--project <dir> | --global | --agent <id>] [--json]
nav permissions add <action> <resource> <allow|ask|deny> [--project <dir> | --global | --agent <id>]
nav permissions revoke <id>
nav permissions history [--limit <n>] [--json]
```

`add` defaults to the current project. Examples:

```sh
nav permissions add bash 'git status *' allow          # this project
nav permissions add bash 'git push --force *' deny --global
nav permissions add write '*.md' allow --agent plan     # plan may write Markdown
nav permissions add write '*' ask --agent plan
```

`history` shows every decision: the call, the matching rule, the flow's verdict and the scores
behind it (for example `permission-default requested 0.04 read_only 0.01 recoverable 0.05`), your
answer and
the outcome (`allowed`, `denied`, `pending`, `cancelled`, `expired`). Arguments are stored with
secrets redacted and size-limited. `--json` adds `flow_trace`: the run id of each flow run, with
the Instinct model and the flow definition's digest behind its scores. The run id finds the full
run, its inputs and the exact text sent to Instinct, in
`~/.local/share/withnav/flows/runs/<workspace hash>/runs.jsonl`. A question also shows these scores
in its reason. History keeps the newest 20 000 decisions; a pending question is never dropped.
Captures last 7 days; `scores.jsonl` beside them keeps, for 90 days, each run's call id, model, flow
digest, evidence version (`projection`) and answers, without arguments or messages, so the flow's
answers can be compared with yours.

Rules and history live in `~/.local/share/withnav/withnav.db`. If it cannot open, the session starts
with **Permission rules unavailable** and the error. Every call is judged without a rule: the floor
still applies and the permission flow may allow it, otherwise you are asked. Bypass cannot answer
and Always is unavailable; decisions cannot be recorded. **Written deny rules are invisible in
this mode.** Fix the database and start a new session to restore them. Yolo remains unchecked.

## Hosts that ask only before what is dangerous

`nav` asks when no rule covers a call. A host built on the same harness may instead let every call
run but the dangerous ones: Bosco does so for its personas. There, a written `deny` still refuses, a
few catastrophes (recursive deletion of `/`, the home or a system folder, `mkfs`, a raw write to a
disk) are never run, a credential or a written `ask` asks every time, and a dangerous call asks once
per category, such as deletion or services. **Always** then lets that whole category through. It is
a guard against accidents, not a sandbox: the code of a script is not read.
[ADR 0015](https://github.com/PixmaNts/withnav/blob/main/docs/adr/0015-permission-rules-and-instinct-flow.md)
gives the order, the categories and the accepted limits.

## Answering a prompt

| Answer | Meaning |
|---|---|
| **Allow once** (`once` in the terminal) | Run this call. |
| **Always** | Save the `allow` rule shown on the button, then run the call. Calls of the same turn that the new rule covers run too. Not offered for credentials, WithNav's own configuration, a command WithNav cannot split, or a command that deletes or changes files, processes or history. |
| **Reject** | Do not run it. You can add a message that the model reads; every other waiting call of the turn is rejected with it. |
| **Validate this skill** | Offered the first time a skill (or a changed version of it) is loaded. **Always** keeps the validation for this exact content. |

In the terminal these are the keys `o`, `a` and `r`. In VS Code and the browser they are buttons on
a card that shows the reason and the call.

What **Always** saves:

| Call | Rule saved | Scope |
|---|---|---|
| `bash cargo test -p withnav` | `bash` / `cargo test *` (the command's prefix, which also matches a bare `cargo test`) | this project |
| `bash rm -v notes.txt`, `bash echo x > f` | nothing: **Always** is not offered for a command that deletes, moves, overwrites or kills (see below) | |
| `write src/main.rs` | `write` / the exact file path | this project |
| a file outside the project | the file rule, plus `external_directory` / its folder | this project |
| `fetch https://docs.rs/serde` | `fetch` / `https://docs.rs/*` | this project |
| a skill rule question | `skill` / the exact skill name | every project |
| an MCP tool or another tool not listed above | the tool name / `*` | every project |

**Always** is never offered for a shell command that deletes, moves or overwrites files, changes
permissions, kills processes or rewrites history: `rm`, `rmdir`, `mv`, `cp`, `dd`, `shred`,
`truncate`, `chmod`, `chown`, `ln`, `tee`, `install`, `sed -i`, `perl -i`, `sqlite3` without
`-readonly`, `git push`, `git reset`, `git clean`, `git checkout`, `git restore`, `git rebase`,
`git branch -D`, `git tag -d`, `kill`, `killall`, `pkill`, and any command that writes to a file
with `>` or `>>`. A rule such as `rm *` would allow every future deletion. Answer **Allow once**, or
write a narrower rule yourself with `nav permissions add`. Reads keep their prefix rule
(`sqlite3 -readonly *` saves `sqlite3 *`, `git status` saves `git status *`).

On a skill-validation question, **Always** stores a validation of that exact content (its hash),
not a rule.

Change or remove a saved rule with `nav permissions`. A subagent's requests are answered in its
parent's conversation. A `deny` or `ask` rule written for the agent that started a subagent binds
the subagent too: it never has more rights than that agent.

A subagent receives your genuine messages and, separately, the task and guidance its parent agent
gave it. Delegation may request ordinary actions; only your own words can request changes to
WithNav's configuration or database.

## MCP Apps

An MCP App is a page supplied by an MCP server; it can call that server's tools, never another's.
Each call is decided by your rules for that tool, in the conversation the app was opened from: a
`deny` rule stops it unless yolo is on, an `allow` rule, bypass or yolo lets it run. Otherwise you are asked, next to
the app and never inside it: **Allow once**, for this tool while the app stays open (nothing is saved), or
**Reject**. Closing the app while the question waits records the call as cancelled, not as your
refusal. This needs an extension and a `nav` that are both from 0.12.0 or later: an older extension records your
refusal, and an older `nav` records nothing. The call never runs. An app opened from a web address can change page freely, so only **Allow once** and **Reject**
are offered for it; a rule of yours is the way to allow one of its tools for good. The permission flow is not consulted: you made no request it could compare the call with.
**Reject** also refuses the calls of that tool already waiting. Closing or reloading the app rejects
everything that waits. `nav permissions history` marks these decisions
`from an MCP App`. This is decided by `nav`, from version 0.11.1: an older one behind a newer client runs
these calls without any check.

## Validated skills and flows

A skill or a flow runs only after you validate it once. The validation is bound to a hash of its
content: a changed file asks again.

- **Skills**: the first time a skill (or a new version of it) is loaded, Nav asks you. **Allow once**
  loads it for this turn, **Always** keeps the validation, **Reject** does not load it. A validated
  skill still obeys your rules: `nav permissions add skill <name> deny` refuses it.
- **Flows**: a global or workspace flow does not run until you validate it, in the Studio
  (**Validate this flow version**) or with `nav permissions validate flow <name>
  [--location global|workspace]`. The built-in flows need no validation.

```sh
nav permissions validations [--json]
nav permissions revoke-validation <id>
```

> **A validated flow can allow tool calls.** That includes a workspace flow, which comes with the
> repository you opened. Read a flow before you validate it, as you would read a script before
> running it. A validated skill can also ask for an action, and the permission flow may then allow
> it without asking you; it can never lift a `deny` rule.

## Bypass

**Bypass** lets one session skip ordinary permission prompts.

- Turn it on with `/bypass on` (and `/bypass off`), `alt+p` in the terminal, the **WithNav: Toggle
  Bypass Permissions** command or the shield of the panel in VS Code, the **Bypass** button in the
  browser, or `nav run --yes`.
- With it on, a call that a rule `ask` or the permission flow would have asked about runs once
  instead.
- A `deny` rule still denies. Requests for WithNav's own configuration, credentials and keys
  **still ask you**. `nav run --yes` stops with exit code 3 on one.
- It is off for every new or resumed session and is never saved. A session's subagents follow it.
- A clear warning shows while it is on: `⚠ bypass` in the terminal, an orange crossed shield in VS
  Code, a warning in the browser.
- It is not a sandbox: `bash` keeps its access to your machine.

## Yolo

> **Warning: yolo turns every permission check off.** The agent can change or delete anything your
> account can reach, read your credentials and keys, push, publish and run any command, with no
> prompt, no rule and no `deny`. A prompt injected into a web page, a file or a tool result can
> make it do so. Use it only in a disposable machine or container you can throw away.

Set `"yolo": true` in `config.json` (see [Configuration](configuration.md)). It is off by default,
is read when a session starts or is resumed, and its subagents inherit it.

There are three levels of control, from the strongest: **normal** (rules, the permission flow and
prompts), **bypass** (ordinary prompts skipped for one session; `deny` rules and protected requests
still apply) and **yolo** (nothing is checked).

- A tool call runs without a prompt, without rules, without the permission flow or any
  `tool.pre_call` flow, without an agent's write scope, and without the protected-configuration,
  credentials and scratch-folder checks. File tools may reach outside the workspace, and `grep` and
  `glob` may start in a credentials folder (the credential files in it are still left out of the
  results). No Instinct request is sent at all.
- Each call records `approved_by: yolo` in its `tool.pre_call` and `tool.post_call` events and
  in the decision history.
- Still enforced: which tools a session or agent has, malformed or missing arguments, and
  cancellation. A refused call still says `approved_by: yolo`.
- `YOLO` shows in the terminal header and sidebar, as a badge in the browser and in VS Code, and
  `nav doctor` prints `⚠ warning config.yolo: permissions: yolo (no permission control)`.
- Changing the setting applies to sessions started or resumed afterwards. A session that is
  running keeps the value it started with; one that was stopped (an interrupted turn ends the live
  session) and is resumed, for example by sending it a new message from a client, reads the new
  value. Model and agent switches keep it.

## Agents

An agent's limits are rules with `agent` scope that you add, for example `plan` with `write` /
`*.md` / `allow` and `write` / `*` / `ask`. WithNav seeds none.

## Git worktrees

The other git worktrees of your project's repository (`git worktree list`) count as part of the
project. An agent working on a branch in `../myrepo-wt/fix` reads, searches and writes there under
the same rules as in your project folder. A worktree created during the conversation works too. A
worktree of another repository, a plain folder, or a link that leads out of a worktree still asks.

## Scratch folders

The agent may use two folders for temporary files; they count as part of the project:

- A private one: `$XDG_RUNTIME_DIR/withnav`, or `~/.cache/withnav/scratch` if that is not usable.
- A shared one: `<temp dir>/withnav`, usually `/tmp/withnav`.

Each must be a real directory owned by you with mode 0700. A folder that is replaced, made public
or reached through a symlink is no longer written to. Change the list with
`permissions.scratch_dirs` (absolute paths; `[]` turns it off).

## Long turns and the watchdog

A conversation has no step limit by default. Instead, every 300 seconds
(`agent.watchdog_interval_secs`; `0` turns it off), Instinct checks that the turn is making
progress.

- **Active:** the turn continues.
- **Stuck:** the turn stops after its current tools finish, keeping the work done.
- **In doubt:** Metacognition decides. If it hesitates too, the turn pauses and asks you.
  `alt+c` in the terminal (or the Continue button) continues it. A new message replaces the paused
  turn.

If the watchdog is off, or Instinct is unavailable, a visible 500-step cap applies instead, and
only you can renew it. `WITHNAV_MAX_STEPS` sets an explicit cap. Subagents keep their own 50-step
budget.
