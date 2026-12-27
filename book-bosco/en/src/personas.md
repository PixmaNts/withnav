# Set up personas and their permissions

Open **« Personas »** (personas) and choose the one to set up. After a change, click **« Enregistrer »** (save). What you save applies at once, in conversations already open too, from your next message. An answer under way ends with what it had; a permission you remove is refused at once. The conversation says in one line which tools changed.

## Change the role or the model

- **« Rôle »** (role) tells the persona who it is and what it must do. Write it in the second person. The original ones are in French, and you can rewrite them. In an installation made before version 0.14 they stay in English: Bosco never rewrites a definition already saved.
- **« Modèle de ce persona »** (this persona’s model) replaces the default model.

**Choose who reads.** Under the model, **« Qui lit ce que lit ce persona »** (who reads what this persona reads) lists each model, with what it is given and when, from the saved settings. Tick **« N’utiliser que ce modèle »** (use only this model) so that nothing else reads its conversations: summaries, learning, permission review and the goal check use its model; permission judgement, pruning before a summary and the watch over long work are no longer run, and a call without a written rule asks you. No other model takes its place, even when it fails. A workflow that would hand its data to another model is refused, when proposed and when run. It can neither delegate nor give a task to a persona that reads with another model, or does not have the switch on itself; you can, from the page. The Coordinator, with its own model, can still read the tasks this persona writes and its answers to a delegation. Picking another model in a conversation is still possible, after a confirmation; after Bosco restarts, confirm again.

## Give a permission

In **« Droits (outils) »** (permissions, tools), a ticked box lets the persona use a tool. It may still ask for your agreement each time.

| You want to | Group | Tool |
|---|---|---|
| Read a web page | **« Web »** (web) | `fetch` |
| Draw its answers | **« Réponses dessinées »** (drawn answers) | the whole group |
| Run commands | **« Shell »** (shell) | `bash` |
| Set reminders for you | **« Rappels »** (reminders) | `timer_create` |
| Change Bosco’s settings | **« Réglages de Bosco »** (Bosco’s settings) | the whole group, Coordinator only |
| Prepare missions for you | **« Missions »** (missions) | `mission_draft`, Coordinator only |
| Prepare a persona for you | **« Introspection »** (introspection) | `persona_draft`, Coordinator only |
| Give work to another persona | **« Délégation »** (delegation) | `persona_delegate`, Coordinator only |

**Change settings by asking.** Write for example « garde une semaine de détail des exécutions » (keep one week of run detail). The Coordinator prepares the change, and a sheet in the conversation shows each setting before and after. Nothing changes until you press **« Enregistrer »** (save). From Telegram, open this conversation on Bosco’s page to press. It cannot change the public address, Telegram, MCP servers, providers, models, the sign-in, secrets or permissions. In an installation made before version 0.14, give it this right first: in **« Personas »**, open **« Coordinator »**, unfold **« Droits (outils) »**, tick **« Réglages de Bosco »** and save.

**Be careful with `bash`.** It runs commands with your user account. The persona’s folder does not confine it.

**Without you.** A persona holding `bash` or `fetch` also uses them when nobody is there: work the Coordinator hands it, an automatic task, a task you start. Each call is judged: your rules, then whether it only reads, can be undone, touches a secret, acts outside, and serves the goal. A refused call does not run; the persona is told why and tries another way, or the task becomes **« Bloquée »** with the reason. The task shows what ran and why it was allowed. This needs a model for **« Décision »** (**Administration > Rôles**); without it only your written rules let a call run. What counts as your request: your own words in the turn that hands the work over (not the Coordinator’s wording of it), and a task you wrote or start yourself. A task a persona created and Bosco started on its own gives none: only what reads, can be undone or changes nothing runs. A scheduled mission runs neither.

