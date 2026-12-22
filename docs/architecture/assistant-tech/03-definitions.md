# Technical specification 3: definitions

Status: **Proposed**, 2026-12-03, revised after the Astra and Fable reviews and the owner's
decisions. Product specification: [assistant-engine.md](../assistant-engine.md) (sections 4.2, 4.3,
4.7, 4.9, 5, 6.3). Storage: [zoom 2](02-data-and-storage.md) (`definition_version`, `change`,
`card`). Expressions and code inside definitions: [zoom 5](05-code-n0-n1.md).

A **definition** is the reviewed description of something the engine runs or hosts: a workflow, a
persona, an input, an event kind or an N2 extension. The coordinator (a model) writes it; the owner reads it as a
graph in the web app and as a diff on a card, and can also edit it in the web app.

## 1. Format and hash

- Stored as **JSON**, validated by a **JSON Schema per definition kind** (the schema describes the
  workflow language itself). Every definition carries a **language version** (`"lang": 1`).
- **Canonical form**: JSON Canonicalization Scheme (RFC 8785), UTF-8. Before canonicalizing, the
  engine fills every default explicitly (an omitted `"mode"` becomes `"mode": "parallel"`), so two
  spellings of the same definition give the same bytes. Duplicate keys and non-integer numbers are
  refused in definitions (amounts and limits are integers or strings).
- **Hash**: SHA-256 of the canonical bytes; the stored bytes are the canonical bytes.
- **The hash covers everything that executes**: prompts, output schemas and N1 code are written
  **inside** the definition, never referenced by a name that could change behind an approved hash.
- Shown in the web app as a graph, with an optional YAML rendering for reading.

Reasons for JSON: a model writes it with fewer shape errors than YAML; YAML allows several
spellings of the same data; a custom language would need a parser and teaching.

## 2. Workflow shape: nested blocks

No free graph with arbitrary jumps. A workflow is a **sequence of steps**; a branch contains its
branches, a loop contains its body. No arbitrary jump, loops bounded by construction, readable
diffs. The web app still draws a graph.

Every step has an id **unique in the whole definition** (reserved names refused). Branches that
can fail have explicit syntax:

| Step | Required outcomes |
| --- | --- |
| `decide` | one branch per answer **plus `unsure`** (product spec 4.2) |
| `ask` | branch per option, plus `on_refused` (expiry counts as refusal); optional `urgent` flag |
| N2 tool | required `on_refused` and declared purpose; trusted review goal also uses the approved workflow description |
| any step with effects or model calls | optional `on_failure`; without it the run fails (zoom 1) |
| `find_tasks` | `none`, `one`, `several` |

```json
{
  "lang": 1,
  "kind": "workflow",
  "id": "receipt",
  "persona": "budget",
  "mode": "queued",
  "sensitivity": "private",
  "inputs": ["mail.personal"],
  "subscribe": [{ "event": "mail.received@1" }],
  "limits": { "allowance_s": 180 },
  "outputs": { "matched": { "type": "boolean" } },
  "steps": [
    { "id": "kind", "decide": {
        "model": "local-decision",
        "question": "Is this mail a payment receipt?",
        "answers": {
          "yes": [
            { "id": "match", "find_tasks": {
                "where": "task.category == 'invoice' and task.waiting_for.reference == event.payload.reference",
                "one":     [ { "id": "close", "task": { "update": "match.task", "state": "done", "revision": "match.revision", "result": "event.payload" } },
                             { "id": "out1", "output": { "matched": "True" } } ],
                "several": [ { "id": "which", "ask": { "context": "event.payload", "options": ["choose invoice", "ignore"],
                                 "on_answer": {
                                   "choose invoice": [
                                     { "id": "close_selected", "task": { "update": "which.selected_task", "state": "done", "result": "event.payload" } },
                                     { "id": "out6", "output": { "matched": "True" } }
                                   ],
                                   "ignore": [ { "id": "out7", "output": { "matched": "False" } } ]
                                 },
                                 "on_refused": [ { "id": "out2", "output": { "matched": "False" } } ] } } ],
                "none":    [ { "id": "orphan", "task": { "create": { "assignee": "owner", "title": "Receipt without invoice", "data": "event.payload" } } },
                             { "id": "out3", "output": { "matched": "False" } } ] } }
          ],
          "no":     [ { "id": "out4", "output": { "matched": "False" } } ],
          "unsure": [ { "id": "out5", "output": { "matched": "False" } } ]
        } } }
  ]
}
```

