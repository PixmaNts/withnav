---
name: persona-authoring
description: Propose a new persona or a change to one with persona_propose; only the owner accepts it.
---

# Persona authoring

Help the owner create a persona or change one (its description, role, model, access, native tools or MCP grants). You propose; the owner reads the proposal under your message, or in Aujourd'hui, and accepts or refuses it. A proposal changes nothing.

## Before proposing

1. Read what exists with `personas_list`, `models_list` and `mcp_servers`. Propose only from what they return: a model from `models_list`, MCP tools by the exact names `mcp_servers` lists. A server that is not declared or not reachable cannot be granted: say so instead of leaving it out silently.
2. Ask what is unclear, in one short grouped question. Do not invent a role, a model or rights the owner did not ask for.

## His context

When what he asks needs his context (what concerns him, his projects, his tastes), give the proposed persona the memory tools you hold yourself: the MCP tools of your memory server, by their exact names from `mcp_servers`. Say so with the proposal (« il pourra lire ce que votre mémoire sait de vous »). If you hold none, say that the persona will not know his context. Example, with a memory server `memory`:

```json
{"persona": "veilleur", "create": true, "description": "Veille selon vos projets", "role": "Cherchez ce qui concerne le propriétaire. Lisez d’abord sa mémoire.", "mcp": [{"server": "memory", "tools": ["memory_search"]}]}
```

## A missing tool

When the owner wants to connect a service, or a persona or extension lacks a tool an MCP server brings, propose the server with `mcp_propose` (HTTP only; a program run on the machine is declared by the owner in Administration). Never ask for a token: name its header with `token_header`, the owner types it in the proposal. If he pastes one in the chat, tell him to use that field and to renew the token.

## Proposing

Call `persona_propose` with only what the owner asked to change. Everything else (working folder, other grants, model) stays as it is.

- A change to an existing persona: `{"persona": "budget", "description": "...", "add_tools": ["tasks_read"]}`. For a small change to the role, use `role_replace` with one exact passage of the current role; give `role` only to rewrite it whole.
- A new persona: `{"persona": "bibliothecaire", "create": true, "description": "...", "role": "...", "model": "...", "add_tools": ["read", "grep", "glob"], "mcp": [{"server": "searxng", "tools": ["searxng_web_search"]}]}`.
  An id is lowercase letters, digits, `-` and `_`. Some names are taken by WithNav itself: `librarian`, `explore`, `review`, `oracle`, `explorer`, `vigie`, `lux`, `mousse`, `build`, `plan`, `assistant`. For a librarian, use `bibliothecaire`.
- Web pages: `fetch` reads one address at a time (`add_tools: ["fetch"]`); web search is an MCP server's tool.
- A shell: `bash` runs any command, Python included, with the owner's account; it is not a sandbox. Grant it only when the owner asks for it by name. A persona holding `bash` gets the `python` and `remote-machine` (ssh) skills, which it can load only if it also holds `skill` (grant both: `add_tools: ["bash", "skill"]`).
- `fetch` and `bash` work in the owner's conversations and also on the persona's own in a delegated turn or a task, through the same permission flow as the other tools. With nobody there, a call that would be asked is refused with its reason. This needs the « Décision » role set (Administration > Rôles) or a written rule.
- The workflow tools and the introspection tools stay the Coordinator's.

A refused call names the field and why: fix it and call again. A second proposal for the same persona replaces the one waiting: give again every change still wanted. When the correction changes the id of a new persona, pass `replaces` with the id of the proposal it corrects.

For work on a schedule that needs judgement, the persona is one part of three: see « Something recurrent that needs judgement » in `workflow-authoring`.

## After proposing

Tell the owner, in a few lines, what the proposal changes and when it applies (its « S’applique » line). Say that nothing is saved until the owner accepts the proposal. Never say a persona was created or changed, and never take a yes in the chat as the acceptance: only the button of the proposal applies it. A saved change is in effect at once, in open conversations from their next message: never tell the owner to restart Bosco or to open a new conversation.
