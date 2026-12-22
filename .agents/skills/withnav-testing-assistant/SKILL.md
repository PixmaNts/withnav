---
name: withnav-testing-assistant
description: Acceptance self-test of an installed WithNav assistant (the `assistant` binary, its web page and Telegram), run by a coding agent with the owner at the page and on their phone. Load when the owner asks to test, validate or smoke-test the assistant after an installation or an update (short pass) or before a release (full pass).
---

# WithNav self-test: the assistant

You are a coding agent (nav or another one) with a shell on the assistant's machine, or with the
owner to type the commands there. Never run this from inside the assistant: a persona cannot test
the service that hosts it.

## Protocol

Follow the protocol of `withnav-testing` (`../withnav-testing/SKILL.md`): brief first and wait for
"go", one check at a time (what the owner does, the exact text, what you do next, then act), one
closed question per human observation, verdicts **PASS**, **FAIL** or **SKIP** with evidence, a
check that depends on what a model chose to do is **SKIP: invalid run**, report, cleanup, then
`post-analysis.md`. Its scenarios, fixtures and client skills do not apply here.

Differences:

- The briefing names the pass (short or full), the home (`--home <dir>`, or the user's directories
  when there is none), the page's URL, how `serve` runs (user service or terminal), the expected
  version, and whether you will drive a browser of your own.
- The run id is `date +%Y%m%d-%H%M%S`. **Everything you create is named `wnst-<run id>`** (in
  titles, workflow ids, persona ids, files), so it can be found again.
- Before each check, say whether it makes a **paid model call** (marked $) or sends a **Telegram
  message** (marked T).
- The report is `withnav-selftest-assistant-<run id>-report.md` in your workspace, with the same
  table, under `WithNav assistant self-test: <short|full>, <version>, <date>`.

Below, `A` stands for `assistant` or `assistant --home <dir>`. A service installed with
`install-service` runs `<home>/bin/current/assistant`: use that binary.

## Safety on a real instance

- Never read or print a secret: not `config/auth.json`, the env file, the credentials folder, the
  vault key, the Telegram token or `ASSISTANT_TOKEN`. Keys are typed by the owner, in the page.
- Never run `pair --revoke-all`, never press « Déconnecter tous les autres », and never revoke or
  replace a right, a rule, a secret, a source or a key the run did not create.
- Restore only into a new, empty folder, and never `serve` it: it holds the real keys and the real
  Telegram bot.
- A backup holds the provider keys in clear, and so does a restored home. Put both in a private folder
  beside the home (`mkdir -m 700 <parent of the home>/wnst-<run id>`, `<private>` below), never in
  `/tmp`, and do not open their files.
- What the model is shown goes to the owner's provider. Send only files this run made, never a
  screenshot or a document that was already there.
- Before any deletion, list what will go and compare it with what this run created, by exact path. If
  anything else is in it, stop and leave it: a name that starts with `wnst-` is not enough.
- Change a setting only after recording its value, and put it back.
- Change and approve only what this run created. Never switch « Tâches automatiques activées » on
  for an existing persona: it starts that persona's pending tasks, at a cost.
- Ask before restarting the service: it interrupts turns and runs in progress.
- Say in the briefing what stays for good on a real instance: retired workflows, finished or cancelled
  tasks, incidents of F8, and Telegram messages. A throwaway home avoids it for what needs no Telegram.

## What you can observe, and what only the owner can judge

