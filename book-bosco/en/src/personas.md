# Personas, rights and secrets

You decide who works, with which model and with which tools.

Open « Personas », choose a persona, change, then click **« Enregistrer »** (save). It applies from your next message, in open conversations too. A right you removed is refused at once.

## Change the role or the model

- **« Rôle »** (role) tells the persona who it is and what it does. Write it in the second person: **« Vous tenez le budget de la maison »** (you keep the household budget).
- **« Modèle de ce persona »** (this persona’s model) replaces the default model.
- **« N’utiliser que ce modèle »** (use only this model): everything that reads its conversations goes through its model, or is not done. No other one replaces it, even when it fails. The detail is under **« Qui lit ce que lit … »** (who reads what … reads), with the persona’s name.

## Give a right

A **right** is what a persona may use. Under « Droits (outils) », a ticked box allows the tool; it may still ask for your agreement at each call.

| You want to | Group | Tool |
|---|---|---|
| Read a web page | « Web » | `fetch` |
| Run commands | « Shell » | `bash` |
| Displays | **« Affichages »** (displays) | the whole group |
| Set reminders | **« Rappels »** (reminders) | `reminder_create` |
| Give work to another persona | **« Délégation »** (delegation), Bosco alone | `persona_delegate` |
| Send a note to a workflow | « Notes vers un workflow », Bosco alone | `workflow_run_note` |

Bosco prepares personas, workflows, apps, scheduled tasks, settings and connections by default. He only proposes them.

- **`bash` runs commands with your account.** The persona’s folder does not confine it.
- **« Accès »** (access) set to **« Lecture seule »** (read only) removes the tools that write and `bash`, but changes nothing for the tools of MCP servers.
- **Without you**, a persona that has `bash` or `fetch` also uses them for its tasks, scheduled ones included. What is not risky goes through; a [risky call](answering.md#what-you-are-asked) you have not allowed for good is refused, and the task says which. For a task to be able to make it, make it once in a conversation and answer « Toujours autoriser ».
- **On another machine**, « Shell » allows `ssh` to the machines Bosco’s account already reaches. You open the access yourself ([on NixOS](nixos.md#open-another-machine-to-it)).

## Change the settings by asking

Write to Bosco: `keep one week of run detail`. He proposes the change, with each setting before and after. Nothing changes before « Enregistrer ».

He may propose automatic tasks, the time zone, conversation summaries, retention and backups. The rest is set in the page.

## Create, pause, delete

- **« Créer un persona »** (create a persona): an identifier and a role are enough. Or ask Bosco, and accept his proposal with « Créer ce persona ».
- **« Mettre en pause »** (pause): it starts nothing more and refuses your messages.
- **« Supprimer ce persona »** (delete this persona): its conversations and its folder are erased for good. The page shows the list before. Bosco cannot be deleted.

## Remove a right you gave

1. Open « Administration », then **« Droits »** (rights).
2. Find the line, click **« Retirer »** (remove).
3. Read what will stop working, then **« Confirmer le retrait »** (confirm the removal).

There you see your **« Toujours autoriser »** (always allow), the rights of workflows and the app buttons that send without asking.

## Save a secret

A **secret** is a password or a key, encrypted in the vault.

1. Open « Administration », then « Secrets ».
2. Fill in **« Nom du secret »** (secret name) and **« Valeur »** (value), then save.

The value is never shown again. You use it by its name, in the form `{secret:name}`. Model keys are set in **« Fournisseurs »** (providers).

A persona may also [ask you for a secret](answering.md#give-a-secret). Bosco has that right by default; for another persona, tick `request_secret`.

## After an update

When a version brings new rights, « Aujourd’hui » says so: **« Bosco peut maintenant : … »** (Bosco can now…). **« Donner ces droits »** (give these rights) grants them, **« Choisir »** (choose) ticks them without saving anything, **« Non merci »** (no thanks) dismisses them. Your role is never changed on its own.

Next: [outside agents and MCP servers](outside-agents.md).
