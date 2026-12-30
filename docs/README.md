# WithNav documentation

The index of the documentation: which document answers which question, for whom, and whether it can be
trusted today.

**For whom**: a *user* runs WithNav, a *contributor* changes the code, a *maintainer* decides and
publishes.

**State**:

- *current*: describes the product or the code of today. If it is wrong, correct it.
- *specification*: says what must be built and why. Parts of it may not be built yet.

An outdated document is deleted, not kept here: git has the earlier versions.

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
| [`book-bosco/en/`](../book-bosco/en/), [`book-bosco/fr/`](../book-bosco/fr/) | How do I use Bosco, the personal assistant? In English and in French. | user | current |
| [`examples/agents/`](../examples/agents/), [`models.example.json`](../models.example.json), [`config.example.json`](../config.example.json) | What does a working agent or configuration look like? | user | current |

## How the code works

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`ARCHITECTURE.md`](../ARCHITECTURE.md) | What runs, which module owns what, and where does new code go? The short map of the code. | contributor | current |
| [`architecture/overview.md`](architecture/overview.md) | What runs and who talks to whom (nav, Bosco, clients, models, MCP, Telegram)? | contributor | current |
| [`architecture/crates.md`](architecture/crates.md) | Which crate owns what, and the workspace dependency graph? | contributor | current |
| [`architecture/entities.md`](architecture/entities.md) | What do the SQLite databases store, and what are the central types? | contributor | current |
| [`architecture/states.md`](architecture/states.md) | Which states can a task, run, effect, question, proposal, session, turn, agent work, or app take? | contributor | current |
| [`architecture/phases.md`](architecture/phases.md) | In what order do a turn, a permission, a task, a run, a button, an agent request, a restart and a restore happen? | contributor | current |
| [`CONTEXT.md`](../CONTEXT.md) | What does each word of the project mean? | contributor | current |
| [`testing.md`](testing.md) | What is tested, when, and what must pass before a release? | contributor, maintainer | current |
| [`acceptance/README.md`](../acceptance/README.md) | How do I run Bosco's acceptance journeys, or add one? | contributor | current |
| [`webui/README.md`](../webui/README.md) | How do I work on the browser client? | contributor | current |
| [`crates/instinct-flow/README.md`](../crates/instinct-flow/README.md) | How does a program use the flow engine? | contributor | current |
| [`architecture/v1/`](architecture/v1/README.md) | Which modular workspace could the code become? | maintainer | target design of November 2026, future not decided |
| [`design/`](design/) | What is the brand: names of the crew, colours, logos? Open `WithNav Brand.dc.html` through a local web server. | contributor, maintainer | current |
| [`agents/`](agents/) | How do AI agents use the issue tracker, the labels and the vocabulary? | contributor (AI agents), maintainer | current |
| [`essais/plan.md`](essais/plan.md) | How is the VS Code side panel with nav web's screen tried out, case by case? (In French.) | contributor | specification |

## Decisions

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`adr/`](adr/) | Why is it built this way? One decision per file, numbered. | contributor, maintainer | read the status at the top of each file; a dated note says what changed since |

Good first reads: [0015](adr/0015-permission-rules-and-instinct-flow.md) (permissions),
[0013](adr/0013-instinct-flow-engine-crate.md) (flows), [0041](adr/0041-one-server-per-data-directory.md)
(one shared server) and [0017](adr/0017-assistant-generic-engine.md) (Bosco's engine).

## Bosco

Bosco, the personal assistant, is a second product on the same engine.

| Document | Question it answers | For | State |
| --- | --- | --- | --- |
| [`crates/bosco/README.md`](../crates/bosco/README.md) | How do I run, configure, back up and update it? | user, contributor | current |
| [`architecture/bosco-engine.md`](architecture/bosco-engine.md) | What must the product do? | contributor, maintainer | specification |
| [`architecture/bosco-tech/`](architecture/bosco-tech/README.md) | How must each part be built? | contributor, maintainer | specification |
| [`crates/bosco-n1-worker/README.md`](../crates/bosco-n1-worker/README.md) | How does the process that runs small transform programs work? | contributor | current |
