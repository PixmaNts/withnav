---
title: "Workflows are tools; pinning is a per-persona context choice"
date: 2026-12-20
session_id: "ses_d6d3dc736ffeyzYIkGVv2Ljkzr"
status: accepted
baseline: "35c1ebf4791fc9c93ba33b4a38c72fea1415f62a"
note: "in service since release 0.10.0; see Notes"
scope: "WithNav Assistant: workflow discovery, invocation and delegation"
---

# Workflows are tools; pinning is a per-persona context choice

An assistant with dozens of workflows should not send dozens of tool schemas to the model
on every turn. Equally, a persona should not have to discover its usual entry points again
on every request. Use one workflow definition and two ways of presenting it.

## Decision

- **The Coordinator chooses what to pin for each persona** when proposing a workflow. It
  sees the whole chain. Pin useful entry points, not frequently executed implementation
  details. Explain this responsibility in the Coordinator's role and the authoring skill.
  Personas do not promote tools based on their own usage.
- **Primary** means the persona sees the callable tool and its arguments immediately.
  **Secondary** means the persona can find the workflow by searching its authorized catalogue
  and load the details on demand. These are not workflow types. A tool pinned for one persona
  can be secondary for another and a step inside another workflow.
- **Pinning is not authorization.** Only expose workflows the persona may use. Changing a
  pin neither grants nor revokes execution rights. Executing an approved chain does not ask
  again for access already granted to its steps. A direct invocation must be authorized in
  its own right; a pin cannot bypass a revocation.
- **A workflow delegates autonomous work by creating a Kanban task**, not by nesting a full
  persona session. The board controls assignment, dependencies, limits and recovery. A bounded
  model call inside a workflow is different: fixed instructions, selected data, declared tools
  and output, an enforced turn limit and an explicit remaining-turn count for the model.

## Example

A mail intake workflow calls a classifier, then creates one task per invoice for Budget.
Budget can use a pinned invoice-processing workflow. A document extraction workflow used by
both chains may be searchable for Budget without being permanently present in its context.
The engine does not need to understand invoices.

## Consequences

Invocation, visibility and scheduling are independent. Events remain valid entry points.
Changing a workflow's position in a chain does not require duplicating its definition.
Approval must make the proposed call surface and affected personas understandable.

A persona may call an authorized workflow in a turn the owner is not part of (a delegated task,
an automatic task): the call needs no question to the owner, because the version's execute
grant, the workflow's and persona's pause state and the daily run cap are the authorization,
and the run writes as the persona, not for the owner. An owner's "Always" allow rule on
`workflow_call` (or on a pinned tool) only skips the permission question; each workflow still
needs its own execute grant, so the rule never widens what a persona may call.

This decision refines the [product model](../architecture/assistant-engine.md) and
[call semantics](../architecture/assistant-tech/01-execution-core.md). It supersedes the
proposal to run a full agent inside a workflow. It neither removes the existing one-shot
`agent` step nor claims that all of the above is already implemented.

## Notes

- 2026-12-20, owner: a persona never pins its own tools. Unpinning a workflow revokes no right, as pinning
  grants none.
- 2026-12-22: implemented. A persona sees its pinned workflows as tools, finds the others with
  `workflow_search` and calls them with `workflow_call`. The Coordinator proposes `allow` and `pin`, and the
  owner approves them on the card. The set is fixed when a conversation starts.
- 2026-12-22: the `agent` step is no longer one-shot only. It may list tools and take up to 20 turns
  ([execution core, section 6.4](../architecture/assistant-tech/01-execution-core.md#64-the-agent-step)). It is still
  a bounded call, not a persona session.
