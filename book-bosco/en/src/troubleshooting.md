# Troubleshooting and limits

Finding why Bosco does not do what you expect, and what it cannot do yet.

## Start here

```sh
systemctl --user status bosco
journalctl --user -u bosco -n 50
~/bosco-home/bin/current/bosco --home ~/bosco-home health
```

`"status": "ok"` means Bosco is well. Also look at `pending_questions` (questions waiting), `disabled_workflows` (stopped after three failures) and `last_automatic_backup`.

## In the terminal

| Message | What to do |
|---|---|
| `must contain at least 32 visible ASCII characters` | Token too short: do the same step again and delete the old line |
| `run serve first` | Add `--home ~/bosco-home`, or start Bosco once |
| `is in use by another process` | Bosco already runs on this folder: stop it |
| `secrets vault: locked:key_missing` | [Create the vault](install.md#5-create-the-secrets-vault) or put its key back |
| `already exists; pass --force` | The service is already written: add `--force` |

## In the page

| You see | What to do |
|---|---|
| **« Appairer ce navigateur »** (pair this browser) | [Ask for a link](first-start.md#1-open-the-page) |
| **« E-mail ou mot de passe incorrect. »** (wrong e-mail or password) | [Replace the password](sign-in.md#forgotten-password) |
| **« Lecture échouée »** (read failed) | Bosco does not answer: see whether it is running |
| The first-start screen comes back | Check « Fournisseurs », then « Rôles » |
| **« Coffre verrouillé : clé absente. »** (vault locked: key missing) | Put `~/.config/bosco/vault.key` back |
| **« Quota du fournisseur épuisé. »** (provider quota used up) | Change the model, or wait |
| **« Authentification refusée par le fournisseur. »** (authentication refused by the provider) | Replace the key in « Fournisseurs » |
| **« La taille du contexte de … est inconnue »** (the size of the context is unknown) or **« trop petite »** (too small) | **« Indiquer cette taille »** (give this size), « Contexte » field |
| **« Réponse interrompue avant la fin. »** (reply cut before its end) | Send another message: what was received is kept |

## A workflow did not start

1. Open « Aujourd’hui »: its proposal may still be waiting.
2. On its page, check that it is **« Actif »** (active), and neither paused nor **« Retiré »** (retired).
3. Check that its persona is not paused.
4. Read **« Prochaine occurrence »** (next occurrence) and its time zone.

## A persona does not do a task

Open the task: **« Lancement automatique »** (automatic launch) says why it does not start alone, « Bloquée parce que » what stopped it.

## Restart

Only the public address and the trusted proxies ask for it: the page then offers « Redémarrer Bosco ». By hand:

```sh
systemctl --user restart bosco
```

What was planned goes on, and the [questions still wait](answering.md#after-a-restart). A task a persona was doing at that moment fails and is not redone alone.

## Texts from outside

**Bosco does not examine them yet.** A mail, a web page or the answer of a tool may hold orders that a model would follow.

- Give only the useful rights, especially `bash` and the tools that send.
- Read the whole call before you allow it.
- Be wary of a « Toujours autoriser » on a tool that sends.

## What the question does not see

Bosco recognises a [risky call](answering.md#what-you-are-asked) by the command as written, not by what it will do.

- The content of a script or of a `python -c` is not read.
- Replacing the content of a file asks nothing.
- A variable that names a sensitive file is not recognised. In Bosco’s folders only recognised writes are stopped (redirection, `tee`, `cp`, `mv`, `rm`, `sed -i`): `sqlite3`, `awk`, a script or any other detour goes through; this guards against accidents, it does not confine. After two `cd` through one of these folders, a question may be asked for nothing. Once deletion is allowed for good, `rm -rf "$folder/"*` runs even if the variable is empty.
- A web address can carry data out.
- Handing work to an outside agent asks nothing.
- `git checkout file` goes through if the file is already deleted.
- Searching a folder for a word (`grep`) also returns the lines of a file that one of your rules refuses to read.
- Reading through a looping link asks nothing (the read fails by itself).
- Conversely, a text that quotes `rm` or `drop` may be taken for the action.

## What Bosco cannot do yet

| Limit | Instead |
|---|---|
| A workflow does not go on after a step fails | Split what must not stop together |
| A workflow does not give a task a due date | Add it with **« Modifier »** (edit) |
| Only a scheduled workflow has « Lancer maintenant » | Give it a schedule, or start it with a [note](workflows.md#a-note-from-you) |
| A decision step needs a « Décision » model | Without it, ask for a simple condition |
| An app watches nothing as it changes | Use a [scheduled workflow](workflows.md#a-repeated-schedule) |
| An app does not read a PDF by itself | Grant an MCP tool that reads it, or give the CSV |
| Bosco does not add up for you | Ask for a tool that gives the totals |
| A reminder shows in the page only | See [reminders](tasks.md#set-a-reminder) |
| Telegram reads neither voice, nor video, nor file | Go through the page |
| Bosco does not confine an outside agent | [Read before you declare one](outside-agents.md#what-to-know) |

## After a restore, or with another access

- The rights removed since the backup have come back: [check them](backup-update.md#restore-on-the-same-machine).
- The backups are on the same disk: copy them elsewhere, and the vault key apart.
- The `pair` command written in the log forgets `--home`: use [the one in the guide](first-start.md#1-open-the-page).

## Report a defect

Open an issue on [GitHub](https://github.com/PixmaNts/withnav/issues) with the version, the exact message and what you were doing. Never attach a backup or the `config/` folder: your keys are in there.

Next: [Bosco on NixOS](nixos.md).
