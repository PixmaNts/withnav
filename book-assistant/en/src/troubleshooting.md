# Solve a problem

## Start here

See whether the assistant is running and what it says:

```sh
systemctl --user status withnav-assistant
journalctl --user -u withnav-assistant -n 50
```

Then ask it for its state:

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home health
```

`"status": "ok"` means its database is healthy. Also look for `pending_cards` (cards to decide), `disabled_workflows` (stopped after three failures) and `last_automatic_backup`.

## In the terminal

| Message | Cause and fix |
|---|---|
| `ASSISTANT_TOKEN must be set before serving` | The server token is missing: [step 5](install.md#5-create-the-server-token). |
| `must contain at least 32 visible ASCII characters` | The token is too short. Create one with the same step, and delete the old line. |
| `run serve first` | `--home ~/assistant-home` is missing, or the assistant has never started. |
| `is in use by another process` | The assistant is already running on this folder. Stop it first. |
| `secrets vault: locked:key_missing` | The vault does not exist yet or its key is missing: [step 6](install.md#6-create-the-secrets-vault). The rest works. |
| `already exists; pass --force` | The service is already written. Add `--force` to replace it. |

## In the page

| What you see | Cause and fix |
|---|---|
| **« Appairer ce navigateur »** (pair this browser) | The connection expired or was removed. [Ask for a link](devices.md#the-first-browser). |
| **« E-mail ou mot de passe incorrect. »** (wrong e-mail or password) | Try again, or [replace the password](sign-in.md#forgotten-password). |
| **« Lecture échouée »** (read failed), or a red box with **« Réessayer »** (retry) | The assistant does not answer. See whether it is running. |
| The first-start screen comes back | The default model can no longer be used. Check **« Fournisseurs »** (providers), then **« Rôles »** (roles). |
| **« Coffre verrouillé : clé absente. »** (vault locked: key missing) | Put `~/.config/withnav-assistant/vault.key` back, or create the vault. |
| A sentence starts with **« Quota du fournisseur épuisé. »** (provider quota used up) | Change the model, or wait for your quota to renew. |
| A sentence starts with **« Authentification refusée par le fournisseur. »** (the provider refused the authentication) | Replace the key in **« Fournisseurs »**. |
| A persona you created does not appear | Restart the assistant. |

## A workflow did not start

1. Open its page in **« Workflows »** (workflows).
2. Check that it is **« Actif »** (active), and neither paused nor **« Retiré »** (retired).
3. Check that its persona is not paused.
4. Click the first step of the drawing and read the next occurrence and its time zone.
5. If it is not in the list, its card may have expired. Ask again.

## A persona does not do a task

Open the task. The **« Lancement automatique »** (automatic launch) line says why it does not start on its own. **« Bloquée parce que »** (blocked because) says what stopped it.

## Restart

```sh
systemctl --user restart withnav-assistant
```

What was planned goes on. A task a persona was doing at that moment fails and is not redone on its own.

## Report a defect

Open an issue on [GitHub](https://github.com/PixmaNts/withnav/issues) with the version, the exact message and what you were doing. Never attach a backup or the content of `config/`: your keys are in there.
