# Agents

Cognition runs **agents**. An agent is a role: a prompt, a set of tools, an access level and,
optionally, a model and a variant. The agent you talk to is the **primary agent**. Others are
**subagents** that a primary agent hands a task to.

| Agent | Kind | What it does |
|---|---|---|
| `build` | primary | The default. Implements, verifies and reports. |
| `plan` | primary | Researches and writes Markdown plans. Gated calls are checked by Instinct; see [Permissions](permissions.md). |
| `vigie` | subagent | Read-only scouting of code, documentation and the web, with sources. |
| `lux` | subagent | Read-only analysis and expert advice. |
| `mousse` | subagent | Small local edits, after your approval. |
| `cartographe` | subagent, on demand | Writes Mermaid charts to `.withnav/charts/`. |
| `sondeur` | subagent, on demand | Root-cause work. Tests and profilers run after your approval. |

You switch the primary agent between turns (`/agent <id>`, or `tab` in the terminal client). The
agent sets what the model is told to do. It does not set what it may run; [permissions](permissions.md)
do that.

## Tools

Every agent can use `read`, `grep`, `glob` and `fetch`. An agent with `full` access also has
`write`, `edit` and `bash`. Other tools depend on the session:

| Tool | What it does | Who has it |
|---|---|---|
| `ask` | Ask you a question. | Not subagents, not read-only agents. |
| `request_secret` | Ask you for a [secret](secrets.md). | Not subagents, not read-only agents. |
| `skill` | Load a [skill](rules-and-skills.md). | Any agent, when skills are found. |
| `task` | Start a subagent. | Primary agents. |
| `steer_subagent` | Send a subagent new instructions. | Primary agents. |
| `decide_subagent` | Continue or stop a paused subagent. It cannot approve a permission. | Primary agents. |
| `project_group_add`, `project_group_remove`, `session_attach`, `session_detach` | Change project groups and attach projects to the session, for the [memory register](memory.md). | The main conversation, with a `full` access agent. |
| `intent` | Update the intent record. | [Editor sessions](glossary.md). |
| `reveal` | Open a file in your editor. | Editor sessions. |

[MCP servers](mcp-servers.md) add their own tools. Every call goes through the
[permission rules](permissions.md).

## Assign models to agents

In `config.json`, under `agents`:

```json
{
  "default_agent": "build",
  "agents": {
    "build": { "model": "omniroute/cc/claude-opus-5-5" },
    "vigie": { "model": "omniroute/openai/gpt-6-luna", "variant": "medium" }
  }
}
```

The rules:

- `default_agent` is the agent a new session starts with. It is `build` when absent, and it must
  be a primary agent.
- The default agent **must** have a usable chat model. Without one, WithNav does not start.
- Other agents are optional. An unassigned primary agent (such as `plan`) uses the default agent's
  model. An unassigned subagent uses its parent's effective model and variant, including any local
  override.
- An assignment whose model is unknown or unusable falls back to the default agent's model and
  logs a warning that names the agent and the model.
- An unknown or non-primary `default_agent`, or a default agent without a usable chat model, stops
  server and language-server startup. The error names the field, the model and the valid agents.
- An assignment in `config.json` wins over a `model:` in an agent definition's header.
- Adding an assignment does not create an agent definition.
- `variant` follows the same rules as for [layers](layers.md#assign-a-model).

To use the crew, call on `vigie` (scouting), `lux` (advice) or `mousse` (small edits). The others
are available on demand.

The old agent ids `explore`, `librarian`, `review`, `oracle` and `explorer` still resolve, to
`vigie`, `vigie`, `lux`, `lux` and `mousse`, with a deprecation warning. Use the new ids.

## Custom agents

Define an agent in a Markdown file in one of these folders. Later ones replace earlier ones with
the same id:

1. `~/.config/opencode/agents/*.md` (only read; shared with OpenCode)
2. `~/.config/withnav/agents/*.md`
3. `<project>/.withnav/agents/*.md`

A file is a YAML header between `---` lines, then a Markdown body that becomes the role prompt:

```markdown
---
description: Reviews diffs for missing tests
mode: subagent
model: omniroute/openai/gpt-6-astra
tools:
  write: false
  edit: false
access: read-only
---
You review a diff and list the changes that have no test.
```

| Header key | Meaning |
|---|---|
| `description` | What the agent is for. |
| `mode` | `primary`, `subagent` or `all`. `all` when absent. |
| `model` | Optional model. An assignment in `config.json` wins. |
| `tools` | A map of tool name to `true` or `false`. |
| `access` | `read-only` or `full`. `full` when absent. |

`build` and `plan` are reserved. A file with one of those names never replaces the built-in and is
reported. A malformed header rejects that file only. Other keys are kept but have no effect. Files are
read when a session starts or is resumed: at most 200 per folder, 64 KiB each.

Two complete examples,
[`examples/agents`](https://github.com/PixmaNts/withnav/tree/develop/examples/agents), can be copied
into one of these folders.

## Subagents

An agent can start a subagent with the `task` tool. A subagent is a real child session with its
own transcript. In the terminal client, the browser and VS Code you can open a subagent's read-only
transcript; in VS Code it takes the conversation's place until you go back. A subagent's permission
requests appear in the **parent** conversation, and you answer them there. Its result comes back to the parent once, as
text labelled untrusted.

A session runs up to `subagents.max_concurrent` subagents at once (default 4). A subagent's
step budget defaults to 50 (`WITHNAV_MAX_STEPS` overrides it for the process, children included),
and when it runs out it pauses and its parent is told, with how many steps it used and the last
tool activity. The parent can continue it with one more step budget, up to 3 times per subagent
(200 steps at most at the default budget, more if the override raises it), or stop it and start
a new subagent with a narrower task. Stopping keeps the output so far. After the third top-up, or
whenever you prefer, you can continue it yourself (`alt+c` in the terminal, a button in the browser and VS Code);
your continue does not use a top-up.
