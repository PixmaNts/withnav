# Assistant technical specification

How the engine specified in [assistant-engine.md](../assistant-engine.md) works, for someone who changes
it. Each document describes one part as it is in the code; what is planned or postponed is said so. The
reasons for the choices are in the [ADRs](../../adr/).

| Document | Question it answers | Status |
| --- | --- | --- |
| [01-execution-core.md](01-execution-core.md) | How does a run start, advance, call a tool and survive a restart? | in service in part |
| [02-data-and-storage.md](02-data-and-storage.md) | What is stored where, and how is it written and erased? | in service |
| [03-definitions.md](03-definitions.md) | How is a workflow written, checked, approved and replaced? | in service in part |
| [05-code-n0-n1.md](05-code-n0-n1.md) | What may an expression or a transform program do? | in service |
| [06-rights-guard-secrets.md](06-rights-guard-secrets.md) | Who may do what, what is confined and what is not? | in service in part |
| [07-inputs-and-apis.md](07-inputs-and-apis.md) | How should other programs send events, and the page follow changes? | mostly planned |
| [08-n2-extensions.md](08-n2-extensions.md) | How will generated code reach outside services? | postponed |

The kanban and its automatic tasks are in the [product specification](../assistant-engine.md#6-kanban-waking-and-incidents)
and in [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md) and
[ADR 0029](../../adr/0029-automatic-tasks.md). The page and Telegram are in the
[README](../../../crates/assistant/README.md) and the [HTTP API](../../../crates/assistant/API.md). The
crates and where new code goes are in [ARCHITECTURE.md](../../../ARCHITECTURE.md).
