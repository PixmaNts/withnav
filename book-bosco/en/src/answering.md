# Answer

Bosco asks you something in four ways. This page says where to see it, what each answer is worth and what happens if you do not answer.

| You see | It is | Does the work wait? |
|---|---|---|
| A **question** | What he must know from you to go on: a text, or a choice | yes |
| A **permission** | Your agreement for one precise call: send, write, search | yes |
| A **secret request** | A password or a key to put in the vault | yes |
| A **proposal** | Something prepared that does not exist yet: a workflow, an app, a persona | no |

## Where to find them

**« Aujourd’hui » lists everything that waits.** Start there.

| Request | Where to answer | On Telegram |
|---|---|---|
| A question, a permission or a secret of a conversation | In the conversation. « Aujourd’hui » leads there with **« Ouvrir la conversation »** (open the conversation) | If the conversation takes place there. A secret is always typed in the page |
| A workflow’s question | « Aujourd’hui », **« Voir la demande »** (see the request) | If the workflow has the right, shown when you accepted it |
| A permission of an [outside agent](outside-agents.md) | « Aujourd’hui » or the task | Yes, in your private conversation with the bot |
| An app’s **« Envoyer ? »** (send?) | The app’s page or « Aujourd’hui » | No |
| A proposal | Under the message that prepared it, or in « Aujourd’hui » | No. A proposed app is only announced there, with a link |

## Answer a question

- Click a choice, or type your answer then **« Envoyer »** (send).
- **« Ignorer »** (ignore) means « not now »: neither yes nor no. Bosco knows he has no answer and may ask again.
- A message written in the conversation answers its question. On Telegram, that is how you answer.

## What you are asked

**Everything goes through, except what is recognised as risky.** Reading, searching the web, writing a file, creating a task or a reminder: no question. A command, a tool or a write is stopped when it falls in one of these categories:

| Category (as the page names it) | Examples |
|---|---|
| « suppression » (deletion) | `rm`, `find -delete` |
| « disques et volumes » (disks and volumes) | `wipefs`, `zpool offline`, `zfs destroy` |
| « services et processus » (services and processes, stopping and restarting the machine included) | restarting a service, `kill`, `reboot`, `shutdown` |
| « conteneurs » (containers) | `docker rm`, `docker stop` |
| « historique git » (git history) | `git push --force`, `git reset --hard` |
| « système et paquets » (system and packages) | `nixos-rebuild switch`, uninstalling |
| « droits des fichiers » (file rights) | `chmod -R`, `chown -R` |
| « envoi de données » (sending data) | `curl -d`, `scp` to another machine |
| « fichiers sensibles » (sensitive files) | writing in `/etc`, `~/.bashrc` |
| « base de données » (database) | `DROP`, `DELETE` without `WHERE` |

A tool of an MCP server that its server does not declare read-only is stopped too.