(Illustrative: exact keys are fixed by the JSON Schema written at implementation; expression syntax
by zoom 5.) The decision sees only admitted fields. A choice is bound to an invoice and its
revision from the offered matches; `matched` is true only after a successful update.

> Implemented today: `find_tasks` takes the exact criteria `state`, `assignee`, `category` and
> `waiting_for` (named text pairs, no N0 `where` condition) and routes on `none`, `one` and
> `several`; see [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md).

> Implemented today: a `tool` step names an MCP tool (`server`, `name`) or a native tool that only
> reads (`native`: `read`, `grep`, `glob` or `fetch`), and declares either structured fields
> (`result`) or a bounded text (`text`, with `max_bytes` and `too_long`: `refuse` or `truncate`);
> see [ADR 0037](../../adr/0037-workflow-native-tools-and-text.md).

## 3. Validation before any card

| Check | Example of a refusal |
| --- | --- |
| Shape against the JSON Schema | an `if` without `then` |
| **References, lexical scope**: a step sees the results of earlier siblings and of enclosing blocks only; a result written in one branch is not visible after the branch unless every branch writes it | `close.x` used after the `find_tasks` block |
| **Loops**: results inside a loop are visible after it only as a **list** (a loop may run zero times) | using `item_total` after a `for_each` as a single value |
| **Types**: declared types use a **subset of JSON Schema** (object, array, string, integer, number, boolean, enum, nullable; no `oneOf`), so compatibility is checkable | comparing `fields.amount_cents` with a string |
| **Outputs** are written on every route, or declared optional | `matched` never written when the answer is `no` |
| Mandatory outcomes of section 2 exist | a `decide` without `unsure` |
| Actuators: every tool used is declared and the workflow holds the rights | a send step without the mail actuator |
| Calls: depth ≤ 5; a `queued` workflow cannot reach itself through calls | A → B → A with A queued |
| Inputs exist; output schema is valid; changing outputs revalidates every caller | renaming `amount` breaks a workflow reading it |
| Subscriptions name exact approved [event kind versions](07-inputs-and-apis.md#2-event-kinds) | subscribing to bare `mail.received` |
| Limits: loops have a maximum, model steps a budget and a model with a known price | `for_each` without `max` |
| N1 code passes its examples (zoom 5) | a transform whose example output differs |

An invalid definition **never produces a card**: the coordinator gets the errors (code, path, step
id, message) and corrects them. Deleting a workflow that others call is refused.

The current workflow editor's diagnostics (code, path, node id) and rules ("not upstream", "is
set", fixed choices) are the base to reuse.

## 4. Persona definitions

Same format and cycle (version, hash, card). **The definition is the single source of truth** for:
role, base instructions, tools, skills, budget and topic. Rights rows (`grant`) for its tools are
**derived** from the active definition at activation. The owner may directly narrow a grant by
[revoking it](06-rights-guard-secrets.md); direct writes cannot add or widen rights. Settings hold
only budget defaults for new personas; resolved limits are stored in the approved definition.

What changes during a persona's life — its memory files (`memory.md`) and key-value space — is not
part of the definition and needs no card. A persona cannot rewrite its base instructions: they live
in the definition, not in a file of its folder.

A persona session uses the persona version active when the session started; a new version applies
to new sessions.

## 5. Drafts, versions, activation, rollback

```mermaid
stateDiagram-v2
    [*] --> Draft: coordinator or owner writes
    Draft --> Draft: validation errors, corrected
    Draft --> Proposed: valid, version created, card sent
    Proposed --> Draft: card refused or expired, or draft edited (card withdrawn)
    Proposed --> Draining: card approved
    Draining --> Active: running instances finished, kept events released in order
    Active --> Superseded: a newer version becomes active
```

- **Drafts** live in the `change` table. A **version** (number + hash) is created when a valid
  draft is proposed; the history of versions is never deleted.
- **Approval** consumes the card, checks that the active version is still the one the change was
  based on (otherwise refused: two proposals on one base, only one applies), and recomputes the
  rights delta, in one transaction.
- **Draining** (workflows): from approval, new events are kept aside as held runs; running and
  card-waiting instances of the old version finish; then, in one transaction, the new version
  becomes active, subscriptions switch, and held runs are released in admission order. A held event
  that the new version no longer subscribes to is reported to the owner, not dropped silently.
  **A refused or expired card changes nothing**: the workflow never stopped.
- **Rollback** creates a **new version** whose content is the old one's (v5 = content of v2), with a
  card showing the diff against the active version and the recomputed rights.
- A workflow **call** uses the callee's version active at the time of the call; a run pins only its
  own version.
- **Owner edits**: the owner may edit a definition, N1 code included, in the web app. The edit goes
  through the same validation and examples; the web activation screen, where the owner sees the
  exact change and confirms, is the card. The coordinator is told.

## 6. Cards for definitions

- The diff is computed between the active and proposed versions by **stable step id** (moves,
  added and removed steps, old and new values), plus the **rights delta** and the **affected
  readers** of changed outputs.
- In the web app: the full diff, rendered with the `similar` diff library on pretty-printed
  canonical JSON.
- On Telegram: the diff when it fits; otherwise a **summary, the rights delta, the hash and a link**
  to the full diff. **Approval from Telegram stays possible** in both cases (owner, 2026-12-03).
- N2 extensions are the exception: created and imported only in the web app (product spec 8).

## 7. Simulation

- Started **by the owner only**, on the last N real events of the workflow's inputs.
- **Reads** a timestamped snapshot of today's kanban, outputs and key-value spaces, labeled "simulated
  on the state of <date>" (owner, 2026-12-03); **writes** go to an in-memory overlay, so later
  simulated events see earlier simulated writes (two receipts for one invoice: the second sees the
  first close).
- **Actuators are fake** and return a declared sample result; nothing leaves; agent steps run with
  fake actuators too. `ask` records "would ask" and the branch stops there. The clock is each event's
  time.
- **Models run for real**, with the models the workflow declares (its sensitivity choice applies).
- **Budget**: simulations have **their own budget**, separate from the personas' (owner,
  2026-12-03); they are measured, never counted in persona usage or in the workflow's failure
  streak. An upper bound is shown before starting: N × Σ(step budget × loop maximum × price).
