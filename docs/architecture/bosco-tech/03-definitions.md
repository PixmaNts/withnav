# Technical specification 3: definitions

Status: **in service in part**. Planned: approval from Telegram, optional output fields, the list of the
readers of a changed output, export and import. Product specification:
[bosco-engine.md](../bosco-engine.md) (sections 4.2, 4.3, 4.7, 4.9, 6.3).

A **definition** is the reviewed description of something the engine runs: a workflow, an HTTP source or an
event kind. Bosco writes it; the owner reads it as a graph and as a difference on a card.

A **persona is not one of them**. It is the file `config/personas/<id>.md`, edited by the owner, without
version or card ([README](../../../crates/bosco/README.md#personas)).

## 1. Format and hash

- **JSON**, read into types (`crates/bosco-core/src/definitions/workflow.rs` and `source.rs`), which
  refuse an unknown or missing field. The canonical text stays the accepted version; the types only read
  it. A model writes JSON with fewer shape errors than YAML, and YAML allows several spellings of the same
  data.
- **Canonical form**: RFC 8785, UTF-8. Defaults are written in first, so two spellings of one definition
  give the same bytes. Duplicate keys are refused.
- **Hash**: SHA-256 of the canonical bytes, which are the stored bytes.
- **The hash covers everything that executes**: goals, questions, result shapes and N1 programs are written
  inside the definition, never named from outside. Nothing can change behind an approved hash.

## 2. Workflow shape: nested blocks

A workflow is a **sequence of steps**; a branch contains its own steps, a loop contains its body. There is no
arbitrary jump, loops are bounded by construction, and differences are readable.

Every step has an id, unique in the whole definition. Steps that can go several ways write every way:

| Step | Required branches |
| --- | --- |
| `if` | `then` and `else` (may be empty) |
| `decide` | one per answer, plus `unsure` |
| `ask` | one per option, plus `on_refused`, also taken when the question is ignored or expires |
| `find_tasks` | `none`, `one` and `several` |

- `find_tasks` and `task.find` match exact criteria: `state`, `assignee`, `category` and named pairs in
  `waiting_for` ([ADR 0028](../../adr/0028-waiting-tasks-across-runs.md)). An N0 condition over tasks is not
  offered.
- A `tool` step names an MCP tool (`server`, `name`) or a native tool that only reads (`native`). It keeps
  either declared fields (`result`) or a bounded text (`text`)
  ([ADR 0037](../../adr/0037-workflow-native-tools-and-text.md)).

Examples of every step are in Bosco's skills, `crates/bosco/assets/skills/workflow-*`.

## 3. Validation before any card

An invalid definition **never produces a card**: Bosco gets the errors (code, path, step id,
message) and corrects them.

| Check | Example of a refusal |
| --- | --- |
| Shape against the JSON Schema | an `if` without `then` |
| Visible names: a step reads the earlier steps of its own and enclosing blocks | a result written in one branch, read after it |
| Types, and guards on values that may be absent | a number compared with a text |
| Outputs written on every route, once | `matched` missing when the answer is `no` |
| Loops: one per workflow, 100 items at most, and some steps refused in the body | an `agent` step in a loop |
| Tools: the persona holds each one now, and its arguments fit | a tool the server does not offer |
| Calls: the workflow exists, allows this persona, and is not more than five levels deep | a `queued` workflow that reaches itself |
| Subscriptions name exact approved event kinds, with the binding their kind needs | a cron subscription without a time zone |
| Models, personas and the N1 worker the steps need are available | a decision model nobody declared |

Validation is repeated when the owner approves, on what exists at that moment. A change of outputs is caught
later: a call records the outputs it expects, and fails if they changed.

## 4. Event kinds

An event kind is a name with a version (`owner.note@1`) and the shape of its data. The engine installs those
of its own inputs. The approval of an HTTP source installs `source.<id>@1`, whose shape can never change,
because workflows subscribe to it.

## 5. Versions, activation, rollback

- A valid proposal creates a **version** (number and hash) and its card. No version is ever deleted.
- **Approval** consumes the card and, in the same transaction, checks that the active version is still the
  one the change was based on. Of two proposals on one base, only one applies. The new version is active at
  once, and a run already admitted finishes on its own
  ([ADR 0024](../../adr/0024-workflow-modification.md)).
- **A refused or expired card changes nothing.**
- **Rollback** creates a new version whose content is the old one's, with a card that shows the difference
  ([ADR 0026](../../adr/0026-workflow-rollback.md)).
- A call uses the called workflow's version active at that time. A run pins its own version only.

## 6. Cards for definitions

A card shows a line difference with the active version, the rights added and removed, and the tools that may
act outside. It is answered in the web app.

## 7. Trying a definition before approving it

| Tool | For | What it does |
| --- | --- | --- |
| **Test cases** | a new workflow or a change | runs 1 to 20 synthetic events through the real engine, in a private copy in memory, with canned answers for models, tools, transforms, called workflows and questions |
| **Preview** | a change | replays the latest real events on a copy of the current state, and stops before the first step that would call a tool, a model, a persona or a transform |

Neither calls a model or sends anything.