- **« Toujours autoriser : suppression »** holds for **every** deletion, by every persona, in conversations and tasks.
- **« Toujours autoriser »** on a tool of an MCP server holds for every call of it, everywhere: every persona, conversations, tasks, and the workflow steps that call it, which no longer fail for lack of a rule.
- A command that writes into Bosco’s folders (settings, persona definitions, data) asks you, with no « Toujours », unless the « Décision » model finds you had asked for it; reading them asks nothing.
- A command that names a secret file (key, `.env`), or one that an « ask » rule of yours targets, asks you every time, with no « Toujours ».
- A few actions are refused whatever you answered: erasing `/`, your home folder or a system folder recursively, formatting a disk.
- This guards against accidents, it **does not confine**: see [the limits](troubleshooting.md#what-the-question-does-not-see).

## Answer a permission

Read what the persona wants to do, then choose.

| Button | Effect |
|---|---|
| **« Une fois »** (once) | This call goes. Next time, Bosco asks again. |
| **« Toujours autoriser »** (always allow) | It goes, and Bosco saves a **rule**: he will not ask again for this kind of action. The button says which. It is not always offered. |
| **« Refuser »** (refuse) | Nothing goes. You can write why; the persona looks for another way. |
| « Ignorer » | Nothing goes, without it being a refusal. |

- Writing « oui » allows nothing. A message sent while a permission waits sets it aside: the call does not go.
- To take back an « always »: [remove a right](personas.md#remove-a-right-you-gave).
- If you set a model for **« Décision »** (decision) (« Administration », « Rôles »), it may approve in your place a risky call your message asks for. It never refuses by itself. If it does not approve, a model set for **« Réflexion d’arrière-plan »** (background thinking) may still approve the call once while the question waits: **« Me laisser décider »** (let me decide) gives the hand back to you.

On Telegram, the buttons are **« Autoriser une fois »** (allow once), **« Toujours »** (always) and « Refuser ». A call too long for one message, or one that holds hidden characters, can only be refused from there: allow it in the page.

**A call left without an answer.** A tool that acts, such as one that sends a mail, may do its work and its answer never come back. If the persona wants to make the same call again in that conversation, Bosco asks you, even under **« Toujours autoriser »**: check first that it is not already done. If Bosco stops in the middle of a call (power cut, crash), it still asks you once the conversation is resumed, though the persona has forgotten that turn. If the failure of the call had already been recorded, after a restart Bosco no longer remembers it.

## Answer a workflow

In « Aujourd’hui », click « Voir la demande ».

1. Read the **« Données de l’exécution »** (data of the run). They come from the workflow, sometimes from a message received: it is not Bosco speaking. **« Les données exactes »** (the exact data) shows them as they are.
2. Click the answer you want.

When the workflow makes you choose in a list (three quotes, five ads), each item has its own **« Choisir »** (choose) button.

| Your gesture | What follows |
|---|---|
| An answer, or « Choisir » | The workflow goes on with what you saw |
| « Refuser », or **« Aucun »** (none) for a list | It follows the path planned for a refusal |
| « Ignorer », or nothing for 24 hours | It follows the « no agreement » path; the run shows **« Sans réponse »** (no answer) |

Closing the window answers nothing.

## Answer « Envoyer ? »

An app that wants to send something shows the destination and the whole content first.

- « Envoyer » (send) sends what you read. If the content changed in the meantime, nothing goes and Bosco asks again.
- **« Ne pas envoyer »** (do not send) leaves everything as it was.
- **« Ne plus demander »** (do not ask again), ticked with « Envoyer », then lets this button go without showing anything. Take it back in « Administration », **« Droits »** (rights).

## Give a secret

**Never paste a password in a message.** Use the **« Secret demandé »** (secret requested) field: type the value, then **« Enregistrer dans le coffre »** (save to the vault), or « Ignorer ». The model only learns that the secret is saved, and under which name.

## Answer a proposal

A proposal shows with the mention « Proposition ». Read it, then click its button: **« Activer »** (activate), **« Programmer »** (schedule), **« Enregistrer »** (save), **« Approuver »** (approve)… **« Écarter »** (dismiss) refuses it. For a scheduled task or an outside agent, **« Corriger »** (correct) changes one detail before you accept. Otherwise, ask Bosco for the correction.

- Nothing is saved before your click. A message in the conversation is not an agreement.
- You answer what you read. If it changed in the meantime, Bosco shows it again.
- A more recent proposal on the same thing replaces the older one.
- **« Ne peut plus être acceptée »** (can no longer be accepted) is followed by the reason, for example a past date. Dismiss it and ask again.

## If you do not answer

| Request | Delay | Then |
|---|---|---|
| A question, a permission or a secret of a conversation | none | It waits |
| A workflow’s question | 24 hours | The « no agreement » path |
| A permission of an outside agent | 24 hours | Nothing is granted; its work goes on |
| An app’s « Envoyer ? » | 24 hours | Nothing goes |
| A proposal | none | It waits for you in « Aujourd’hui » |

The deadline is written on the request when there is one.

**When nobody is there**, a persona working alone (a task, a scheduled task) asks no question. What would need your agreement is refused, and the task becomes **« Bloquée »** (blocked) if it cannot finish.

## After a restart

| Request | What stays |
|---|---|
| A question, a permission or a secret of a conversation | It still waits, on Telegram too. If the file to write changed since, Bosco asks again |
| A workflow’s question | It still waits |
| A proposal | It still waits |
| An app’s « Envoyer ? » | It still waits. If a file was to go, drop it again |
| A permission of an outside agent | It disappears: its work stopped with Bosco. The task says so |

Next: [tasks, scheduled tasks and reminders](tasks.md).
