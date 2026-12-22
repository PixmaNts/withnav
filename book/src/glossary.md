# Glossary

**Agent**
: A role Cognition plays: its prompt, tools, access and an optional model and variant. `build`,
  `plan`, `vigie`, `lux`, `mousse`, `cartographe`, `sondeur` or a [custom one](agents.md).

**Beacon**
: A short remark from the Metacognition layer, tied to a line, signed by Nav. It never changes your
  code.

**Bypass**
: A switch for one session that skips ordinary permission prompts. `deny` rules and protected
  requests still apply. See [Permissions](permissions.md#bypass).

**Captain**
: You. The human writing the code, and the default author of every line.

**Catalogue**
: `models.json`: the gateways and models available. See [Gateways and models](models.md).

**Delegation**
: You explicitly asking Nav to do a piece of work itself, instead of guiding you through it.

**Default agent**
: The agent a new session starts with. `default_agent`, or `build` when absent.

**Editor session**
: A session started by an editor client. It adds the pair-programmer prompt and the `intent` tool.

**Flow**
: A TOML file that says which questions Instinct answers on an event, and what to do with the
  answers. See [InstinctFlow](instinctflow.md).

**Gateway**
: An endpoint declared under `providers` in `models.json`. The first part of a model's name.

**Goal**
: What counts as done for one conversation, set with `/goal`. See
  [Session goal](using-nav.md#session-goal).

**Intent record**
: `.withnav/intent.md` in a project: what you are trying to do. Metacognition compares your code
  with it.

**Layer**
: One of four roles: Reflex, Instinct, Metacognition and Cognition. See [Layers](layers.md).

**Ledger**
: The record of what a conversation did: turns, changed files, commands and open questions. See
  [The session ledger](using-nav.md#the-session-ledger).

**Memory item**
: A fact or decision saved for later conversations, with `/remember` for example. See
  [Memory register](memory.md).

**Nav**
: Your single point of contact. It runs the `build` and `plan` agents. WithNav is the whole
  system.

**Remark**
: See Beacon.

**Secret**
: A value such as an API key that you give an agent outside the chat. Commands get it as an
  environment variable. See [Secrets](secrets.md).

**Subagent**
: An agent that another agent hands a task to. See [Agents](agents.md#subagents).

**Suggestion**
: Ghost text from the Reflex layer. It becomes code only when you accept it.

**Variant**
: A named set of request fields, such as `reasoning_effort`, that a model offers. See
  [Variants](models.md#variants).

**Verdict**
: Your rating of a remark: useful, noise or dismissed.

**Yolo**
: A setting that turns every permission check off. See [Permissions](permissions.md#yolo).