**Act on another machine.** With **« Shell »**, a persona also works through `ssh` on the machines that Bosco’s account can already reach, with nothing to install there. Write for example “look at the disk space of `my-server`”. It neither creates nor reads any key: you open the access, one machine at a time ([on NixOS](nixos.md#open-another-machine-to-them)).

**« Accès »** (access) set to **« Lecture seule »** (read only) removes the persona’s writing tools and `bash`, but changes nothing for the tools of MCP servers.

## After an update

When a version brings new permissions to a persona that comes with Bosco, **« Aujourd’hui »** (today) and **« Personas »** say them in words: « Bosco peut maintenant : … Donner ces droits au Coordinateur ? » (Bosco can now… give these permissions to the Coordinator?). **« Donner ces droits »** (give them) grants them at once; **« Choisir »** (choose) ticks them in the persona without saving; **« Non merci »** (no thanks) declines. A permission you removed yourself is not proposed again. On an older installation Bosco cannot always tell: it says « Certains ont peut-être été retirés par vous » (some may have been removed by you).

The role is never changed by itself. If yours is the former one, you can compare and take the new one. If you edited it, Bosco only says that a new version exists.

## Create, pause, delete

- **« Créer un persona »** (create a persona): you need at least an identifier and a role. It is available at once.
- **« Mettre en pause »** (pause): the persona starts nothing more and refuses your messages.
- **« Supprimer ce persona »** (delete this persona): erases its conversations and folder for good. The page shows the list before you confirm. The Coordinator cannot be deleted.

## Remove a permission you gave

1. Open **« Administration »** (administration), then **« Droits »** (permissions).
2. Find the line and click **« Retirer »** (remove).
3. Read what will stop working, then click **« Confirmer le retrait »** (confirm removal).

This screen lists what you granted beyond the ticked boxes: the rules saved with an `Always` button, the permissions of workflows, and the [extension buttons that send without asking](extensions.md#buttons-that-act-outside).

## Save a secret

Never paste a password into a conversation.

1. Open **« Administration »**, then **« Secrets »** (secrets).
2. Fill in **« Nom du secret »** (secret name) and **« Valeur »** (value).
3. Click **« Enregistrer le secret »** (save the secret).

The value is never shown again. You then use it by its name, in the form `{secret:name}`, for example in an MCP server. Model keys are set separately, in **« Fournisseurs »** (providers).

**When a persona asks for a secret.** The conversation shows **« Secret demandé »** (secret requested), with the reason and the name it will be kept under. Type the value and click **« Enregistrer dans le coffre »** (save to the vault), or **« Ignorer »** (ignore). The persona learns the name only. The request is answered on Bosco’s page alone: Telegram only says it waits there, with a link to the conversation when the page’s address is set, and a message is never taken for the secret. The Coordinator may ask by default; for another persona, tick `request_secret` in its permissions.

## Add tools with an MCP server

An **MCP server** is a program that brings tools, such as a web search or a mailbox. It runs with your account: add only those you trust.

1. Open **« Administration »**, then **« Serveurs MCP »** (MCP servers).
2. Click **« Ajouter un serveur HTTP »** (add an HTTP server) or **« Ajouter une commande locale »** (add a local command).
3. Fill in the form, then click **« Enregistrer »**.
4. In **« Personas »**, tick its tools for a persona and save.

**Ask the Coordinator.** Write for example « ajoute camofox, à l’adresse https://camofox.example/mcp » (add camofox at this address). The Coordinator proposes it in the conversation and in **« Aujourd’hui »**: the address, the tools asked for and who gets them. Type the token in the **« Jeton »** (token) field, then click **« Enregistrer dans le coffre »** (save to the vault): it enters neither the conversation nor the model. Click **« Tester »** (test), tick the tools to grant, then **« Enregistrer »**. Replacing a server withdraws what personas were granted of the former one, except the tools you tick. If you dismiss the proposal, the token is erased. From Telegram, open Bosco’s page. It proposes HTTP servers only, and OAuth sign-ins are not supported. Never paste a token in the chat; if you did, renew it with the service. In an older installation, first tick **« Serveurs MCP »** in the permissions of the **« Coordinator »** persona.

The form in Administration has a **« Jeton »** field too, which stores the token in the secrets for you.

There is nothing to restart: the persona has the tools at its next message. If Bosco cannot reach a server's new address, it says so and keeps the former connection.

The Coordinator can also give work to nav, Claude Code or Codex: see [Outside agents](outside-agents.md).

Next: [outside agents](outside-agents.md).