- Results are stored bound to the definition hash.
- Filtering and extraction happen locally before admission. For mail, simulation inputs and model
  prompts use only the stored extracted fields, not source content; simulations cannot rerun
  extraction. A fresh Thunderbird fetch would be a
  separate operation, not a replay.
- The current editor's replay sandbox (in-memory store, clock port) is the pattern; its scripted
  extraction and its run inside the writer transaction are not reused.

## 8. Source of truth, export and import

The database is the only source of truth. **Export** writes one canonical file per definition into a
folder; **import** goes through the same validation and card as a creation (N2 extensions: web app
only).

## 9. Reuse

From the current workflow editor: stale-base check, one pending edit per target, revalidation and
rights-delta recheck inside the activation transaction, rights-delta banner on cards, rollback that
never restores rights silently; the validation diagnostics. New dependency: a JSON Schema validation
crate (none in the workspace today).

## 10. Checks

| Contract | Proof |
| --- | --- |
| Equivalent spellings (key order, defaults filled, whitespace) give the same hash; reordering steps does not | canonicalization tests |
| Duplicate keys and non-integer numbers are refused | parser tests |
| The hash changes when a prompt, schema or N1 code changes | edit each embedded part |
| Step ids are unique; reserved names refused | duplicate id definition |
| Each validation rule refuses its counter-example with code, path and step id | one invalid definition per row of section 3 |
| No card is created for an invalid definition | coordinator flow test |
| Two proposals on one base: only one applies | concurrent approvals |
| Approval drains: held events wait, card-waiting instances finish, held runs released in order | approve while v1 runs and waits for a card |
| A refused or expired card leaves the workflow running unchanged | refuse after proposal |
| A held event no longer subscribed is reported | drop a subscription in v2 |
| Changing outputs revalidates callers; deleting a called workflow is refused | caller graph tests |
| Rollback creates a new version and shows the rights delta | roll back across a rights change |
| Persona rights derive from the definition; direct revocation may only narrow them | set `revoked_at`: accepted; add, widen or revive a grant directly: refused |
| Simulation: no effect, task, output, usage or failure-streak change; later events see earlier writes; result bound to the hash | two receipts, one invoice |
| A long diff can still be approved on Telegram from its summary | oversized definition |
| Export then import of an unchanged definition is a no-op | round trip |
