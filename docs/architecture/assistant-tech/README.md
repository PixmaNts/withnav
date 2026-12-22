# Assistant technical specification

How the engine specified in [assistant-engine.md](../assistant-engine.md) was designed, one document per
zoom. They were written between 2026-12-03 and 2026-12-08, before the code. The assistant is in service
since release 0.10.0 (2026-12-21); the statuses below were checked against release 0.11.0 on
2026-12-22.

**How to read a zoom.** An « As built » paragraph says what exists and wins over the design text around
it. The tables of checks at the end list what the design wanted proven, not existing tests. For what the
code does today, the sources are the [ADRs](../../adr/), the
[assistant README](../../../crates/assistant/README.md), its
[HTTP API](../../../crates/assistant/API.md) and [ARCHITECTURE.md](../../../ARCHITECTURE.md).

| Zoom | Document | Status |
| --- | --- | --- |
| 1. Execution core | [01-execution-core.md](01-execution-core.md) | In service. Not built: retries, failure branch, calls in the background |
| 2. Data and storage | [02-data-and-storage.md](02-data-and-storage.md), [ADR 0018](../../adr/0018-assistant-sqlite-storage.md) | In service; the list of tables differs |
| 3. Definitions | [03-definitions.md](03-definitions.md) | In service for workflows and HTTP sources. Personas are files. Draining abandoned; export and import not built |
| 4. Kanban and dispatcher | [04-kanban-and-dispatcher.md](04-kanban-and-dispatcher.md) | In service, replaced in large part by [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md) and [ADR 0029](../../adr/0029-automatic-tasks.md). Budgets postponed |
| 5. N0 / N1 code | [05-code-n0-n1.md](05-code-n0-n1.md) | In service. N1 as in [ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md) and [ADR 0022](../../adr/0022-transform-step.md) |
| 6. Rights, guard, secrets | [06-rights-guard-secrets.md](06-rights-guard-secrets.md) | In service in part. A shell and local programs can be granted and are not confined |
| 7. Inputs and APIs | [07-inputs-and-apis.md](07-inputs-and-apis.md) | Mostly not built: a data-free webhook and HTTP sources exist. Mail reader removed |
| 8. N2 extensions | [08-n2-extensions.md](08-n2-extensions.md) | Not built; postponed by the owner on 2026-12-21 |
| 9. Software architecture | [09-software-architecture.md](09-software-architecture.md) | In service in part: crates, tool gate and file confinement |
| 10. Surfaces | [10-surfaces.md](10-surfaces.md) | In service in another form; the contract is the [HTTP API](../../../crates/assistant/API.md) |
