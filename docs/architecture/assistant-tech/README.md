# Assistant technical specification

How the engine specified in [assistant-engine.md](../assistant-engine.md) is built. One document per
zoom; each choice of technology gets its own ADR. Working order: 1 → 2 → 4 → 3 → 5 → 6 → 7 → 8 → 9
→ 10; tests, proofs and contracts (11) are part of every zoom.

| Zoom | Document | Status |
| --- | --- | --- |
| 1. Execution core | [01-execution-core.md](01-execution-core.md) | Proposed, reviewed (Astra, Fable) |
| 2. Data and storage | [02-data-and-storage.md](02-data-and-storage.md), [ADR 0018](../../adr/0018-assistant-sqlite-storage.md) | Proposed, reviewed (Astra, Fable) |
| 4. Kanban and dispatcher | [04-kanban-and-dispatcher.md](04-kanban-and-dispatcher.md) | Proposed, reviewed (Astra, Fable) |
| 3. Definitions | [03-definitions.md](03-definitions.md) | Proposed, reviewed (Astra, Fable) |
| 5. N0 / N1 code | [05-code-n0-n1.md](05-code-n0-n1.md) | Proposed, reviewed (Astra, Fable), trial pending |
| 6. Rights, guard, secrets | [06-rights-guard-secrets.md](06-rights-guard-secrets.md) | Proposed, reviewed (Astra, Fable); 3 owner decisions pending |
| 7. Inputs and APIs | [07-inputs-and-apis.md](07-inputs-and-apis.md) | Proposed |
| 8. N2 extensions | — | next |
| 9. Software architecture | — | |
| 10. Surfaces | — | |
