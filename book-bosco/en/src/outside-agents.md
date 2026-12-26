# Outside agents

An **outside agent** is a program that can write code or work on a machine, such as nav, Claude Code or Codex. The Coordinator can give it work, which you follow as a task. Bosco talks to it with ACP (Agent Client Protocol).

Write for example « demande à Claude Code de corriger les tests qui échouent, et dis-moi ce qu’il a changé » (ask Claude Code to fix the failing tests, and tell me what it changed).

## Declare an agent

The agent must already work, with its model and its account, on the machine where it runs. Bosco starts it with the account that runs Bosco.

1. Open **« Administration »** (administration), then **« Agents extérieurs »** (outside agents).
2. Click **« Ajouter un agent »** (add an agent).
3. Fill in **« Identifiant »** (identifier), **« Nom »** (name), the program, the arguments (one per line) and the folder it will work in.
4. Click **« Essayer »** (try). Bosco starts the program, reads its name, version and modes, then stops it.
5. Click **« Enregistrer »** (save).

| Agent | Program | Arguments |
|---|---|---|
| nav | `nav` | `acp` |
| Claude Code | `claude-agent-acp` | none |
| Codex | `codex-acp` | none |

`claude-agent-acp` and `codex-acp` are separate programs, distributed on npm as `@agentclientprotocol/claude-agent-acp` and `@agentclientprotocol/codex-acp`. They need `node`. If Bosco does not find a program by its name, give its full path.

**On another machine, over SSH.** The program is `ssh`. The arguments are, one per line, the machine (`you@machine`), `nav`, then `acp`. The folder is then on the other machine, and Bosco does not check it before starting. `ssh` cannot ask you anything: the machine must already be known and the key usable without typing ([on NixOS](nixos.md#open-another-machine-to-them)). For a key held by an SSH agent, add this in **« Variables (une par ligne) »** (variables, one per line):

```text
SSH_AUTH_SOCK={env:SSH_AUTH_SOCK}
```

**Secrets.** A variable is written `NAME={secret:name}` (a Bosco secret) or `NAME={env:NAME_IN_BOSCO}`. Never write a token in the arguments.

**Ask the Coordinator.** Write for example « prépare un agent Codex dans /home/moi/projet » (prepare a Codex agent in that folder). It prepares a sheet in the conversation. Check the command, click **« Essayer »**, then **« Enregistrer »**, or **« Écarter »** (dismiss). Nothing starts before you press. If it says it cannot, open **« Personas »**, **« Coordinator »**, **« Droits (outils) »**, and tick `acp_agent_draft` under **« Connexions »** (connections).

## Choose the mode

The **« Mode »** field is set to **« Bypass : il agit sans demander »** (bypass: it acts without asking). The agent writes files and runs commands without consulting you. For this, Bosco turns on the agent’s matching mode: `bypass` for nav, `bypassPermissions` for Claude Code, `agent-full-access` for Codex.

To change it, click **« Modifier »** (edit), choose, then **« Enregistrer »**:

- **« Son propre mode »** (its own mode): the agent keeps its own settings. It asks for your agreement only if those settings say so.
- one of the modes it announced during the try, under its original name.

An agent that offers no bypass keeps its own mode, and the sheet says so. The task shows the mode actually used.

## Give the Coordinator the right

Declaring an agent is not enough.

1. Open **« Personas »**, then **« Coordinator »**.
2. In **« Droits (outils) »** (permissions, tools), under **« Agents extérieurs »**, tick the agent.
3. Click **« Enregistrer »**.

The Coordinator sees it in conversations opened afterwards, not in those already open. Only the Coordinator can have this right. If **« N’utiliser que ce modèle »** (use only this model) is ticked for it, nothing is given out: the agent calls its own model.

## Give work and follow it

Ask in a conversation with the Coordinator. A card may ask for your agreement before the work starts, depending on your rules and the « Décision » model. The agent gets the goal written by the Coordinator and your words from that message, nothing else from Bosco.

The work is a task in **« Travail »** (work) and runs in the background. The task then shows the agent’s answer, the tools it used, its mode and its version. That answer is text from outside: read it again before you rely on it. If [Telegram notifications](telegram.md#receive-alerts) are on, a message says the task is over.

- One work at a time per agent. Meanwhile, another request is refused.
- 30 minutes of work at most. Waiting for your agreement does not count.
- To stop it: open the task, click **« Arrêter »** (stop), then **« Arrêter la tâche »** (stop the task). What is already done stays done.

Bosco **never starts that work again**: the agent may already have changed files or sent something. If Bosco restarts, or loses the link to the agent during the work, the task becomes **« Échouée »** (failed) with **« Résultat inconnu »** (result unknown). Check what was done, then ask again in the conversation. **« L’agent n’a rien reçu »** (the agent received nothing) means nothing started.

## Answer a request from the agent

When the agent asks for agreement, the task shows **« Attend votre accord »** (waits for your agreement), and **« Aujourd’hui »** (today) points to it. Open it: the request shows the call, for example the command and the folders it touches. Click **« Autoriser une fois »** (allow once) or **« Refuser »** (refuse). There is no « always ».

With [Telegram](telegram.md), the same request arrives in your private chat with the bot, with the same two buttons. One answer is enough, on either side. A call that is too long, or holds a hidden secret or misleading characters, can only be refused from Telegram: answer on the page.

Without an answer after one hour (counted after quiet hours), it is a refusal. The deadline is written on the request. If the agent changes the call while you read it, that is a refusal too. The work goes on.

## Limits to know

- The agent follows its own rules. Bosco passes its requests on, but **does not confine it**: the chosen folder does not limit what it can read or change. The rules and permissions of your personas do not apply to it.
- It calls its own model, with its own account, which may be billed to you.
- Over SSH, a stop may not stop the work on the other machine. The task says so when the agent did not confirm.
- Removing the right or setting the agent to **« En pause »** (paused) does not cut a work under way.

## When it does not work

The agent’s sheet shows the result of the last try, often followed by the program’s message.

| You read | What to do |
|---|---|
| « Commande introuvable sur la machine qui héberge Bosco. » (command not found) | Give the full path of the program. |
| « La commande s’est arrêtée ou n’a pas répondu en ACP. » (stopped or did not answer in ACP) | Read the message below it. If it names `node`, Bosco lacks that program. |
| « Pas de réponse dans le délai. » (no answer in time) | Run the command yourself, with Bosco’s account, and see what it waits for. |
| « Demande une connexion à son compte, sur sa machine » (asks to be signed in) | Sign the agent in to its account, with the user and machine that run it. |
| « Ce dossier n’existe pas sur la machine qui héberge Bosco. » (no such folder) | Create it, or correct the path. |
| `Could not resolve hostname` | The machine name is wrong or unknown on the network. |
| `has no usable model` (nav) | First set up a model in nav, on the machine where it runs. |
| `Permission denied (publickey` (SSH) | The key is not accepted, or an SSH agent holds it: see the variable above. |

Next: [back up, restore, update](backup-update.md).
