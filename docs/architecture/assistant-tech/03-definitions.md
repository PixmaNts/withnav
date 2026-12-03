# Technical specification 3: definitions

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(sections 4.2, 4.3, 4.7, 4.9, 5, 6.3). Storage: [zoom 2](02-data-and-storage.md)
(`definition_version`, `change`, `card`). Settled with the owner in the technical grill of
2026-12-03.

A **definition** is the reviewed description of something the engine runs or hosts: a workflow, a
persona, an input, an N2 extension. The coordinator (a model) writes it; the owner reads it as a
graph in the web app and as a diff on a card.

## 1. Format

- Stored as **JSON**, validated by a **JSON Schema per definition kind** (the schema describes the
  workflow language itself).
- **Normalized before hashing** (keys sorted, no insignificant whitespace, numbers in one form), so
  the same content always gives the same hash and a card binds to the exact change.
- Shown in the web app as a graph, with an optional YAML rendering for reading.

Reasons: a model writes JSON with fewer shape errors than YAML; YAML allows several spellings of
the same data, which complicates hashing; a custom language would need a parser and teaching the
model its syntax.

## 2. Workflow shape: nested blocks

No free graph with arbitrary jumps. A workflow is a **sequence of steps**; a branch contains its
branches, a loop contains its body (as Home Assistant scripts do). Consequences: no arbitrary jump,
loops bounded by construction, readable diffs. The web app still draws a graph.

```json
{
  "kind": "workflow",
  "id": "receipt",
  "persona": "budget",
  "mode": "queued",
  "inputs": ["mail.personal"],
  "subscribe": [{ "event": "mail.received", "when": "true" }],
  "limits": { "allowance_s": 180 },
  "outputs": { "matched": { "type": "boolean" } },
  "steps": [
    { "id": "kind", "decide": { "question": "Is this mail a payment receipt?", "answers": ["yes", "no"] } },
    { "id": "gate", "if": "kind.answer == 'yes'", "then": [
        { "id": "fields", "llm": { "prompt": "receipt-fields", "schema": "#/defs/receipt" } },
        { "id": "match", "find_tasks": { "state": "waiting", "where": "waiting_for.reference == fields.reference" } },
        { "id": "one", "if": "len(match.tasks) == 1",
          "then": [ { "id": "close", "task": { "update": "match.tasks[0]", "state": "done", "result": "fields" } } ],
          "else": [ { "id": "ask", "ask": { "context": "fields", "options": ["choose invoice", "ignore"] } } ] },
        { "id": "out", "output": { "matched": "len(match.tasks) == 1" } }
    ] }
  ]
}
```

(Illustrative only: the exact keys are fixed by the JSON Schema written at implementation.)

## 3. Validation before any card

| Check | Example of a refusal |
| --- | --- |
| Shape against the JSON Schema | an `if` without `then` |
| References: every path points to an existing earlier result of a compatible type | `fields.amount` used before `fields` exists, or compared with a string |
| Actuators: every tool used is declared and the workflow holds the rights | a `send_mail` step without the mail actuator |
| Calls: depth ≤ 5; a `queued` workflow cannot reach itself through calls | A → B → A with A queued |
| Inputs and outputs: linked inputs exist; output schema is valid | subscription to an unknown event kind |
| Limits: loops have a maximum, model steps a budget | `for_each` over an unbounded list without `max` |

An invalid definition **never produces a card**: the coordinator gets the errors (path + message)
and corrects them.

## 4. Persona definitions

Same format and cycle (version, hash, card): role, instructions ("soul"), tools, skills, budget,
topic. What changes during a persona's life — its memory and key-value space — is **not** part of
the definition and needs no card.

## 5. Versions, activation, rollback

```mermaid
stateDiagram-v2
    [*] --> Draft: coordinator writes
    Draft --> Draft: validation errors, corrected
    Draft --> Proposed: valid, change recorded, card sent
    Proposed --> Active: card approved (workflow idle or drained)
    Proposed --> Draft: card refused or expired, or draft edited (card withdrawn)
    Active --> Superseded: a newer version becomes active
    Superseded --> Proposed: rollback = new card for this version
```

- Every save creates a **numbered version with its hash**; the history is never deleted.
- The active version is the one the last approved card activated. Activation needs the workflow to
  have no running instance (zoom 1, product spec 4.7).
- **Rollback** re-proposes an old version with a new card showing the diff against the active one.

## 6. Simulation

- Replays the workflow on the **last N real events** of its inputs (the owner chooses N).
- **Actuators are fake**: nothing leaves, nothing is written to the kanban or outputs.
- **Models run for real**, so the owner sees real decisions; the estimated cost is shown before
  starting and the actual cost after.
- Mail events keep only extracted fields (zoom 2), so a simulation replays those fields; it cannot
  test a change to the extraction itself on mails already deleted.
- The current invoice runtime's edit replay (a candidate definition run on recorded facts in an
  isolated database) is the base to reuse.

## 7. Source of truth, export and import

The database is the only source of truth. **Export** writes one file per definition into a folder
(for reading, archiving or versioning with git); **import** goes through the same validation and
the same card as a creation.

## 8. Checks

| Contract | Proof |
| --- | --- |
| The same content always gives the same hash; a one-character change gives another | normalization tests (key order, whitespace, numbers) |
| Each validation rule refuses its counter-example with a path and a message | one invalid definition per row of section 3 |
| No card is ever created for an invalid definition | coordinator flow test |
| A card approves exactly the version it showed; editing the draft withdraws it | edit between card and answer |
| Activation waits for running instances to end | activate while a run is in progress |
| Rollback produces a card with the diff against the active version | roll back two versions |
| A simulation produces no effect, task or output, and reports its cost | simulation with counting fake actuators |
| Export then import of an unchanged definition is a no-op | round-trip test |
