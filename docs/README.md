# WithNav documentation

The index of the documentation: which document answers which question, for whom, and whether it can be
trusted today.

**For whom**: a *user* runs WithNav, a *contributor* changes the code, a *maintainer* decides and
publishes.

**State**:

- *current*: describes the product or the code of today. If it is wrong, correct it.
- *specification*: says what must be built and why. Parts of it may not be built yet.
- *historical design*: kept for its reasoning, not kept up to date. Do not implement from it.

## Where to start

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`README.md`](../README.md) | What is WithNav, and how do I install it? | user | current |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | How do I build, test and propose a change? | contributor | current |
| [`AGENTS.md`](../AGENTS.md) | What are the branches, checks and working rules? | contributor (AI agents first), maintainer | current |
| [`CHANGELOG.md`](../CHANGELOG.md) | What changed in each version? | user, maintainer | current |
| [`SECURITY.md`](../SECURITY.md) | How do I report a vulnerability, and what is in scope? | user, contributor | current |

## User documentation

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`book/src/`](../book/src/SUMMARY.md) | How do I install, configure and use nav? Published at <https://withnav.dev/docs/>. | user | current |
| [`instinct-flow.md`](instinct-flow.md) | How do I write a flow? Also a page of the guide. | user | current |
| [`vscode-withnav/README.md`](../vscode-withnav/README.md) | What does the VS Code extension do? Also a page of the guide. | user | current |
| [`examples/agents/`](../examples/agents/), [`models.example.json`](../models.example.json), [`config.example.json`](../config.example.json) | What does a working agent or configuration look like? | user | current |

## How the code works

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`ARCHITECTURE.md`](../ARCHITECTURE.md) | What runs, which module owns what, and where does new code go? | contributor | current; the one map of the code |
| [`CONTEXT.md`](../CONTEXT.md) | What does each word of the project mean? | contributor | current |
| [`webui/README.md`](../webui/README.md) | How do I work on the browser client? | contributor | current |
| [`crates/instinct-flow/README.md`](../crates/instinct-flow/README.md) | How does a program use the flow engine? | contributor | current |
| [`agents/`](agents/) | How do AI agents use the issue tracker, the labels and the vocabulary? | contributor (AI agents), maintainer | current |

## Decisions

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`adr/`](adr/) | Why is it built this way? One decision per file, numbered. | contributor, maintainer | read the status at the top of each file; a dated note says what changed since |

Good first reads: [0015](adr/0015-permission-rules-and-instinct-flow.md) (permissions),
[0013](adr/0013-instinct-flow-engine-crate.md) (flows), [0041](adr/0041-one-server-per-data-directory.md)
(one shared server) and [0017](adr/0017-assistant-generic-engine.md) (the assistant's engine).

## The assistant

The personal assistant is a second product on the same engine.

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`crates/assistant/README.md`](../crates/assistant/README.md) | How do I run, configure, back up and update it? | user, contributor | current |
| [`crates/assistant/API.md`](../crates/assistant/API.md) | What are its HTTP routes? | contributor | current |
| [`architecture/assistant-engine.md`](architecture/assistant-engine.md) | What must the product do? | contributor, maintainer | specification |
| [`architecture/assistant-tech/`](architecture/assistant-tech/README.md) | How must each part be built? | contributor, maintainer | specification |
| [`architecture/assistant-plan/`](architecture/assistant-plan/00-general.md) | In which order was it planned, and how was each step to be proven? | maintainer | historical design (the original plan, December 2026) |
| [`crates/assistant-n1-worker/README.md`](../crates/assistant-n1-worker/README.md) | How does the process that runs small transform programs work? | contributor | current |

## History

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`SPEC.md`](SPEC.md) | What was the first design of the agent core? | maintainer | historical design |
| [`PLAN.md`](PLAN.md) | What was the plan of its first phase? | maintainer | historical design |
| [`architecture/current.md`](architecture/current.md) | What did the code look like in November 2026, in diagrams? | maintainer | historical |
| [`architecture/v1/`](architecture/v1/README.md) | Which modular workspace was the code meant to become? | maintainer | target design of November 2026, future not decided |
| [`design/`](design/README.md) | How were the screens drawn before they were built? | contributor, maintainer | historical design |
| [`FLOWS_MIGRATION.md`](../src/navigator/FLOWS_MIGRATION.md) | How did the first pipeline become flows? | maintainer | historical |
| [`crates/assistant-poc/README.md`](../crates/assistant-poc/README.md) | How did the assistant's prototype work? Its `web/` folder is still the assistant's page. | maintainer | historical |