With a browser tool or a computer-use tool you can open the page, click the labels below, read
text, take screenshots, set the viewport to 360 px and call the API from the page
(`fetch('/api/v1/health/detail')` sends the page's cookie, so no token is needed). Without one, the
owner does the clicks and you ask.

Only the owner judges: whether a Telegram message arrived, made a sound and reads well; the real
phone (keyboard, safe areas, QR code scan); whether an answer of the model is right and the French
is natural. A screenshot does not prove engine state: confirm it with a route or `health`.

**Your own browser.** It needs its own pairing, announced in the briefing: the link gives full
access. Run `A pair --url <url>` and open the printed link at once, in a fresh browser profile. It
works once and expires after five minutes; never copy it into chat or the report. At the end, press
« Déconnecter ce navigateur » in your browser; the owner checks Administration › Appareils.
A browser holds one session per host name, whatever the port: open a second instance in a private
window or another profile, or it replaces the owner's session.

## Short pass (about ten minutes, after an installation or an update)

- **A1 Version.** `A --version`, and `release` in `GET /api/v1/health/detail` for the running
  server; the owner reads « Version installée : » in Administration › Mises à jour. PASS when the
  three name the expected version. For a local build, `--version` reads `<version> (dev)` and `release`
  reads `dev`: record the commit the owner gives.
- **A2 Health.** `A health`. PASS on exit 0, `status` `ok`, `quick_check` `ok` (or `skipped`),
  `migration_marker` false, `engine_schema` equal to `latest_schema`, and `telegram.running` true when
  Telegram is configured. When a vault is used, read `vault.state` from `GET /api/v1/health/detail`:
  it must be `unlocked`. Your shell may lack the key that the service was given, so the command can
  say locked while the service is not. Record
  `pending_cards`, `unresolved_incidents`, `stalled_runs` and `disabled_workflows`: a non-zero one
  is a FAIL when the owner cannot explain it.
- **A3 Recent backup.** `last_automatic_backup` in the health output is less than 36 hours old. If
  it is absent or older, the owner presses Administration › Réglages › « Sauvegarder maintenant »
  and reads « Sauvegarde écrite. »; record why no nightly one exists (switched off is a choice).
- **A4 Page on the computer.** The page opens on « Aujourd’hui »; « Travail », « Workflows »,
  « Conversation », « Personas » and « Administration » each load. PASS when none shows
  « Moteur illisible » or « Lecture échouée ».
- **A5 Page on the phone.** The owner opens it on their phone: the bottom tabs read
  « Aujourd’hui », « Travail », « Workflows », « Chat », « Personas », « Admin ». PASS when each
  opens and nothing has to be scrolled sideways.
- **A6 Devices still paired.** In A4 and A5 neither browser asked to « Appairer ce navigateur », and
  Administration › Appareils (`GET /api/v1/admin/devices`) lists them.
- **A7 One conversation turn ($).** « Conversation » › « Nouvelle conversation », type
  `wnst-<run id>: réponds seulement « bien reçu »`, « Envoyer ». PASS when the answer arrives and
  no turn error shows.
- **A8 Scheduled workflow and Telegram button ($ T).** The owner asks the Coordinator, in the same
  conversation: `Propose un workflow wnst-<run id>-question qui, une seule fois dans 5 minutes, me
  pose la question « wnst-<run id> : continuer ? » avec les choix oui et non, puis ne fait rien.`
  On its card (« Aujourd’hui », « Changement à approuver ») the owner checks the time and presses
  « Activer » before it. At that time the owner receives the question on Telegram with the buttons
  oui, non and « Refuser », and taps **oui**. PASS when the buttons disappear, the card is gone
  from « Aujourd’hui » and, under « Workflows » › the workflow › « Exécutions », the run reads
  « Réussie » (`GET /api/v1/runs?workflow=wnst-<run id>-question`). Wait up to one minute for the
  message. Without Telegram, the owner answers on the card: PASS for the schedule, SKIP for the
  button.
- **A9 Way back.** Record the version of A1, `engine_schema`, `readlink <home>/bin/current` and
  `ls <home>/bin` when the home has them, and the backup's date and folder (Administration ›
  Réglages shows it). PASS when an earlier release folder or archive and a backup are both named.
  An older release cannot open a newer schema: going back after a migration means restoring the
  backup (`assistant restore <backup-dir> --home <new-empty-home>`).

## Full pass (before a release)

Run the short pass first, then these in order. F2 to F11 share one conversation and may run on a
throwaway home, except what needs Telegram.

- **F1 First start ($).** On a throwaway home, without printing the token:
  `ASSISTANT_TOKEN=$(openssl rand -hex 32) assistant --home <new-tmp>/home serve --listen
  127.0.0.1:<free port>` in its own terminal, then `assistant --home <new-tmp>/home pair --url
  http://127.0.0.1:<port>`, opened in a private window. PASS when « Connectez un fournisseur »
  shows; the owner types a key, « Tester la connexion » gives « Connexion réussie », « Continuer »,
  « Choisissez un modèle », « Parler au Coordinateur », and one message gets an answer. Stop it and
  `rm -r <new-tmp>` (ask first).
- **F2 Image and file ($).** Create `wnst-<run id>.txt` (one known word) and a plain red picture:
  `python3 -c "import struct,zlib;c=lambda t,d:struct.pack('>I',len(d))+t+d+struct.pack('>I',zlib.crc32(t+d));open('wnst-<run id>.png','wb').write(b'\x89PNG\r\n\x1a\n'+c(b'IHDR',struct.pack('>2I5B',64,64,8,2,0,0,0))+c(b'IDAT',zlib.compress((b'\0'+b'\xff\0\0'*64)*64))+c(b'IEND',b''))"`.
  Say that both go to the owner's model provider. « Joindre des images » and « Joindre des fichiers »,
  then ask what the file says and which colour the picture is. PASS when the word is quoted and the
  colour is red (or the page says the model
  « ne déclare pas lire les images »).
- **F3 Search.** Type `wnst-<run id>` in « Rechercher… ». PASS when « 1 conversation trouvée. » (or
  more, all from this run) shows and opens the conversation.
- **F4 Permission card ($).** Ask the Coordinator to write `wnst-<run id>` into the file
  `<owner's home folder>/wnst-<run id>.txt`, outside its own folder. When the card offers
  « Une fois » and « Refuser », the owner presses « Refuser ». PASS when the card reads « Refusé. »
  and the file does not exist. SKIP: invalid run when no card shows or the automatic review
  answered (record it, and remove the file).
- **F5 Workflow by conversation ($).** Ask for `wnst-<run id>-rappel`: every day at a time at least
  two hours away, create a task « wnst-<run id> » for me. PASS when a card shows with « Activer » and
  « Refuser » and nothing runs before the answer (`GET /api/v1/workflows` does not list it as
  active).
