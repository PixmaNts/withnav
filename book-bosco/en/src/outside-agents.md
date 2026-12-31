# Outside agents and MCP servers

Two ways to extend what Bosco knows how to do.

| | It is | Example |
|---|---|---|
| **MCP server** | A program that brings tools to your personas | a web search, your mails |
| **Outside agent** | Another program that does work with its own model and its own tools | nav, Claude Code, Codex |

Add only those you trust: they run with your account.

## Add an MCP server

1. Open « Administration », then **« Serveurs MCP »** (MCP servers).
2. Click **« Ajouter un serveur HTTP »** (add an HTTP server) or **« Ajouter une commande locale »** (add a local command).
3. Fill in the form, then **« Enregistrer »** (save). The **« Jeton »** (token) field puts the token in the vault for you.
4. In « Personas », tick its tools for a persona and save.

There is nothing to restart. If Bosco cannot reach a server’s new address, it says so and keeps the former connection.

**Or ask Bosco**: `add camofox, at the address https://camofox.example/mcp`. He proposes it.

1. Type the token in the proposal’s field, then **« Enregistrer dans le coffre »** (save to the vault).
2. Click **« Tester »** (test), tick the tools to grant.
3. Click « Enregistrer ». If you dismiss the proposal, the token is erased.

- Bosco proposes HTTP servers only. OAuth sign-ins are not supported.
- Replacing a server removes the rights given on the old one, except the tools you ticked.
- Never paste a token in the conversation. If you did, renew it with the service.

## Give work to an outside agent

Write for example « ask Claude Code to fix the failing tests, and tell me what it changed ».

### Declare an agent

The agent must already work, with its model and its account, on the machine where it runs. Bosco starts it with the account that runs Bosco.

1. Open « Administration », then **« Agents extérieurs »** (outside agents).
2. Click **« Ajouter un agent »** (add an agent).
3. Fill in **« Identifiant »** (identifier), **« Nom »** (name), the program, the arguments (one per line) and the folder it will work in.
4. Click **« Essayer »** (try). Bosco starts the program, reads its name, its version and its modes, then stops it.
5. Click « Enregistrer ».

| Agent | Program | Arguments |
|---|---|---|
| nav | `nav` | `acp` |
| Claude Code | `claude-agent-acp` | none |
| Codex | `codex-acp` | none |

`claude-agent-acp` and `codex-acp` are separate programs, distributed on npm as `@agentclientprotocol/claude-agent-acp` and `@agentclientprotocol/codex-acp`. They need `node`. If Bosco does not find a program by its name, give its full path.

**On another machine, over SSH.** The program is `ssh`. The arguments are, one per line, the machine (`you@machine`), `nav`, then `acp`. The folder is then on the other machine, and Bosco does not check it before starting. `ssh` cannot ask you anything: the machine must already be known and the key usable without typing ([on NixOS](nixos.md#open-another-machine-to-it)). For a key held by an SSH agent, add this in **« Variables (une par ligne) »** (variables, one per line):

```text
SSH_AUTH_SOCK={env:SSH_AUTH_SOCK}
```

**Secrets.** A variable is written `NAME={secret:name}` (a Bosco secret) or `NAME={env:NAME_IN_BOSCO}`. Never write a token in the arguments.

**Or ask Bosco**: « prepare a Codex agent in /home/me/project ». He proposes it. Check the command (**« Corriger »** (correct) opens the form, where « Essayer » runs it), then click « Enregistrer » or **« Écarter »** (dismiss). Nothing starts before.

### Choose the mode

The « Mode » field is set to **« Bypass : il agit sans demander »** (bypass: it acts without asking). The agent writes files and runs commands without consulting you. For this, Bosco turns on the agent’s matching mode: `bypass` for nav, `bypassPermissions` for Claude Code, `agent-full-access` for Codex.

To change it, click **« Modifier »** (edit), choose, then « Enregistrer »:

- **« Son propre mode »** (its own mode): the agent keeps its own settings. It asks for your agreement only if those settings say so.
- one of the modes it announced during the try, under its original name.

An agent that offers no bypass keeps its own mode, and « Agents extérieurs » says so. The task shows the mode actually used.

### Allow Bosco

Declaring an agent is not enough.

1. Open « Personas », then Bosco.
2. In « Droits (outils) », under « Agents extérieurs », tick the agent.
3. Click « Enregistrer ».

Bosco sees it in conversations opened afterwards, not in those already open. He alone can have this right. If « N’utiliser que ce modèle » is ticked for him, nothing is given out: the agent calls its own model.

### Give work and follow it

Ask for it in a conversation with Bosco. **The work starts without asking you**, unless one of your « ask » rules targets it, even to an agent in « Bypass » mode. The agent receives the goal written by Bosco and your words from that message, nothing else from Bosco.

The work is a task in « Travail » and goes on in the background. The task then shows the agent’s answer, the tools it used, its mode and its version. That answer is text from outside: read it again before you rely on it.

- One work at a time per agent. Meanwhile, another request is refused.
- 30 minutes of work at most. Waiting for your agreement does not count.
- To stop it: open the task, click **« Arrêter »** (stop), then **« Arrêter la tâche »** (stop the task). What is already done stays done.

Bosco **never starts that work again**: the agent may already have changed files or sent something. If Bosco restarts, or loses the link to the agent during the work, the task becomes **« Échouée »** (failed) with **« Résultat inconnu »** (result unknown). Check what was done, then ask again in the conversation. **« L’agent n’a rien reçu »** (the agent received nothing) means nothing started.

### Answer a request from the agent

When the agent asks for an agreement, the task shows **« Attend votre accord »** (waits for your agreement) and « Aujourd’hui » points to it. The request shows the call, for example the command and the folders it touches. **« Autoriser une fois »** (allow once) or **« Refuser »** (refuse); there is no « always ». [Delays and Telegram](answering.md#if-you-do-not-answer).

If the agent changes the call while you read it, nothing is granted.

### What to know

- The agent follows its own rules. Bosco passes its requests on, but **does not confine it**: the chosen folder does not limit what it can read or change. The rules and rights of your personas do not apply to it.
- It calls its own model, with its own account, which may be billed to you.
- Over SSH, a stop may not stop the work on the other machine. The task says so when the agent did not confirm.
- Removing the right or setting the agent to **« En pause »** (paused) does not cut a work under way.

### When it does not work

The agent, in « Agents extérieurs », shows the result of the last try, often followed by the program’s message.

| You read | What to do |
|---|---|
| **« Commande introuvable sur la machine qui héberge Bosco. »** (command not found on the machine that hosts Bosco) | Give the full path of the program. |
| **« La commande s’est arrêtée ou n’a pas répondu en ACP. »** (the command stopped or did not answer in ACP) | Read the message below it. If it names `node`, Bosco lacks that program. |
| **« Pas de réponse dans le délai. »** (no answer in time) | Run the command yourself, with Bosco’s account, and see what it waits for. |
| **« Demande une connexion à son compte, sur sa machine »** (asks to be signed in to its account, on its machine) | Sign the agent in to its account, with the user and the machine that run it. |
| **« Ce dossier n’existe pas sur la machine qui héberge Bosco. »** (no such folder on the machine that hosts Bosco) | Create it, or correct the path. |
| `Could not resolve hostname` | The machine name is wrong or unknown on the network. |
| `has no usable model` (nav) | First set up a model in nav, on the machine where it runs. |
| `Permission denied (publickey` (SSH) | The key is not accepted, or an SSH agent holds it: see the variable above. |

Next: [back up, restore, update](backup-update.md).