- **F6 Approve, pause, retire, bring back.** « Activer ». On its page: « Mettre en pause… », tick
  « J’ai compris que la pause n’arrête pas les exécutions déjà démarrées. », « Mettre en pause » (« Workflow
  en pause »); « Reprendre… », tick « J’ai compris que la reprise peut lancer des appels et des
  coûts. », « Reprendre »; « Retirer ce workflow… », « Confirmer le retrait » (« Workflow
  retiré. »); « Remettre en service… », « Remettre en service » (« Workflow remis en service. »).
  PASS when each message shows and the next occurrence is listed again at the end.
- **F7 Cancel a run ($ T).** Ask for `wnst-<run id>-attente`: once in 3 minutes, ask me a question.
  « Activer », let the question arrive and do not answer. « Exécutions » › the run › « Annuler cette
  exécution… » › « Confirmer l’annulation ». PASS when the run reads « annulée par vous », the card
  is gone, and tapping the old Telegram button changes nothing.
- **F8 A run that fails ($, and T when notifications are on).** Ask for `wnst-<run id>-echec`: once
  in 3 minutes, a transformation that divides by zero. « Activer » and wait. PASS when the run
  reads « Échouée » with its failed step named, and, with notifications on, one Telegram line names
  the workflow.
- **F9 A task given to a persona ($).** « Travail » › « Ajouter une tâche »: title
  `wnst-<run id> : réponds « fait »`, « Pour » a persona whose « Tâches automatiques activées » is off
  (on, it would start by itself), « Ajouter ». Open it, « Lancer », and « Lancer » again in the dialog.
  PASS when it ends « Terminée » with an answer
  (`GET /api/v1/tasks/{id}`).
- **F10 Create a test persona.** « Personas » › « Créer un persona »: « Identifiant »
  `wnst-<run id>`, a one-line « Rôle », no tool, « Créer ce persona ». Restart the service (ask first). PASS when it is
  listed and answers one message ($).
- **F11 Automatic tasks ($).** On the test persona only: tick « Tâches automatiques activées »,
  « Enregistrer », then add a task `wnst-<run id> auto` for it. PASS when it starts without
  « Lancer » and ends « Terminée » (`GET /api/v1/auto-tasks` counts it). Untick and save.
- **F12 Quiet hours ($ T).** Record « Début des heures calmes (HH:MM, votre fuseau) » and « Fin des
  heures calmes (HH:MM, votre fuseau) », set them around now, « Enregistrer les réglages ». Ask for
  one more one-off question `wnst-<run id>-calme` as in A8. PASS when the owner sees it arrive
  without sound. Answer it, restore both values and save. SKIP without Telegram.
- **F13 Decision model « Tester » ($).** Administration › Rôles › « Tester » on the decision model.
  PASS on « Réponse correcte en <n> ms. »; record any other message. SKIP when none is configured.
- **F14 Delete the test persona.** It cannot be undone. « Voir ce qui serait effacé », and check
  **before** going on: the persona is the one F10 created, its folder ends with `wnst-<run id>`, and
  `ls -A` on that folder shows only what this run put there. Anything else, or any doubt: stop here,
  SKIP, and tell the owner. Then ask him to type the identifier and press « Supprimer définitivement ».
  The folder goes at the next restart (ask first), with whatever was added to it meanwhile. PASS when
  the persona and its folder are gone after it.
- **F15 Backup and restore.** `A backup <private>/backup` (PASS on the `backup:`, `databases:` and
  `files:` lines), then `assistant restore <private>/backup --home <private>/restored` and
  `assistant --home <private>/restored health`. PASS when both exit 0. Do not serve it. Remove
  `<private>` at once (ask first): it holds the keys in clear.
- **F16 360 px.** Viewport 360 px (browser tool, or the owner's narrowest phone): the six tabs, one
  conversation, one workflow page and one Administration screen. PASS when nothing scrolls sideways
  (`document.documentElement.scrollWidth <= 360`) and the buttons of a card stay reachable.

## Cleanup

In this order, keeping whatever predates the run:

1. Every `wnst-<run id>` workflow: « Retirer ce workflow… » › « Confirmer le retrait ». Workflows are
   not deleted: say in the report which retired ones remain.
2. Every `wnst-<run id>` task still open: « Annuler la tâche ». Tasks are not deleted either.
3. Every conversation of the run: « Supprimer la conversation ». Attached files stay in the
   persona's folder: delete those named `wnst-<run id>`.
4. The test persona, if F14 did not remove it, with the same checks before confirming; then the test
   files, `<private>` and the temporary folders, by the exact paths you noted when you created them.
5. Settings recorded and changed: restore them and read them back.
6. Keep the backup named in A9. Remove any other backup the run made (« Supprimer » ›
   « Supprimer définitivement », or `rm -r`).
7. Disconnect your browser (« Déconnecter ce navigateur »), then `A health` once more.

The report ends with what was not covered (the update itself and its rollback, webhook and HTTP
sources, providers and secrets screens, forum topics, reminders and missions), what was left behind,
and the way back recorded in A9.
