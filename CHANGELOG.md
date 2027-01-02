# Changelog

All notable changes to this project. Versions follow [Semantic Versioning](https://semver.org/);
before 1.0, a minor version may break compatibility. New entries go under `Unreleased` as pull
requests land in `develop`.

## [Unreleased]

## [0.17.1] - 2027-01-02

### Changed

- **Bosco**: by default, asks only before what is dangerous. Reading, searching, writing a file, creating a task
  or a reminder go through, in conversations and in tasks. A deletion, a service restarted, a forced
  git push, data sent out and the other categories ask one question, and « Toujours autoriser » lets
  the whole category through for every persona; Administration › Droits lists and removes it. In a
  task, what would be asked is refused and the task says what and why. A few catastrophes, such as
  erasing `/` or formatting a disk, are never run. A written deny still wins. `nav` changes in one point: `dd` of a secret file asks there too.
- **Bosco**: two kinds of question. A confirmation comes back every time, with no « Toujours
  autoriser » and no model to answer it: a command naming a secret, a file that cannot be checked,
  a written « ask » rule, a call repeated or maybe already made. A danger may be approved by the
  decision model, when one is set and your message asks for the action.
- **Bosco**: the question, on the page and on Telegram, says in French what is at risk and what
  « Toujours » would allow, with or without a decision model.
- **Bosco**: a command that writes into its own folders (settings, persona definitions, data) is
  asked, unless the decision model finds you asked for it, and refused to a task; reading them asks
  nothing.
- **Bosco**: a task's result names the file it was refused to write, and no longer offers to run by
  hand what is never run.
- **Bosco**: work handed to an outside agent starts without a question unless a rule asks for it.
- **Bosco**: a workflow's step and a kept answer read without an « allow » rule, as a conversation
  does: a file in or outside the persona's folder, a tool its server declares read-only, the public
  sites written in the workflow and, for a kept answer, the page it was drawn from. Credentials and
  written « ask » or « deny » rules still stop them. An address a step computes from data, and one of
  your network, still need a rule.

## [0.17.0] - 2026-12-31

### Changed

- **VS Code**: the side panel now shows nav web's chat screen, with the open conversations as tabs
  that come back after an update; the strip says when a conversation other than the one on screen
  waits for you. Gone with the old screen: the header tooltip with the lower layers'
  models (they are in Settings), the summary line folding a turn's actions, the judges' detail on an
  authorisation card, the subagent strip and its Stop / Continue menu, a subagent in its own editor
  tab, « Delete » on a right click in the session list, a reminder when an image is dragged from the
  explorer, the limit of twelve tabs with its « » N » menu, and the arrow, Home and End keys between
  tabs: the strip scrolls, and Tab moves from one to the next.
- **nav web**: each conversation of the list shows its agent and model, and the number of messages of
  the open one shows beside its title.
- **nav web and VS Code**: a refused command keeps its text in the composer with the reason. `/agent`,
  `/model`, `/variant` and `/help` work before the first message, `/variant` alone offers the variants
  in a list, and a message can be written while `/compact` runs. In VS Code, `/bypass on` creates the
  conversation, sending past a waiting authorisation asks first, and the `/` list completes a command
  without running it.
- **nav web and VS Code**: a turn out of steps or held by the guard has « Continue » and « Stop »; an
  authorisation answered elsewhere closes its card; the context gauge is read again after a
  reconnection and its hover gives the detail.
- **nav web and VS Code**: the agent chip and `/agent` open a menu of the agents, with search and
  descriptions. Models and agents can be starred (Ctrl+Alt+F) and come first; VS Code keeps the stars
  it had.
- **nav, VS Code**: the strip lists the conversation's secrets and revokes them; a subagent opens over
  its conversation with its whole transcript, and stopping or continuing it is confirmed.
- **nav, VS Code**: a path written in a conversation opens the file at its line. A turn shows how long
  it took, a `diff` block is coloured, a `mermaid` block is named, and code blocks have « Copy »; nav
  web has the same three last ones. `withnav.chat.fontSize`, the palette commands on a closed panel,
  and large images beside the chat work with the new screen.
- **Bosco**: a scheduled task now uses the `bash` and `fetch` its persona is granted, judged like a
  task of the board. Its title and goal are also what the « Décision » model now reads as your
  request: a send by a tool of an MCP server, which needed a rule such as « Toujours autoriser », can
  now leave without one when that model finds you asked for it. Both hold for tasks you scheduled
  before. Check the goals of your scheduled tasks and the rights of the personas they run.

### Removed

- Bosco: HTTP sources (a public address read on a schedule) are gone, with `source_propose`, « Sources
  HTTP » in Workflows and `/api/v1/sources`. A home of 0.16.1 is read as it is: a persona that still
  lists `source_propose` starts without it; no source is read any more; a workflow that waited for one
  stays readable and never starts again, a run it had already admitted still finishes; a source still
  waiting for your answer can only be refused. Bosco's role changes: his page
  in Personas offers you the new one.
- Bosco: « quand je termine cette tâche » is no longer a workflow start. A workflow that had it stays
  readable and never starts again; a run it had already admitted still finishes. A task's « Attend »
  fields, and the workflows that look tasks up by them, do not change. The data of 0.16.1 is read as it is.
- Bosco: `BOSCO_TOKEN` and the `host-token` credential are gone: `serve` starts without them, and no
  script reads the API with a token any more, its health included (`GET /api/v1/health` stays public,
  and `bosco health` reads the home). Delete the line from your `env` file when you like: it is ignored.
  A unit written by `install-service` that loads a `host-token` credential is not replaced by `--force`
  until you move it aside. On NixOS, remove `services.bosco.credentials.host-token` if you set it.

### Fixed

- nav web, VS Code and Bosco: on a narrow screen, the `/` list no longer writes a command's
  description over its name.
- nav web and VS Code: « Bypass off: the session was reopened » is said only when the bypass was on,
  no longer at each reload.
- **nav, VS Code**: after an update, the server of the previous version is replaced when the window
  starts, unless a turn runs or waits for an authorisation there: it then says how to stop it.
- **nav**: `nav serve stop` refuses while a turn waits for an authorisation, which stopping would
  lose.
- **Bosco**: a tool call that may have acted and whose answer was lost (a delay, a cut connection, an
  error) is no longer made again without you. The persona reads that it may have been done; if it makes
  the same call again in that conversation, Bosco asks you, even under « Toujours autoriser ». A call a helper
  (Vigie, Lux) made there counts too. This does not cover a call stopped by « Arrêter », nor, once
  Bosco has restarted, one whose failure had been recorded: asked again, it leaves without a question.
  A call its server refuses for an expired or missing token (HTTP 401/403) ran nothing and counts as
  not sent.
- **Bosco**: a persona's task stopped after it may have sent or changed something outside no longer
  starts again by itself once reopened. Like a failed task, it offers « Relancer », which asks for your
  confirmation, and no « Rouvrir ». Automatic tasks never start such a task, even after a second
  stop or a blocked relaunch, or once you took it over and gave it back to a persona: you launch it, warned.
- nav and Bosco: a turn whose conversation could not be saved says so instead of passing for kept,
  in `nav run` and on Telegram too.
- nav and Bosco: a `deny` or `ask` rule written for an agent or a persona now binds the subagents it
  starts too.
- **Bosco**: an answer sent on Telegram no longer asks for a preview of its links, which made
  Telegram open them.
- **Bosco**: a persona granted `task` can start the helpers Vigie and Lux, in your own
  conversations; it failed with « unknown agent ».
- **Bosco**: stopped in the middle of a call that may act (a power cut, a crash), Bosco no longer lets
  the same call leave again without you once your conversation is resumed: it asks, even under
  « Toujours autoriser ». The persona still does not remember the turn that was cut. A call that may
  act now leaves only once it is written down.
- **Bosco**: a « Décision » model added or removed now reaches the tasks run without you at once, as
  the page says, not at the next restart.
- **Bosco**: a question of a helper (Vigie, Lux) now reaches Telegram, where it can be answered; the
  helper waited for it unseen.
- **Bosco**: a workflow's read that got no answer no longer says in « Exécutions » that the server
  rejected it: it says that no answer came.
  An app's call that got no answer says so too.
- nav web and Bosco: the permission card of a `write` or an `edit` shows the whole text to be written
  or replaced instead of cutting it after 40 lines, and says when an edit replaces every occurrence.
- nav web and VS Code: a send takes out only what it sent, so what you write or attach meanwhile stays.
  A refused image is named, an empty one is refused before the upload, a file that is not an image says
  so, and the editor's context appears as a short label instead of its raw block.

## [0.16.1] - 2026-12-30

**Bosco 0.16.1 does not read the data of 0.16.0.** It refuses to start on it, leaves it untouched, and
converts nothing: Bosco has no migration before 1.0.0. A backup made by 0.16.0 is refused too. Bosco starts
again from an empty home, to be set up again. **nav is not concerned**: it keeps its conversations and its
settings.

### Before updating Bosco

1. Note what you want to keep. Conversations, tasks, reminders, workflows and apps stay in the old home,
   which only 0.16.0 can read.
2. Do not use « Mises à jour » in 0.16.0: 0.16.1 would not start on the old data, and 0.16.0 would come back.
3. Set the old home aside without deleting it, and start 0.16.1 in an empty one: the commands are in the
   guide, [with systemd](https://withnav.dev/docs/bosco/en/backup-update.html#from-0160-to-0161) or
   [on NixOS](https://withnav.dev/docs/bosco/en/nixos.html#update). The vault's key, the service and its token
   are outside the home and stay. On NixOS, the backup written by itself before the new version does not
   help here: 0.16.1 writes it, and neither version can restore it.
4. Pair each browser again.

Then set up again, from the page:

- the providers, their keys, the models and the roles;
- the named secrets;
- the time zone, the hour and the number of backups;
- the public address, the password and the identity provider;
- Telegram: its token, its places and the web address its messages link to;
- the MCP servers and the outside agents;
- the personas, with their model, rights and folder, and the « Toujours » and written rules;
- the workflows, sources, scheduled tasks, reminders and apps: ask Bosco to prepare them again.

To go back, stop Bosco and give the old home its name again, with 0.16.0 as the program.

### Removed

- Bosco: its memory. It no longer learns from finished conversations, and `memory_remember`, each persona's
  « Mémoire » and the memory settings are gone. nav's memory does not change.
- Bosco: the demonstration, with `bosco seed-demo` and the sample invoice.
- Bosco: the page no longer updates it. Administration › Mises à jour, the notice in the header, the
  daily check of GitHub and the `update-apply` command are gone: Bosco no longer downloads,
  replaces or rolls back itself. NixOS updates the module; elsewhere, unpack the release into
  `<home>/bin/<version>/`, point `<home>/bin/current` at it and restart the service. The installed
  version is at the foot of Administration, and `version` in the health facts now names it (`release`
  is gone). A service unit that starts a fixed program path instead of `bin/current` must be
  moved aside and written again with `bosco install-service`, giving its options.
- Bosco: `bosco app check` and `bosco app propose` are removed. Bosco writes and proposes apps
  itself (`app_write`, `app_propose`).
- Bosco: a waiting change of a workflow no longer offers « Prévisualiser sur les derniers
  événements », which stopped before the first tool, model or persona. Bosco's test cases run the
  whole workflow with simulated answers.
- Bosco: the webhook source is removed, with `bosco webhook provision`, `POST /api/v1/events` and
  the `webhook.wake@1` trigger. A workflow starts on a schedule, a date, a finished task, an HTTP source, a note or a
  call.
- Bosco: the « Relancer les cas » button of a proposed workflow is removed, with its route. The
  report of the cases Bosco ran stays on the proposal; ask Bosco to run them again.
- Bosco: the boxes of a workflow's graph can no longer be moved by hand (« Réinitialiser les
  positions » goes too): they are placed automatically.
- Bosco: the « À voir » list and the « Personne » and « Suggestion » filters of the tasks, which nothing
  could fill.
- Bosco: `models.json` and `config.json` written by hand are no longer imported: set up the models from
  Administration, which writes both files.
- Bosco: the import of the plain `config/secrets.json` by `bosco vault init`.

### Added

- Bosco: a persona can ask you for a secret (`request_secret`, held by Bosco by default): you type
  it on Bosco's page, it goes to the vault and the model learns its name only.
- Bosco: a permission or a choice has « Ignorer »: neither a yes nor a no, nothing runs and the conversation
  goes on.
- Bosco: one list of questions for workflows, apps, personas and outside agents, on Aujourd'hui.

### Changed

- Bosco: one word, one meaning, on screen, in the routes and in the tools. « Carte » is now a question, a
  proposal or a widget, « mission » a tâche programmée, « rendez-vous » a déclencheur, « canal » Telegram,
  and the Coordinator is Bosco. The tools `persona_draft`, `mission_draft`, `settings_draft`,
  `acp_agent_draft` and `mcp_draft` are now `persona_propose`, `scheduled_task_propose`,
  `settings_propose`, `acp_agent_propose` and `mcp_propose`; an app declares `[triggers.<name>]`. A persona
  definition or an app that uses an old name is refused. Bosco's own routes demand the header
  `X-Bosco-Request`.
- Bosco: a persona, a scheduled task, a settings change, an outside agent or an MCP server the
  Coordinator prepared on a card is now a proposal, kept by Bosco. You accept, correct or refuse it under
  the message that prepared it or in Aujourd'hui, after a restart and from another device too; it is
  applied once. The token of a proposed server goes to the
  vault as soon as you type it, and is erased if you refuse the proposal.
- Bosco: a workflow or a source to accept is a proposal, under the message that prepared it, in
  Aujourd'hui and under the versions of a workflow. It does not expire: one that can no longer be
  accepted says why.
- Bosco: a nightly backup is due when none succeeded since the chosen hour last passed, so a night
  missed while the machine was off can give two backups that day. A failed one is tried again every
  hour, and the free space is no longer measured first. A restore refuses a backup with bytes missing;
  file checksums are no longer kept or checked.
- Bosco: installing, updating, removing an app and going back to an earlier version are proposals too,
  accepted on the web page only; Telegram announces each once, with a link. They do not expire. The data
  of an app in service can no longer be swapped for data set aside: it is taken back when the app is
  installed again, or the app starts from zero.
- Bosco: deleting a persona no longer leaves a report to read or a persona « à garder »: what stays
  is listed before the confirmation, and a deletion cut short is finished by the next start.
- Bosco: nothing is refused ahead of time when the disk is nearly full, attached files included,
  and no sentence names a full disk. It shows as the error of the write that met it.
- Bosco: the purge of finished runs follows the machine's date and no longer suspends itself or asks
  to confirm it.
- Bosco: a written « ask » or « deny » rule now also stops a workflow's persona step and an app in
  service. A persona step's command that names a credential is refused.
- Bosco: in a scheduled task, a call that would need your agreement no longer stops the turn: it is
  refused to the persona, which goes on. A scheduled task still has no `bash` nor `fetch`. A task
  does not send again a call that may have acted and whose answer never came.
- Bosco: a read cut before its answer (a web page, or an MCP tool its server declares as only
  reading) is made again by itself, three times at most, in a workflow, a task or a conversation;
  then it says that no answer came. It no longer stops a workflow with an incident. A call that may
  have acted is still never sent again by itself.
- Bosco no longer checks who owns the vault key or a service credential: their mode says who
  reads them.
- Bosco: Administration › Serveurs MCP edits a server's headers and variables as they are, with the
  references they name, instead of adding and ticking off. Your own servers may set any variable,
  `PATH` included; an agent a model proposes still may not.
- Bosco asks no permission for what stays with it: reading its own data, drawing an answer and
  proposing. A new home with no decision model asks you one thing for a new persona: the proposal.
  A written rule still asks or denies.
- Bosco: a call that could only fail is refused before asking you. A permission says in French
  what the call will do, the exact call below. A secret a conversation asks for is told in French
  on Aujourd'hui and shows beside the conversation, as does an open question.
- Bosco: pausing or resuming a workflow is one press. The page says beforehand what it does, without
  a confirmation window or an acknowledgement; pressing twice does nothing more. A pause is no
  longer refused for a long backlog or an older version still running, and a resume is accepted
  while the persona is paused (nothing starts before the persona resumes).
- Bosco, Telegram: a permission button answers after a restart too; a message written while a
  request waits is delivered and sets the request aside, instead of being refused; a persona's
  question shows with its options, and your next message answers it.
- Bosco, Telegram: the chat follows the conversation. The rest of a turn arrives whether you
  answered on the page, the automatic review allowed the call or the work took long, and after a
  restart too. Telegram only says what calls for you: questions, permissions still open,
  displays and the last text of the turn; comments made while the persona works stay on the
  page, and a call the automatic review allows does not ring. A question settled elsewhere loses its
  buttons. A message written while a turn runs is no longer refused: it waits its turn.
- Bosco: the web interface's address that Telegram messages link to is now set in « Configurer
  Telegram » and saved with the channel; « Lien dans Telegram » is gone.
- Bosco: `install-service --force` no longer overwrites a line changed or added by hand: it shows
  those lines and leaves the unit as it is.

### Fixed

- Bosco: when the connection drops or a gateway fails after a click, the page no longer says that it
  failed: it may already be done, and says so. A message whose reply is lost stays typed and says it
  may have left, before it is sent a second time. A refusal from Bosco keeps its words.
- Bosco: the apps in service are tried again after another version is installed. Bosco compared a
  number that never changed from one release to the next, so they never were.
- Bosco: a workflow step could never read a web page, as it waited for a rule nothing writes.
  Accepting the workflow now lets it read the public sites its `url` writes in plain, shown among
  its rights; `+` joins two texts, so a path or a query can come from data.
- nav and Bosco: a long conversation can be compacted even when one round of tool results is
  larger than a summary chunk, the estimate counts what is really sent, and a subagent's report no
  longer reads as your own message in the summary.
- nav: reloading flows applies the global ones in every open project; a flow run that left the rule
  in force says « not applied » and is no longer counted in « Fallbacks applied »; and an Instinct
  provider answering 408 or 429 is treated as not answering instead of as a configuration error.
- Bosco: a failed task of a persona starts again only through « Relancer », now on the board too,
  which warns when the first attempt may already have acted; a display the model wrote wrongly no
  longer closes the conversation; a persona's turn that ends without a word is a failure, also for
  Bosco and for a scheduled task; a finished task no longer says why it was blocked; a program
  ending in `None` is no longer reported as crashed; a workflow's graph names its `call` and
  `schedule` steps; the proposal of a workflow test no longer offers « Toujours autoriser »; and an
  outside agent you turned off is no longer offered to its persona.
- Bosco: after a restore, a script in a persona's folder can still be run, and what you allowed
  « Toujours » still holds when the home is restored into another folder.
- Bosco, Telegram: fewer messages are lost to a network cut, a question Telegram refuses is no longer
  sent again and again, and the failures of a workflow you retired or paused are no longer recalled
  every six hours; a task that ends long after it was created is announced even when fifty newer
  ones ended before it; a question that expired or was withdrawn says so when you press it; and
  the channel no longer rewrites its state file every few seconds when nothing happened.
- Bosco, apps: the page says why « Lancer maintenant » did not run, a refused button keeps the
  file you dropped, a draft survives a stop while it is saved, and proposals and
  Bosco write hours in your time zone.
- nav and Bosco: a file changed by `write` or `edit` keeps its permissions, so a script stays
  executable and a new file follows the umask; deleting a conversation removes a subagent being
  created; a host without the `skill` tool lists no skills; a subagent's watchdog survives a
  failed read of the history database; after a restart an invalid `request_secret` is no longer
  restored as an empty question; and a permission question answered by bypass no longer stays
  pending in the history.
- nav and Bosco: a command that leaves a program running, or that exceeds its time limit, gives the
  agent what it had written, and the program it left goes on writing (on Windows it still ends with
  the command); a search in a large project no longer waits for a second walk of the tree; a
  conversation opened with an image is named after the next message, and one opened with a server's
  prompt after its command, not the server's text.
- nav and Bosco: stopping a command no longer always takes five seconds, only the time the command
  needs to end; the command of a Bosco workflow step that exceeds its time limit is killed instead of
  going on after the step has failed; and a model you add at your provider is found within a minute,
  not the next day.
- nav: `nav doctor` reads the provider's model list when only a model's image support is left to it,
  and no longer reports `skills` in `config.json` and `images` in `models.json` as unknown keys.
- nav, VS Code: the conversation tabs come back when nav's server restarts, and are no longer
  forgotten when the window closes before the server answers; a conversation stopped from another
  client resumes with your next message instead of refusing it; your favorite models and agents show
  their star again when VS Code reopens, and a click no longer removes one that looked empty; opening
  a tab no longer makes the answered questions of the others clickable; and a read-only archive opens
  as one instead of an error.
- nav: the goal check calls a criterion contradicted only on a quoted command or file change, and
  takes no status for a criterion it did not send; with several folders open, the remark model reads
  a file of any of them; `nav acp` says when a permission answer or a cancel failed; in the terminal,
  an answer you typed stays in the field until the server takes it.
- Bosco: a workflow or a source scheduled with a step on a day, such as `0 8 */2 * *`, ran every
  day. It now runs on the days its schedule names, here the 1st, the 3rd, the 5th and so on.

## [0.16.0] - 2026-12-25

### After updating

- Bosco: a persona that already holds « Shell » or `fetch` can now use them with nobody there: in work
  the Coordinator hands it, in a task you start, and in an automatic task if they are on for it.
  A task you wrote counts as your request, so what it asks for may run without a card, a deletion
  included. To prevent it, untick the right or write a `deny` rule; turning off its automatic tasks
  stops only those.
  With no model set for « Décision » (Administration › Rôles), only your written rules let such a call
  run.
- Bosco: version 0.15.0 cannot open the database once 0.16.0 has started. Make a backup
  first: going back needs it, and what happened since is lost. The NixOS module makes one itself.
- Bosco: new permissions of the Coordinator are offered on Aujourd'hui. To let it entrust work to an
  outside agent, tick the agent in its sheet, then open a new conversation.

### Added

- Bosco: the Coordinator can entrust a work to a declared outside agent you tick in its sheet
  (Personas). It runs in the background as a board task, 30 minutes of work at most and one at a
  time per agent; the task shows the agent, the answer, the tools used and the mode, and you can
  stop it. Bosco never starts it again: after a restart the result is unknown. When the agent
  asks a permission, you answer on the task's page or in your private Telegram chat, « Autoriser
  une fois » or « Refuser » (Telegram may offer only « Refuser », for a call it cannot show as
  it is); without an answer within a card's deadline it is refused, and the
  task keeps what was allowed and refused.
- Bosco: declare an outside agent that speaks the Agent Client Protocol (for example `nav acp`, here
  or through `ssh`) in Administration › Agents extérieurs, try it, edit it, pause it or remove it,
  or ask the Coordinator to prepare its sheet. On an existing home,
  the Coordinator gets the new permission from the update offered on Aujourd'hui.
- Bosco: a persona holding the shell or `fetch` now uses them on its own in a delegated turn and in a
  task, judged like a command in nav. A refused call says why, so the persona tries another way; the
  task keeps what ran and what was refused. Without a « Décision » model only your written rules let
  them run.
- `nav acp`: nav as an Agent Client Protocol (version 1) agent for Zed and other ACP clients, over
  stdin and stdout, or over SSH. Conversations stay in the WithNav server, so a cut connection does
  not stop the work.
- Bosco: an extension may bring its own HTML page for a view of the bar, for sliders, filters and
  layouts Bosco's displays do not have. The page only reads: it receives the view's data, the theme
  and the language, and can ask for nothing. Bosco's display stays the fallback, and is what shows
  on Aujourd'hui and in the chat. The approval card shows the HTML and says that the page receives
  the view's data and what is typed in it, and could send them elsewhere.
- Bosco: a persona with the shell learns to work on another machine through `ssh`: look before changing,
  never run a command again blindly after a cut, leave keys to you. The NixOS module provides `ssh`,
  and the guide says how to open a machine to it.
- Bosco, Telegram: a photo or an image sent as a file, with its caption, reaches the persona as on the
  page; an album is one message. Voice, video, other files, stickers, locations and forwarded content
  are answered with one line instead of being ignored.
- Bosco, Telegram: a permission a persona needs is answered by buttons (allow once, refuse, always
  where the page offers it), with the call shown whole; the turn then resumes there.

### Changed

- nav and Bosco: the permission judgement is less cautious with what you asked for. A command that does
  what your request names runs even if its effect is final, such as deleting the photos you said to
  delete. A vague request (« tidy my downloads », « back up my notes ») can now let more through, a
  deletion or a copy to another machine included: write a `deny` rule for what must never run. A copy of
  the built-in flow keeps the old question.

## [0.15.0] - 2026-12-24

### Added

- Bosco: each persona's page says which models read what it reads, and when. « N'utiliser que ce
  modèle », off by default, keeps its conversations, tasks and workflow steps to its own model:
  background work uses it or is not run, no other model replaces it, a workflow handing its data
  elsewhere is refused, and another model for a conversation asks first.
- Bosco: after an update, Aujourd’hui and Personas say in words what a built-in persona can now do
  and give those permissions in one press, to choose from, or not at all. A permission you removed
  is not proposed again. A new version of a role is shown for comparison and never applied alone.
- Bosco: ask the Coordinator to connect an MCP server. It prepares a sheet with a password field for
  the token, which goes to the secrets vault and never into the conversation or to the model.
  « Tester » says what is wrong, then lists the tools to tick; « Enregistrer » saves the secret, the
  server and the permissions together, or nothing. HTTP servers only, no OAuth.
- Bosco: Administration › Serveurs MCP has the same token field, and names the secret itself.
- Bosco: with the chat kept beside, the Conversation page holds two conversations at once, the
  page's on the left and the one beside on the right, never the same one twice. Where both would not
  stay readable, one is shown and a button leads to the other.

### Fixed

- Bosco: keeping an answer whose conversation could not be read says to try again, not that the
  answer is gone.
- Bosco: when what you ask needs your context, the persona the Coordinator drafts gets the memory
  tools the Coordinator holds.
- Bosco: a long model name is shortened instead of pushing « Envoyer » to a second line.

## [0.14.0] - 2026-12-24

### Added

- Bosco: what you change in the page is in effect without a restart, in the conversations already
  open too, from their next message: an MCP server added, changed, switched off or removed, a secret
  it names, a persona's rights, folder, role and model, a persona created, brought back or deleted,
  Réglages, « Conversations » and the Telegram channel. A
  turn under way ends with what it had; a permission you remove is refused at once. The conversation
  says in one line which tools changed. A server that does not answer keeps its former connection.
- Deleting a secret something still names, or changing from the Telegram screen a token something
  else names, asks first, saying what, or what could not be read to know it. A server whose secret is missing
  is out of service alone, with its reason, and no longer keeps Bosco from starting. A refused new
  secret or Telegram token leaves the former connection running and says so.
- The model and the conversation are told each change of tools once, changed inputs included. The
  page names tools and « Toujours autoriser » in French.
- Bosco: « Redémarrer Bosco » for what still needs it (public address, trusted proxies): it says which turns are under way, waits or restarts anyway, and the page comes back.
- Bosco: reading its own personas, models, MCP servers and missions no longer asks for a
  permission. A written `deny` still refuses it.
- Bosco: a persona's step in a workflow can use the MCP tools you granted it, listed one by one (a web
  search, your memory), for up to 40 turns and 30 minutes.
- Bosco: a persona's workflow step that lists `fetch` reads any public web page once you approve its card,
  without a rule for each site.
- Bosco: a long workflow step no longer delays your other workflows, and a restart resumes interrupted
  runs at once.
- Bosco: « Lancer maintenant » starts a scheduled workflow before its hour, from its page or by asking the
  Coordinator.
- Bosco: a persona's research is no longer lost when words come before its answer or a field is missing: it is
  read or asked again, and the run says what did not fit.
- Bosco: the Coordinator can prepare a persona draft out of the box.
- Bosco: a workflow can read and write in one of your extensions, by the actions the extension opens to
  workflows, so that a persona can research on a schedule and an application keep and show the result. The
  two cards say who reads and writes what; when a new version no longer fits, the workflow says so and does
  not run blindly.
- Bosco: an extension may send a request of its own from a button, to an address its card names
  (`[reach] act`). The same question shows the method, the whole address, the content and which secret
  goes; one request per press, never sent again, no redirection followed.
- Bosco: an extension can write to you when one of its rendez-vous runs, on Aujourd’hui and on Telegram. The
  approval card says so. Quiet hours and the hourly limit apply, at most 2 an hour per extension, and you can
  silence one from its page or from the message.
- Bosco: a button of an extension that acts outside now shows exactly what it is about to send and waits for
  « Envoyer ». « Ne plus demander », off by default, lets that button send without asking until the extension
  or the tool changes; Administration › Droits lists these and takes them back.
- Bosco: a workflow can show a list it found (20 items at most) and let you take one of them, or « Aucun », in the
  page or on Telegram. The workflow goes on with the item as you saw it. An empty list asks nothing.
- Bosco: ask the Coordinator to change a setting (quiet hours, notifications, automatic tasks, morning
  digest, time zone, conversations, retention, backups, memory). It prepares a sheet that shows before
  and after; nothing changes until you press « Enregistrer ». On a home installed earlier, tick
  « Réglages de Bosco » in the Coordinator's permissions.
- Bosco: the data an extension left aside is listed in Administration, « Données de côté », to download, erase, or
  bring back by a card that says what it replaces; the present data is then set aside. The Coordinator can list it
  and prepare that card.

### Fixed

- Bosco: an extension's button that acts outside could act twice when Bosco stopped in the middle of a press.
  One press now sends at most one request, written down before it leaves; an unknown outcome is said as such
  and never sent again.
- Bosco: a removed extension can be installed again from a version Bosco still holds.
- Bosco: in a new installation, the description and role of the four built-in personas are in French.
  Definitions already saved are not changed.
- Bosco: a Nix build says its real version with `bosco --version` and on the Updates page, which says that
  NixOS updates it. It still never updates itself.
- Bosco: a kept answer recomputed from Bosco's own reads names their fields in French.

## [0.13.1] - 2026-12-24

### Fixed

- `nav` and Bosco: the model list of a server is read up to 16 MB instead of 2. A router with 2,678 models
  answered 981 bytes too many, and the first run of Bosco then said that its address was wrong. A list
  that is still too large is now said as such.

## [0.13.0] - 2026-12-24

### Added

- Bosco: a display, information as data in five blocks (text, list, table, chart, drawing), drawn the same
  way everywhere, on a phone as on a computer, in the four palettes, and written as text for Telegram.
  An item of a list may link to a web page, shown by its site. The questions of a workflow are laid out
  with it.
- Bosco, page: the chat beside a screen is as wide as wanted: its edge is dragged, or moved with the arrow
  keys; a double-click gives the usual width back. A button hides or shows the personas and the
  conversations, apart beside a screen and in full. This browser keeps both.
- Bosco, Aujourd'hui: on a wide screen the cards stand in two or three columns, by the room there is, sometimes
  fewer beside the chat; on a narrow one they stay one list. The first ones to answer make the top of the
  columns, and a card keeps its column as long as their number does not change.
- Bosco, extensions: the Coordinator writes a page, a card of Aujourd'hui or both from the owner's request,
  looks at his files and at the web, tries it, and puts it on one card: whether his data could leave, what
  he will see, a line whose exact amount he can check, what it may do in Bosco's own sentences, then the
  code. He answers on the page or on Telegram. Before that answer, a trial that holds his data reaches
  nothing new, and an MCP tool that is not declared read-only needs his word by name to be in a version:
  it is sent only when he presses one of its buttons, never by a trial, a view or a conversation.
  A change shows its differences and, table by table, what it removes, changes or adds in the data, with
  some of the removed rows; the approval is refused when the data changed so that this is no longer
  exact. The rows a program brings by itself are counted on the card, and a test that checks nothing is
  not counted as passed. Going back and removing are cards too; Bosco cannot bring back yet the data of a
  removed extension that was set aside. A touch
  on a figure opens its detail, a file is dropped on the page, a button asks for what it lacks. The data
  of each extension is a SQLite file of its own, in the backups and exported as SQLite or CSV. A broken
  extension is suspended and named. `bosco ext check` and `bosco ext propose` do the same from an editor.
  Not yet in an extension: sources it would watch, use by a workflow or another
  persona, sending to an address, personas and HTML pages.
- Bosco, extensions: rendez-vous. An extension may collect at an hour, each day, week or few hours in the
  owner's zone, have a model answer once in a closed form without any tool, and publish. The card says when,
  which model and at most how many calls a day; the Coordinator may run it in a trial, ten model calls a
  day at most. Nothing new and nothing waiting means no model call; hours missed while Bosco slept make one run; a failed model or a silent source is
  said. A malformed answer is asked for once more. A collection no model has answered for waits and is
  offered again at the next scheduled run; at most fourteen wait, then the oldest goes and the page says
  so; a stored answer is not asked for again after a stop. The extension's page shows last run, next run and trouble, with « Lancer maintenant », pause and resume.
- Bosco, page: a month alone (« 2026-11 ») reads « novembre 2026 ».
- Bosco: the Coordinator draws its answers in the conversation, by itself or when asked: charts, tables,
  lists, drawings. Bosco takes the figures itself from what was read for the request. The answer opens
  with its author and its model, and each block says whether its values were read by Bosco or given by
  the model, never both in one block. Words Bosco takes from outside are drawn as a quotation; a
  warning written by the model is named as the model's and does not look like one of Bosco's. Only
  Bosco's own reads, and the MCP tools whose server declares them read-only, can fill a figure. On
  Telegram the same answer is text. New group « Réponses dessinées » in Personas; a Coordinator whose definition file
  already exists is not granted it by itself: tick it once.
- Bosco: « Garde ça », under a drawn answer or said in the conversation, keeps it on Aujourd'hui or on a
  page of its own, in one of three ways: as it is, recomputed (the same reads, no model and none of its
  words but a unit such as €, said to be its own; the box says what disappears) or asked again (the same reads, then up to five calls to the
  model, every hour, day or week). Bosco proposes the one that fits and says why another is closed. A
  read is made again only under a rule that always allows it; an MCP tool also needs its server to
  declare it read-only, and is no longer called once that server or its declaration changed.
  « Actualiser » replaces the whole answer, or leaves it with its date and the reason. That date is the
  one of the figures, not of the day the answer was kept. One that can no longer be read is named and
  can be removed. A kept answer can be renamed, moved and removed.
- Bosco: `GET`, `POST`, `PATCH` and `DELETE /api/v1/displays`, and their `offer` and `refresh`. A mission
  that asks a kept answer again carries `display_id`.
- Bosco: your own pages have a bar of their own, apart from Bosco's screens: a column on the left that
  folds to its icons, or a second bar at the top, chosen with the theme button. On a phone, an « Apps »
  tab opens them as tiles. « Organiser » makes folders and puts them in your order, by drag or by
  buttons, and chooses each one's icon and colour. Bosco keeps this for all your devices and in its
  backups.
- Bosco, extensions: a page may show how many new things it has since you last opened it, and may
  propose an icon and a colour. « Modifier avec le Coordinateur » on its page starts a conversation
  about it, beside when there is room, full screen on a phone; nothing is sent before you write.
- Bosco: a new installation has the Coordinator only. Budget, Ops and Shopper are offered in Personas,
  one button each, and served from the next start. A home already used keeps the personas it has.
- Bosco, extensions: a file that is no text, such as a PDF, can be handed to an MCP tool that reads it.
  Bosco reads no format itself. The tool is read-only, granted to the Coordinator and listed under `files`
  in the extension's `[reach]`; the card says « Confie les fichiers que vous lui donnez à l’outil « … » du
  serveur … », and a trial hands a file over only once you allowed it. 10 MB at most.
- Bosco learns from a conversation once it is over: when you say it is fine, or after 20 minutes at
  rest, a model reads your messages again and keeps three lasting things about you at most, often
  none, each with your words. A discreet line under the conversation, « Bosco a retenu 2 choses »,
  opens them with « Oublier » and « Corriger »; nothing is asked and nothing is announced. Taken up
  again, a conversation has its new messages read. Only your messages are a source, never a tool's
  result; a text you paste is one of them, and only the model is asked to ignore it. Bosco refuses
  what looks like a password, a key, or a long card or account number; the model is asked to leave
  out health, amounts and what is only true today.
- Bosco, « Oublier »: erases the thing, your words and its earlier versions for good. Said again, it
  may be learned again, and an older backup still holds it. When a part of the text may still be on the
  disk, Bosco says so and goes on erasing it by itself.
- Bosco, « Ce que Bosco sait de vous » (from Personas): all of it on one page, with your words, the
  date, the conversation, whom it is for, « Ajouter », a switch to stop learning and one to stop using
  it, and what the readings cost. What you say while the learning is off is never read. « En panne »
  in Aujourd'hui says when conversations can no longer be read.
- Bosco, Administration › Rôles: the « Apprentissage » layer gives that reading a model of its own;
  without it, the persona's.

### Changed

- Bosco: the change cards and definitions of an HTTP source have the target kind `source`, no longer
  `extension`. A home is upgraded at its first start.
- Bosco, conversations: the questions about a call that repeats and about one that no rule covers are asked
  in French; the first also says what each answer does.
- Bosco: an approval card says what will happen, when it starts and what the workflow may do, in short
  sentences; the definition, or its differences, the rights as written and the version's digits are
  folded under « Le détail exact ». A modification recalls what the current version does. What the
  version adds or loses in rights, what waits and for what, what no answer does, how much a loop or a
  persona step may do, what may be billed or done again, and what the page cannot read stay in sight.
  The sentence says where a branch ends. The sentence of a workflow no longer shows an expression: «
  'Arroser les plantes' » reads « Arroser les plantes ». Cards carry `does`, `starts`, `base_sentence`
  and `retired`.
- Bosco: a workflow's question shows its data as text, named facts or a table instead of JSON, on the page
  and on Telegram, always marked as data of the run and drawn letter for letter: no bold, heading, link
  or picture of its own. Telegram draws it as a quotation, without link previews. The exact data is one
  click away on the page. The deadline reads « le 16 décembre 2026 à 11:00 ». A step card carries
  `display`.
- Bosco: the four built-in personas read their memory unless their definition says `memory: false`,
  and every persona whose memory is on also reads what is shared by all. Your own entries come first.
- Bosco: deleting a conversation keeps what was learned from it and erases your words and the link. A
  deletion cut short by a stop is finished at the next start.
- Bosco: removing a fact from a persona's memory erases it, where it used to stay in the history.
- Bosco: the environment and HTTP headers of an MCP server are now part of what a kept answer, and an
  extension, hold as approved, as written and never a secret's value. An answer kept from a server that
  declares some says once that the tool changed: ask your question again.
- `nav` and Bosco: the images, context window, input, output and message limits you change for a model in
  `models.json` or in Administration reach a conversation already open on it at its next turn, and a
  stopped one when it is resumed. Until now it kept those it was opened with. A smaller window compacts
  the conversation first, or refuses the turn. What the provider's model list reported when the
  conversation opened still stays.

### Fixed

- Bosco: « Actualiser » could leave the old answer on the page, although the new one was stored, when the
  reading ended while the page asked. « Lancer maintenant » of an extension had the same fault.
- Bosco, first run: the size of the context a proxy such as OmniRoute states fills the field, for you to
  confirm. The page said that the provider did not give it.
- Bosco: a picture sent in an open conversation after ticking « Images » for its model was replaced by a
  mention that only the model read. Bosco now sends it, with the pictures sent before, within the
  limits of one request.
- Bosco: when a picture cannot be shown to the model, the conversation says which one and why, under the
  answer.
- Bosco: a persona no longer ends an answer with a raw line `NEEDS_DECISION: …`, which nothing had read
  since the first prototype was removed. It says what it cannot do and what you can do yourself.

## [0.12.1] - 2026-12-23

### Added

- Bosco, Aujourd'hui: « En panne » lists the workflows whose last run met an outside service that does not
  answer, with the step and since when, and the HTTP sources that failed three checks in a row, with
  the reason. `GET /api/v1/outages` serves the same.
- Bosco, Telegram: an HTTP source that fails three checks in a row is told once, with its reason in
  words and since when. Its return is not announced.

### Changed

- Bosco: a service that does not answer a workflow's `fetch` (address not found, connection refused or
  cut, no answer in time, HTTP 429, 502, 503 or 504) no longer counts towards the three failures that
  stop a workflow, as an MCP server that is not connected already did not. Telegram names it
  « service extérieur indisponible ». A 401, a 404 or a 500 still counts.

### Fixed

- Bosco: an approval card names the other workflows its change affects: those that call the workflow, or
  start on the source's event. It said « aucun » without checking; it now says « non vérifié » when the
  list could not be read.

## [0.12.0] - 2026-12-23

### Added

- Bosco, Administration › Réglages › Adresse publique: the address browsers open through an HTTPS
  proxy and the proxies you trust are settings, read at the next start. The page asks for a
  confirmation before an address other than its own, and says how to come back. `serve` and
  `install-service` take `--public-origin` and a repeatable `--trusted-proxy`, which win over the
  page; `install-service --force` keeps those of the unit it replaces, and its `--listen` instead of
  going back to `127.0.0.1:8711`; `--from-settings` drops the two settings. The guide has a page for
  Caddy, Nginx and Traefik.
- Bosco: behind a trusted proxy, the request limit counts each browser at its own address,
  read from `X-Forwarded-For`. From anyone else this header is ignored, `Forwarded` always is, and no
  header ever signs anyone in.
- Bosco, Administration › Appareils: the address each browser was opened from and the last one it
  was seen at.
- Bosco, Administration › Connexion: you can turn on an e-mail and a password to sign in from a
  new browser without asking for a link. **Off by default**, and links work as before. Changing the
  password disconnects the other browsers; a forgotten one is replaced within ten minutes of opening a
  link printed by `bosco pair`. It is refused over plain HTTP at a public address, and a direct
  visit beside your HTTPS proxy gets the link only; the proxy must forward `Host` and, once declared as
  trusted, say `X-Forwarded-Proto: https`. Appareils says which browsers signed in with it, and health
  says only whether it is on (`password_sign_in`).
- Bosco, Administration › Connexion: you can sign in with your account at an OpenID Connect provider,
  such as Authelia. **Off by default**, with or without the password, and links work as before. The page
  shows the callback address to register and checks the provider's address; you then link one identity, the
  only one that gets in. The client's secret is in the vault (`oidc_client_secret`). A provider that is
  down holds up neither the start, the link nor the password. Health gives `oidc_sign_in` and, when the
  secret cannot be read, `oidc_problem`. The guide has the Authelia client to copy.
- Bosco: authentication can be turned off entirely. **Dangerous: whoever reaches the address then
  controls Bosco, its tools, its files and its secrets.** Only for a home behind something that
  already asks for a login, or on a private network of one person. Set
  `"authentication": "off-anyone-can-take-control"` in `config/bosco.json`, or pass
  `serve --dangerously-disable-authentication` for one run; the page cannot do it. Every start prints a
  warning, the page shows it on every screen and `bosco health` says it. Bosco then answers
  only under its own addresses, so that a website cannot reach it through your browser. Sessions, links
  and the password are kept for the day you turn it back on.
- Bosco on NixOS: the flake has a package `bosco` and a module, `services.bosco`, with the public address,
  the trusted proxies, the vault's key, the backups and the folders open to personas. `sudo bosco pair`
  gives the first link. A backup is written before a new version starts. The guide has a page.

### Changed

- First use of `nav` and the VS Code extension: an Instinct layer that is not configured raises no
  notice, and one that cannot run says why, once in each conversation, also when a subagent met it
  first; without a `models.json`, the error names the file to create and the quick start; VS Code
  says why the extension is off in an untrusted folder. The button is "Allow once" everywhere
  outside the terminal, the limit is named when a turn has used all its steps, the browser and VS
  Code show what the watchdog says, a rule's refusal reads "Denied by your rule", an MCP App closed
  while its question waits is recorded as cancelled (with an extension or a `nav` older than 0.12.0,
  as your refusal or not at all; the call never runs), and the byte counter appears once you type. The
  site draws no ligatures in commands and file names, and the guide gives the commands to install
  `nav` and to trust a folder.
- **The assistant is now called Bosco**, on its page, in Telegram, in the terminal and in its guide. The
  Coordinator keeps its name. Its technical names follow: the programs `bosco` and `bosco-n1-worker`, the
  archives `bosco-…`, the service `bosco.service`, the folders `~/.config/bosco`, `~/.local/share/bosco`
  and `~/.bosco`, the variables `BOSCO_*` and the file `config/bosco.json`. **A 0.11 installation is not
  carried over**: it sees no update, and nothing under an old name is read.
- Bosco: **a restored home keeps no signed-in browser and no pending link**. A browser
  disconnected since the backup was accepted again until now. Pair yours after a restore. `pair` makes
  no link until that home has finished its first start, which would cancel it.
- Bosco: a change refused because of the address of the page says which setting to correct, in
  the page and in the answer of the API. `serve` prints the public address and the trusted proxies,
  and warns when the first is set without the second.
- Bosco: `--public-origin` is checked at start: `https://` or `http://` and a host, without a
  path. Any other value never accepted a change.
- Bosco API: three `GET` routes that do more than read now need the header `X-Assistant-Request: 1`,
  as a change does: `/api/v1/admin/providers/{id}/models`, `/api/v1/admin/update` and
  `/api/v1/personas/{persona}/definition`. A script that reads them with the browser's cookie must send it.

### Fixed

- Bosco: Nginx with its default configuration held a conversation back until its end; the
  stream now tells it to pass each event on.
- Bosco: a systemd credential given to a system service that runs as its own user was refused, because
  systemd leaves the file to root and opens it with an access rule.
- Bosco: the log of a service or in a file no longer holds colour codes.
- Bosco, first start: when your provider does not say how much a model can read at once, the page asks
  for this size instead of letting the first message fail. A model without one is marked in
  Administration › Modèles, and the error of a conversation is in French and leads to the field. The
  size is now read from Mistral, Anthropic, vLLM and llama.cpp too; OpenAI, Gemini, Ollama and
  LM Studio state none, nor does LiteLLM for a model it does not know.
- Bosco and nav: a provider that names no key (`api_key_env` left out: Ollama, llama.cpp, LM Studio)
  works without one, and its requests carry no `Authorization` header. Until now its test and its
  conversations failed with « no key is available ». `OMNIROUTE_API_KEY` is read for the provider
  `omniroute` alone when it names no variable, and no longer sent to any other. **If a provider under
  another name relied on it, write `"api_key_env": "OMNIROUTE_API_KEY"` in its entry of `models.json`.**
- Bosco, first start: the page scrolls in a small window, as do the pages to sign in and to ask for a
  link. A failed test of a provider says why in French and leaves nothing saved.
- Bosco: the helper of an update says in its journal how it ended, with both versions and the reason.
- Bosco: a full disk is named, in the page and in the journal, instead of « internal » and
  « disk I/O error ». The service waits longer and longer between two failed starts, up to five
  minutes, instead of five seconds each time.
  The error of a cause that lasts is written once, then once an hour.
- Bosco, Administration: each screen has its address, so a reload comes back to it. After an update
  started from the menu, the page says the version you now use.
- Bosco: a reply cut because the service stopped or was killed keeps the text received, says that it was
  interrupted, and no longer leaves « Arrêter » on. nav keeps the text of a reply you interrupt too.

### Removed

- Bosco: `bosco health` no longer lists the built-in invoice and receipt decision flows nor their triggers, which nothing ran.

## [0.11.1] - 2026-12-22

### Fixed

- A tool call made by an MCP App now obeys your permission rules, as an agent's call of the same tool
  does: a `deny` rule stops it before it reaches the MCP server, unless yolo is on; an `allow` rule,
  bypass or yolo lets it run. Otherwise the browser client and the VS Code extension ask you, outside the app's frame,
  with the server, the tool and its arguments: once, for this tool while the app stays open, or
  reject. Until now these calls ran without any check. Each decision is in `nav permissions history`,
  marked `from an MCP App`. An app opened from a stopped conversation can call tools again once you
  resume it. An app opened from a web address is offered once or reject only. **Update `nav` as well as
  the extension**: with the universal package, or a `withnav.serverPath` that points to an older `nav`,
  the calls still run without any check. A client older than 0.11.1 can no longer call tools from an app.
- Browser client: an MCP App given as HTML can no longer leave its own document or embed a page from
  another address, so no other page can call tools in its place. A link in it shows a blocked frame;
  **Reload** brings the app back, and `ui/open-link` still opens your browser.
- `POST /v1/mcp/{server}/call` requires `session_id` and accepts `approval` (`once`, `while_open`,
  `refused`); it answers 409 `mcp_approval_required` when you must be asked.
- Assistant, workflows: a command run by an approved `agent` step holding `bash` is no longer given
  the assistant's environment, where its access token, provider keys and Telegram token can be. It gets
  what a command of a conversation gets: the path, home, temporary folder, locale and `XDG_*`. **A step whose
  command read another variable of the service no longer finds it.** `bash` is still not a sandbox: a
  command can read every file your account can read.
- The search program behind `grep` (`rg`) is no longer given the environment of nav or of the assistant.
- An environment variable whose value is not UTF-8 no longer stops a command, a search or the start of an MCP
  server; it is left out of what they inherit.
- Assistant, workflows: a run started by an HTTP source goes on as soon as you answer its question
  or the workflow it called ends, and after a restart. Until now it waited for the source to bring
  something again, and for ever once the source was stopped or failing. A run started by a schedule,
  a webhook or a finished task also resumes at once, from the page and from Telegram, instead of up
  to a minute later. **Runs of an HTTP source left waiting that way go on at the first start after
  the upgrade**; cancel beforehand those you no longer want.
- Assistant, workflows: the daily limit (`limits.runs_per_day`) now applies to a workflow started by
  an HTTP source. At its limit it misses the event, which is not replayed after midnight, and
  Telegram, when notifications are on, says so once a day as for the other triggers. The source's other workflows still run.

## [0.11.0] - 2026-12-22

### Changed

- Assistant, Conversation: the chat is French throughout: send and stop, the model picker, the slash
  commands, attachments, tool rows, permission and question cards and the skill list. nav keeps its
  English words.
- Assistant, Administration › Réglages: « Sur cette page » leads to each part, each with its own
  address (`#administration/reglages/telegram`). Parts go from everyday to rare, and the Telegram
  set-up steps are folded once the channel is configured.
- Assistant: a change that waits for a restart says so in one sentence, with how to restart. « Un
  persona » is masculine everywhere, and dates follow your time zone on every screen.
- Assistant: in `assistant health` and `/api/v1/health/detail`, `disabled_workflows` counts only the
  workflows stopped after three failures; those you retired are counted apart in
  `retired_workflows`.

### Added

- Assistant, Administration › Réglages › Sauvegardes: a backup is now written on its own every
  night, **on by default, also on an existing home**: 03:00 in your time zone, the 7 most recent
  kept, all adjustable without a restart. A night missed while the machine was off is made after the
  next start, even if the machine is never on at that hour. Only automatic backups are ever deleted, once a new one is complete. The page shows the
  last success, the next one, the last failure and the space used; two failures in a row or three
  days without a success are told once on Telegram, and health gives `last_automatic_backup`. They
  are on the same disk as the assistant: copy the folder elsewhere. Before going back to an older
  release, put these settings back to their defaults, or it refuses `assistant.json`.
- Assistant: **a restored home sends nothing again**. Its first start stops the runs the backup held
  unfinished, skips the schedules, HTTP sources and missions that came due since, waits for your
  agreement before a persona takes its automatic tasks, ignores the Telegram messages waiting, and
  lists all of it in one incident. Until now a queued run was run again and could repeat an external
  call the original home had already made.
- Assistant, Administration › Appareils: add a browser or a phone from the page, with a single-use
  link of five minutes shown once and its QR code; see the paired browsers, with their last use; and
  disconnect one, or all the others with every pending link. Until now only `assistant pair` made a
  link. A disconnected browser's open conversation streams close too. Browsers already paired stay
  so, as « Appareil inconnu ».
- Assistant, Workflows: you can retire a workflow and bring it back from its page. Retired, it
  starts no new run from any trigger and no persona can call it; runs already admitted finish; its
  history, versions and settings stay. Events received meanwhile are not replayed (unlike a
  pause), and coming back catches up on nothing. Retired workflows are folded under « Retirés ».
- Assistant, Workflows: you can cancel one run from its page, even when its workflow is paused,
  retired or invalidated. A waiting run ends at once and its question is withdrawn; a running one
  ends after its current step, without undoing what a tool already did. It does not count as a
  failure, and the history says that you cancelled it.
- Assistant, workflows: a tool step can read with a native tool (`read`, `grep`, `glob`, `fetch`) as
  the workflow's persona. The right is granted to the approved version, files stay in the persona's
  folder, and what would ask the owner is refused. Tools that write or run commands are refused.
  The right is listed and withdrawn in Administration › Droits like an MCP tool's. `fetch` gives an
  HTML page as Markdown.
- Assistant, workflows: a workflow's `fetch`, in a tool step or an agent step, reads only addresses
  your written rules allow, each redirect included, and reaches a server of your network or machine
  only by a rule naming that exact host. The run names the missing rule. **An agent step already
  approved with `fetch` needs such a rule from now on.** Conversations are unchanged.
- Assistant, workflows: a tool step can keep an answer as text of a declared size, refusing or
  cutting a longer one, for later steps to read: MCP tools that answer with text only work now. The
  run page says when a text was cut.
- Assistant, schedules accept any IANA time zone (the data is bundled in the binary), and
  Administration › Réglages has one « Fuseau horaire » setting, applied at once: quiet hours, the
  morning summary, today and due dates, the daily run cap, the times written on Telegram and the
  zone of new schedules follow it. Approved schedules keep their own zone.
- Assistant, Conversation: images can be pasted, dropped, chosen or taken with a phone's camera,
  previewed and removed before sending, and seen again in the history. The page says so before
  sending when the conversation's model does not declare images, and leads to the model choice.
  A photo over 3.9 MB is reduced in the browser (2,048 px at most, the right way up, without its
  metadata) and the page gives both sizes; one the browser cannot read, HEIC for example, can be
  attached as a file.
- Assistant, Conversation: any other file can be attached, 20 MB at most. It is stored as it came in
  the persona's own folder, under `pieces-jointes/<date>/`, and the message names its path. The page
  says when the persona may not read files, and asks once per conversation before writing in a
  folder outside the assistant's own. It also says what the persona's granted tools can do with a
  file that is not plain text, how much its attached files take, and offers to delete a file stored
  for a message that did not go. The host receives two uploads at once and refuses them when the
  disk is nearly full.
- Assistant, Conversation: a search field over the conversations of every persona, titles and
  messages alike, without case or accents, which opens the conversation at the message found
  (`GET /api/v1/conversations/search`).
- Assistant, Personas: a persona can be created from the page (empty or copied from another one),
  given a displayed name, paused, resumed and deleted. The name is also shown in Work and
  Workflows. A paused persona starts nothing new and refuses messages; its workflow runs wait
  between two steps and go on at the resume. Deleting one, after typing its id, erases its
  conversations, memory, own folder and model assignment at the next start and gives its open tasks
  to you; a folder you chose is never erased, the page lists what was left in place, the
  Coordinator cannot be deleted, and a deleted built-in persona can be restored. A pending deletion
  brought by a restored backup erases nothing until you confirm it again.
- Assistant, Administration › Droits: the saved « Toujours » rules, the tools approved workflows
  may call and the personas allowed to execute them are listed and can be withdrawn, with a
  confirmation that says what will stop working. A withdrawal applies at the next call. A
  workflow's withdrawn right comes back only when you approve a card that names it: a new version
  or a rollback that needs it says when you withdrew it.
- Assistant, Administration › Réglages: the conversation settings of `config.json` (permission
  review, who writes summaries, chunk size) with their defaults (`/api/v1/admin/conversations`);
  the webhook source can be created, its token replaced and the source stopped from the page, the
  token shown once (`POST /api/v1/sources/webhook`); backups can be written beside the data,
  listed and deleted (`/api/v1/admin/backups`).
  No persona file tool may touch the page's backup folder. The administration now writes
  `config.json` under the same lock as its other writers, and a rolled-back save keeps the
  settings written meanwhile.
  A backup names what it leaves out (persona folders outside `persona_roots`, links) in its
  manifest, on the page and in the output of `backup` and `restore`; a temporary file that
  vanishes during the copy no longer fails it.
- Assistant, Administration: the MCP servers personas can be granted (`config/persona-mcp.json`) are
  managed from the page: HTTP servers and programs run on the host, their headers, variables and
  timeouts. A reference is never shown back. Adding, changing or enabling a program asks to confirm
  its exact command, and withdrawing a server names the personas and workflows that use it.
- Assistant, Administration: model variants, extra provider headers, the proxy flag and the
  advanced model fields can be edited from the page. One header can be changed without entering the
  others again (`keep_headers` on the catalogue write); a stored value is never shown.
  A catalogue write now refuses a header name stated twice in two cases.
- Assistant: the detail of finished runs is erased for good after 30 days: event contents, step
  data and results, tool and model answers. The run stays listed as erased, with its declared
  outputs; conversations, tasks and workflows are kept, and an old event is still recognised as a
  duplicate. **On by default, also on an existing home: the first start after the upgrade erases
  what is older than 30 days.** Administration › Réglages changes the duration (1 to 3650 days) or
  turns it off, shows the last purge, and asks before a shorter duration erases runs at once.
  A machine whose date jumps erases nothing until the date is stable for a day or confirmed on the
  page. An older release refuses the upgraded database: going back means restoring the copy the
  upgrade makes of it.
- Assistant, Administration › Rôles: a model can be declared as a decision model and assigned
  without leaving the page; « Tester » asks a saved decision model a fixed question and shows the
  response time or why it failed (`POST /api/v1/admin/models/{alias}/decision-test`); the page says
  when the built-in workflow decision model is not available, and lists the approved workflows on
  each decision model with the replacement dialog.
- Assistant, Administration › Réglages: the whole Telegram setup from the page: bot token (kept in
  the secrets vault), owner, private chat and forum topics, a connection test that sends no
  message, detection of who wrote to the bot while the channel is stopped, and turning the channel
  off (`"enabled": false` in `config/telegram.json`; an older release does not start with it)
  (`/api/v1/admin/telegram`). A restart applies the changes. `assistant health` also says whether
  the channel is enabled and running.

### Removed

- Assistant: the opt-in internal mail poller, its filter and its quarantine
  (`config/mail-intake.json`, `/api/v1/mail/*`). Mail goes through ordinary workflows and the MCP
  servers granted to personas. The file is ignored with a warning, and the mail records already in
  `engine.db` are left untouched.

### Fixed

- Assistant: conversations restored into another folder are listed again. They were in the copy, but
  attached to the old folder.
- Chat on a phone: the model picker no longer opens the keyboard by itself, uses the height available,
  has a close button, and keeps its results visible while you search.
- Assistant on a phone: while the keyboard is open, the page's header and tabs step aside and the
  message's controls hold on one row, so the conversation stays readable. Closing the model picker no
  longer opens the keyboard.
- Assistant, workflows: a task an update gives a result read outside the workflow is marked as
  outside text too. Bringing a workflow back is refused, with its name, while one it calls is not in
  service. Removing a `fetch` rule names the workflows whose agent step needs it.
- Assistant: the page said that tasks over the automatic limits stop and ask you, and that an
  activated schedule cannot be stopped. They wait for a free place, and retiring stops it.
- Assistant, workflows: a task whose title or data comes from a tool's answer, a called workflow or
  a step computed from one is marked as outside text, as one made from the event already was.
- Nix: the flake evaluates again (the version moved to the workspace) and its overlay builds with
  this flake's own nixpkgs, so it works on NixOS 26.05, whose Rust 1.95 is too old. A nixpkgs with an
  older Rust than WithNav needs is refused with a message that says so.
- Assistant, Administration: a discovered model's API type can be set where it is selected. Every
  discovered model was declared as a chat model, so a SystemOne model never appeared among the
  choices of the decision layer, and the Roles screen did not say why. It now does, with a link.
- Assistant, Administration: a declared model its provider answers for but never lists is no longer
  shown as gone. Folded sections now look like something to open.
- Assistant: moving a connection to another address now asks for confirmation when a stored header
  would follow it, not only when a key would.
- Assistant: a connection removed and added again under the same identifier no longer gets its old
  headers back.

## [0.10.1] - 2026-12-21

Dependency updates only: nav, the assistant and the extension behave as before.

### Changed

- Rust dependencies: rmcp 3.12, htmd 0.8, evalexpr 14, nix 0.32, and minor and patch updates.
- Web page and VS Code extension dependencies: minor and patch updates.
- GitHub Actions used by the CI, documentation and release workflows: minor and patch updates.

## [0.10.0] - 2026-12-21

First release of **WithNav Assistant**, a self-hosted personal assistant built on nav's harness,
shipped next to nav as `assistant-0.10.0-<target>.tar.gz` (Linux x86_64 and aarch64, signed with
minisign). The entries below describe it; nav itself changes only through the shared crates.

### Added

- **WithNav Assistant**: one service (`assistant serve`) with a paired web app, Telegram
  notifications and personas (Coordinator, Budget, Ops, Shopper) built on nav's harness, each with
  its own files, tools, MCP servers, memory and conversations.
- Workflows the owner approves on a card and a durable engine runs: events, clocks and cron,
  decisions, Kanban tasks, owner questions, sandboxed transforms, calls between workflows,
  workflows as persona tools, bounded agent steps with granted tools, scheduled waits, and test
  cases run against a proposal before approval.
- Safety: rights per approved version, pause and daily caps, journaled effects never re-sent when
  their outcome is unknown, interrupted persona tasks classified with one incident, an encrypted
  vault for named secrets, systemd encrypted credentials.
- Administration: provider presets, model discovery by prefix with new and vanished models,
  capability sources, model replacement with a preview and undo, a guided first run.
- Signed self-updates from GitHub releases, installed by a detached helper with rollback.

### Changed

- nav's session harness now lives in its own crate, `crates/withnav-harness`, behind a host
  composition; nav behaves as before.

Detailed entries, as they landed in `develop`:

### Added

- Administration from the web app: a provider connection can be added, edited, disabled or removed
  with its own base URL (OmniRoute, OpenRouter, a local server), an optional fallback environment
  variable, extra headers and timeouts; its key is stored once in the home's private `auth.json` and
  never returned; a model id is opaque, so a proxy's slashed ids are ordinary; and every role —
  `default_agent`, `agents.<role>`, `layers.<layer>` including the typed decision model — is
  assigned only from the models the catalogue enables. The catalogue and the assignments are stored
  in `engine.db`, materialised into `config/models.json` and `config/config.json` after the
  runtime's own parser accepts them, and adopted from those files on a home's first start, so a
  hand-configured home keeps every customisation. A save names the revision it read: a moved
  revision writes nothing, a document that would break a role or a layer is refused with its
  diagnostic at the field, and a hand edit to either file is reported rather than silently kept.
  See ADR 0027.

- A workflow's versions can be read and an earlier one restored: `GET /api/v1/workflows/{id}/versions`
  lists every stored version (hash, base, active flag, sentence, state of the card that proposed
  it), and `POST /api/v1/workflows/{id}/rollback` proposes a stored version's content again as the
  next version. It goes through the same validation, diff card and approval as any modification,
  so nothing activates before the owner answers; the active version, or one with its exact
  content, is refused as already active. The workflow screen has a Versions tab with a "Revenir à
  cette version" button. See ADR 0026.

- An `ask` step pauses a run for one owner decision, answered once on a card: the step evaluates an
  N0 `context`, offers 1–4 options, and resumes into the chosen option's branch or `on_refused`
  (an explicit refusal and an expiry both take `on_refused`). A card is created per run, step and
  loop iteration and is the single source of its outcome, so of two answers only one applies; the
  run waits without a worker or allowance and is resumed when its card is answered or expires,
  including across a restart, without a second card. The card is answerable from the web app and,
  when Telegram is configured, from an inline keyboard (options + Refuser) in the owner's
  private chat or the forum's General topic; callbacks are owner-only, acknowledged, share the
  same binding/CAS across surfaces, trigger the run drain, and a stale click changes nothing.
  See ADR 0025.

- Existing workflows can be modified: proposing a definition with an existing id creates the
  next version based on its active version, the card shows a line diff from the active version
  and the MCP rights added or removed, and approval replaces the active version, persona, mode
  and subscriptions atomically while runs pinned to the old version finish on it. A moved base
  withdraws the card as stale, and the Coordinator's single-workflow read includes the active
  definition to edit. See ADR 0024.

- Task steps run on every trigger, not only event kinds with a payload schema: a literal task or a
  task built from earlier results can be created on a clock, schedule, webhook or owner-done
  trigger, while reading `event` without a schema stays refused. `find` and `create` expose the
  task's `revision`, `update` requires the revision it read (a task that moved since fails as
  `task_revision_changed`), and `create.assignee` accepts `owner` or a served `persona:<id>`
  literally. See ADR 0023.

- `assistant-n1-worker` runs one N1 transform in its own process against Monty 1.7.0: one JSON
  task on stdin, one JSON reply on stdout, with the clock and unseeded entropy configured away and
  each refusal proven by a test. Computation, memory and reply ceilings are enforced by
  `setrlimit`, Monty's allocator ceiling and a parent wall deadline that kills and reaps the child,
  so a loop, a crash or a flooded pipe never reaches the caller. The language is Monty's subset,
  not Python, and there is no OS namespace isolation; the crate's README and ADR 0021 state both
  limits plainly.

- The `transform` step runs a bounded N1 program in the supervised worker, one process per run:
  a `program` whose final expression is the result, `arguments` projecting selected data into the
  worker's `source` (dates and datetimes as ISO-8601 text), a closed `result` of primitive typed
  fields later steps read, and optional `limits`. The host reaches the worker through a
  `TransformRunner` port (`assistant` implements it with the worker's supervisor), a missing
  worker is refused at proposal, the result is checked strictly before any checkpoint, and every
  failure — a raised program, a breached limit, a crashed worker, an out-of-shape result — ends
  the run with a stable code visible on the run's path, never by an in-process fallback. See ADR
  0022.

### Changed

- The workspace's minimum Rust version is 1.98, up from 1.89: the N1 transform worker links
  Monty 1.7.0, whose parser declares that floor. Everything else keeps building on the stable
  channel the CI already uses.

- The assistant's Telegram channel serves a forum supergroup: each topic declared in
  `config/telegram.json` talks to its persona in a conversation of its own, the General topic to
  the Coordinator, and `/new` closes the conversation of the topic it is sent in. A topic naming a
  persona the host does not run is refused at start.
- Optional `notify` setting: the owner's private chat is told, one line per event and within an
  hourly bound, when a workflow run failed or timed out or an effect's outcome is unknown. Off by
  default; no message text or data in the lines.

### Changed

- The Telegram channel no longer waits for a turn to end before reading the next messages: a
  message whose conversation still runs or waits on a permission card is answered with why and
  what to do in the web app, and a `sendMessage` refused with 429 is retried after the wait the
  Bot API names, three attempts at most.
- Workflows can start on a recurring schedule: a `clock.cron@1` subscription with a five-field
  expression, a zone (`Europe/Paris` or `UTC`) and a catch-up policy (`once`, `all` up to 24
  occurrences, or `skip`). An occurrence is the event `cron:<workflow>:<version>:<UTC instant>`,
  so a restart does not replay it, and nothing new is stored: missed occurrences come from the
  last receipt. Changes of time never skip or repeat an occurrence. The workflow view shows the
  schedule in plain French, the zone, the next occurrence and the catch-up state.

## [0.9.0] - 2026-12-08

### Changed

- Watchdogs judge a stuck agent on counts WithNav computes from its own events: the same call
  repeated with the same result, failures nothing has answered, reads in a row, minutes since a file
  changed, a command passed or an error changed, and the exit status of the last calls. Two more
  questions, whether the failed attempts repeat one strategy and whether the later ones progress,
  must both point to a loop before a child is stopped; either alone asks the parent. A stop also
  needs the counts to show a loop (the same result at least twice, a failure unanswered, no
  progress since the previous check) and counts to exist: a model that says stuck without them is
  read as doubt. A call still running is shown as in flight, with how long it has run, and is not
  a failure. Counts that cannot be read are reported to the judge as unjudged, never as calm. Each
  check reads only the events stored since the previous one.
- The goal check flags a claim that reports a command run or a file written that the session
  never recorded: it shows as contradicted with that reason, only when the check saw every command
  of the session. A claim the record cannot settle stays unverified, and so does any claim about
  something the record never holds (a read, a fetched page, a subagent's result).
- The compaction judge's questions no longer embed a candidate tool output's text: the tool
  name, the head of its arguments and head/middle/tail windows of its output travel in the
  call's state under the candidate's key, and the questions are static text that refers to the
  candidate by key, so untrusted output can never ride inside an instruction. The batch the
  judge sees is recomputed around the state-bound split, so a request never exceeds its size
  bound. An output longer than the windows the judge read is never elided entirely any more:
  it keeps a head-and-tail excerpt of the windows the judge saw, and only an output the judge
  read whole is replaced by the elision marker. The two questions now ask whether the assistant
  will still need a value, path, name or error in the output, and whether removing the middle
  would lose exact evidence, each with its no-cases written out. The drop and middle-removal
  cuts moved off the decision model's no-information value of 0.5: a useful result is shortened
  to head and tail when its `full` score is below 0.45, and a result is elided when its `useful`
  score is below 0.4, so a score at the cut keeps the output. The excerpt kept of an unneeded
  output is sized to what the summary writer can take: widest first, it narrows until the range
  fits the source budget and every call-and-result exchange fits one chunk, so an excerpt never
  makes compaction fail and judged-needed outputs reach the summary whenever they fit the writer's
  budget; when the needed outputs alone exceed it, the size-based fallback elides as before.
- Compaction summaries keep the evidence Nav continues from: each verified change names the check
  that confirmed it and its observed result, unconfirmed claims are listed apart, failed attempts
  stay with what not to retry, and the open criteria and the next check close the summary. A
  summary no longer drops dead ends.
- Permission history keeps the newest 20 000 decisions instead of 1 000.
### Added

- Clients show the parallel review on the permission card: "Metacognition is reviewing…" with a
  **Hold for me** button (`h` in `nav tui`), "Allowed once by Metacognition" with its conclusion,
  basis and consequence, the conclusion above the buttons when it says wait, "Review cancelled:
  you answered first", and "Already started by Metacognition — it ran once" when an answer comes
  too late. Answers carry the request's `call_digest` and `turn_id`. `nav web` adds a waiting count,
  a dot in the sidebar and one browser notification per blocked turn, with a mute per session.
- Parallel permission review (`permissions.review: on`): when the built-in permission flow asks
  the Captain about a call, one tool-free Metacognition review reads the current request and the
  call beside the card, at most 16 KiB, 60 s, never retried. It can only allow the call once (a
  step the request necessarily implies) or wait; the first decisive answer wins. An allowed call
  reads the rules again before it runs, so a deny written meanwhile still stops it. "Hold for me"
  (`{"decision":"hold"}` on the answer route) stops the review and keeps the card; after the
  review's claim it, and any Captain answer, gets `409 permission_already_started`. Answers may
  name the request's `call_digest` and `turn_id` (another one is `409 permission_stale`). Never
  for a written deny, the floor, a credential, a protected check, a loop, a custom flow's ask, a
  failure fallback, a skill, a subagent's call or a cut request. Under `shadow`, the
  review only writes `permission-reviews.jsonl` beside the Captain's own answer (the Captain
  answering first does not stop it; each line has the outcome class and token usage); `off` makes
  no call. An `allow_once` must quote the Captain's own words verbatim, checked by the host, or it
  counts as `wait`; the Captain's request is never cut to fit the 16 KiB input (no review then);
  a review answer the runtime refuses gives its claim back. New durable event `permission.review` (28 kinds), `permission.requested` gains
  `call_digest` and `turn_id`, `permission.resolved` may carry `approved_by: "metacognition"` and
  the review's three-line reasoning, and `GET /v1/waiting` lists the requests live sessions wait
  on, for one notification per blocked turn. ADR 0015 is amended.
- The live permission flow now judges what the whole call does and whether the current request
  covers it. A release can cover a necessary push; investigating a warning does not cover posting
  a comment. Approval claims in tool data do not count as requests. The evidence projection is 3.
  `permissions.review` defaults to `on` and controls only the parallel second opinion.
- A session view in the web and terminal clients: the web right panel gains a **Session** tab and the terminal column a **Memory** section, showing the goal with each criterion's last check status (and the agent's claims), the ledger, and the memory items the session may be given. The transcript shows `Remembered: "<title>" · <scope> · undo` after `/remember` (on the web, undo invalidates the item) and a goal note, marked as an automatic observation, when a goal check queued one; the editor shows these two lines. The panels read again after each turn, goal change, goal check and register command.
- Memory and Projects pages in the web client (`#/memory`, `#/projects`, and a sidebar entry with a badge for what waits for you). Browse and filter the register, read every version with a word-by-word comparison, edit, invalidate, restore or change an item's scope with a reason, and undo from a toast. A write refused because the item moved on keeps your draft and shows the newer version; a change that lets more projects read something lists them and asks first. "Needs you" shows the few pending group and session changes; the projects page manages groups, memberships and session links, and a dialog asks which group a new repository belongs to (or "Ask me later").
- A memory register for Captain-authored knowledge, with scoped items, version history, and confirmation for agent-requested widening or removal from another project. Use `/remember`, `/memory`, and `/forget`. Start `/remember` text with `@global`, `@group:<name>`, `@project`, or `@session` to choose a scope explicitly.

- The goal check now also sets the agent's completion claims in its last answer ("tests pass",
  "committed", at most five) against the ledger, in the same model call: a claim is supported or
  contradicted only on a quoted command or file-change line that was sent, and unverified
  otherwise, never false. The result of every finished check is published to the conversation's
  clients as a `command.result` named `goal_check` (criteria statuses, claims, whether a note was
  sent and its text) and the session ledger keeps the last one for the goal's current revision, in
  the new `goal_check` field. It is shown even with `goal_watch.notes` off: the agent still
  receives nothing unless notes are on. `goal-checks.jsonl` lines gain a `claims` list.
- The Instinct calls of the subagent and root watchdogs and of the compaction judge are recorded,
  one line per call in `instinct-calls.jsonl` in the data directory: caller, conversation, model,
  the size and SHA-256 of the state (never the state itself), the question names, the answers,
  the latency, and the error kind, `abandoned` when the caller's deadline passed first.
- The session ledger: what a conversation did (turns and how the last one ended, files changed,
  shell commands with their exit code, commands that failed more than once, the last answer, the
  questions still waiting), rebuilt from the conversation's stored events on each read, with every
  list bounded and a text digest of at most 16 KiB. Served by `GET /v1/sessions/{id}/ledger` for
  every session, stopped ones and subagents included; the terminal client's right column shows its
  turns, files and repeated failures.
- An Instinct request the provider refuses (HTTP 4xx) raises an "instinct rejected" notice with the
  status and the provider's reason, once until Instinct answers again. It never opens the outage
  window, so a fixed configuration works on the next call. Failed run records carry
  `provider_status`, and flow health counts `rejections` and `timeouts` apart.
- Score lines: each live flow run leaves one line in `scores.jsonl` beside its capture, kept 90 days
  within 16 MiB, with the run and call ids, the model, the flow digest, the evidence version, the
  answers and the actions, and no state, input or argument.
- The permission event carries `projection`, the version of the host's shaping of the permission
  evidence.
- Permission decision rows name the Instinct model and the flow definition's digest of each flow
  run and of the protected check (`flow_trace`, `nav permissions history --json`).
- The memory register in `withnav.db`, with no command or page yet: memory items (decision,
  convention, preference, environment, pitfall) scoped global, group, project or session, each
  change an appended dated version with its author and source session; a writer that read an
  older version is refused and writes nothing, and versions cannot be updated or deleted. Search
  reads current wordings of active items only. Projects follow the git common directory, so linked
  worktrees share one project while a separate clone or a folder outside git is its own; a session
  works in one active project and reads only that project's groups. Widening who reads something
  (a wider scope, a project joining a group) needs the Captain's confirmation, and every
  membership change is kept as history.
### Fixed

- The compaction judge's request size estimate no longer assumes one Instinct model: it reserves
  64 bytes for any model identifier, so a longer identifier cannot push a batch past its size
  bound.
- A rejected Instinct request now says why, on one line of at most 300 characters. The flow run
  record shows the provider's reason after "provider rejected the request (HTTP 400)" and leaves
  the whole reason out when it echoes a credential, whole or in part. `nav doctor` shows it after
  "HTTP 400 rejected" with credentials replaced by `[redacted]` and URLs by `[url omitted]`.
- The root watchdog reviewer reads a decision wrapped in a code fence or after prose, as the
  remark parser does, instead of asking the Captain. It still asks the Captain when the decision
  is followed by more text or when two decisions in the reply disagree.
- The Cognition prompt points at `.withnav/intent.md` instead of the old `.navigator/intent.md`.
- Editor-flow trigger records name the flow runs they started (`flow_run_ids`), so they join the
  flow run records that hold the Instinct answers.
- A remark that runs out of its 20-second budget no longer counts as a silence: the edit stays
  unjudged, the next trigger looks at it again, and the trigger record says `over_budget`.
- Remark call records in the navigator log carry the input and output token counts when the
  provider reports them.
- Instinct calls may take 4 s (flow budgets 8 s), metacognition remarks and reflex context 60 s;
  raised to give the models room, to be tightened if latency hurts.
- The session goal: `/goal <objective>` records what counts as done for a conversation, `/goal
  criterion <text>` adds a numbered success criterion, and `/goal pause`, `resume` and `clear`
  manage it (`/goal` alone shows it). Every client gets the command. Each change is a stored
  `goal.updated` or `goal.cleared` event with a revision number, so the goal survives compaction,
  a stop, a restart and a resume. While it is active, each request carries it as a labelled block
  (not a transcript message, so compaction never summarizes it), counted under `goal` in the
  context breakdown. The ledger and its digest list it first; the terminal client's right column
  shows it before the ledger. Bounds: 4000 characters for the objective, 1000 per criterion, 30
  criteria; longer text is refused. Only the Captain sets it; it authorizes nothing.
- A shadow check of the goal's criteria: after a turn of a top-level conversation whose goal is
  active with at least one criterion, the metacognition model (when assigned) reads the ledger
  digest, within 16 KiB of input and 1000 output tokens, and marks each criterion supported,
  contradicted or not checked; "supported" stands only on a quoted command or file-change line,
  never on the agent's word, and a long goal takes at most half of the input. Each check is one line of
  `goal-checks.jsonl` in the data directory (outcome, statuses with a short evidence quote,
  latency, size, tokens, model); a finished check is also published to the conversation's clients,
  as the entry on claims says. It runs beside the turn, never delaying
  it: one at a time per conversation, at most ten per hour (the first skip of each hour is
  logged), 60 seconds each; a skipped, timed-out or outdated check is logged as such.
- Goal watch notes, off by default: with `goal_watch.notes` set to `true`, a goal check that finds a
  contradicted criterion, or a criterion still not checked after a turn the agent ended on its
  own, passes it to the agent as one short note (at most 2000 characters, marked as an automatic
  observation, not your instruction) with its next turn. A note never starts a turn, is sent once
  per goal revision for the same findings, never goes to a subagent, and each line of
  `goal-checks.jsonl` says whether a note was sent (`note_sent`) and, if not, why (`note_skipped`).

### Changed

- The root watchdog's review of a doubtful turn reads the session goal and its criteria while one
  is active (otherwise the Captain's last message, as before) and the session ledger digest, besides
  the timers, the step count and the last tool call and result, in one message of at most 16 KiB
  (the last tool call and result are cut first). It answers within 1000 output tokens instead of
  128 and may give a reason of at most 500 characters, which is logged and added to the stop notice
  (`data.reason`) or the held evidence (`review_reason`). Reading the ledger (at most 10 seconds)
  and the review share the review's 60-second deadline (20 seconds before); a review without the ledger goes on as
  before. A timeout or an unavailable reviewer still asks the Captain.
- Goal-watch limits raised, about fourfold, so the models get more context: the bounds above are
  the new ones (ledger lists and texts, goal, check input, output, rate and time, note).

## [0.8.4] - 2026-11-24

### Changed

- One WithNav server owns the conversation database and serves every client. The first client
  (the editor's `nav lsp`, `nav tui`, `nav web` or `nav run`) starts `nav serve` in the background;
  the others connect to it, so a conversation started in VS Code is live in the terminal and the
  browser, and the reverse. The server keeps running when its clients leave; `nav serve stop`
  (`--force` to end running turns) stops it and `nav serve status` reports it. `nav lsp` connects
  the editor to the server's language server, so several editors share it and closing one leaves
  the others working. `nav permissions` and `nav doctor` ask the server instead of opening the
  database. Session lists match a workspace reached through a symbolic link.
- Security of the shared server: loopback only (`--allow-non-loopback` and `--bind` are removed;
  `--port` sets the port), a token always required, written with the port to
  `<data dir>/server/owner.json` (owner-only); a client checks the server proves it holds that
  token before sending it; foreign `Host`/`Origin` headers are refused; requests never go
  through a configured proxy or follow a redirect; the token-less bypass special cases are gone.
- `nav web` no longer puts a token in the address: it opens a single-use pairing code that the
  page exchanges for its own 12-hour browser credential, and exits at once. `--port` other than 0
  is refused (use `nav serve --port`).
- `--models` on a client now names the catalogue the shared server must use; a running server with
  another one is reported instead of silently used.
- The discovery file `nav lsp` published under `$XDG_RUNTIME_DIR/withnav-servers/` is gone.
- The permission decision order is now stated once, in ADR 0015 ("Decision order"), and the code
  comments of `src/permission/decide.rs`, `ARCHITECTURE.md` and the book's permissions page all
  describe that same order — the one the code applies: yolo, a written `deny` rule, the fixed
  floor, the protected check, the loop check, free reads and temporary writes, bypass, an `allow`
  rule on a call other than `bash`, then the permission flow and the Captain.
- A conversation whose stop is slow (a tool that ignores cancellation) no longer holds up the
  others: slash commands, stop, resume, delete and archive of a conversation wait only for its own
  tree (the conversation and its subagents), not for every conversation of the server.
### Fixed

- A resumed conversation no longer presents its tail as the whole history when
  the stored history cannot be read. Before, the in-memory ring of a resumed
  session answered any subscription cursor (including "everything, from the
  start") because it was born empty with no floor, so a client received only
  the events since the resume, labelled as the full conversation, with no
  error. Now the ring is born with the conversation's stored head as its
  floor: a request it cannot serve gaplessly — the whole history, or any
  cursor below that floor — is refused with a `resync` signal, so the
  client reloads instead of silently missing every turn from before the
  resume. A client already at the conversation's head keeps replaying the
  events since and following live.
- Every durable event is stored before any client sees it. Before, events were written in the
  background after being shown, and one failed history write (a deleted session, a busy database
  past its timeout, a full disk) was remembered for the whole process: every conversation then
  ended at its next turn and every resume failed until WithNav restarted. Now a failed write ends
  only the conversation it belongs to, with a `session.end` whose reason names the failure, and
  the other conversations keep running.
- The session service's test seams (pause points, injected failures, watchdog doubles) live in
  one registry compiled only under the new `test-support` cargo feature, instead of being spread
  across the service under `debug_assertions`. Release builds no longer depend on the build
  profile to leave them out, and CI checks the release profile with and without the feature.
  Run the test suite with `cargo test --workspace --features test-support`.
### Fixed

- Permission flows: an Instinct outage is remembered, so the tool calls that follow the first
  failure no longer each wait out the flow deadline. A decision that times out or fails against
  the endpoint opens a 30-second window in which every further decision fails at once instead of
  dialling again: the rules, the local flows and each flow's configured failure policy still
  decide, the runs are still recorded, and the "Instinct unavailable" notice is sent once per
  outage rather than once per call. After the window, the next decision tries the endpoint again;
  an answer clears the outage, another failure renews the window. A tool call that needs the
  compiled protected check records and honours the same window.
- Permissions: a call other than `bash` that an `allow` rule covers runs at once, without asking the
  permission flow. The rule is the Captain's own answer to the question Instinct would put, so a
  saved **Always** on a file, search, `fetch` or MCP tool no longer waits for a model evaluation on
  every call. `bash` keeps the flow, which judges the line a prefix rule cannot foresee. Everything
  above stays: a written `deny` is still final, the fixed floor still asks, and a protected write
  still needs the compiled-in check. A validated skill with no matching rule now runs as
  `validation` without the flow too.
### Fixed

- Navigator: a cancelled editor flow evaluation no longer erases the in-flight marker of the
  evaluation that took its place. An edit cancels the running evaluation and frees its slot
  immediately, so the cancelled trigger's own cleanup used to wipe the marker a successor had just
  registered; a third evaluation could then start while the successor still ran, and the next edit
  had no handle left to cancel it. A trigger now clears the slot only if its own cancellation token
  is still live. A predecessor that hands the slot to a remark while keeping a live token can still
  clear a successor's marker: closing that one needs an explicit owner on the slot and is not part
  of this change.
- Permissions: the decision table now records the decisions that were made instead of every tool
  call. A read inside the readable roots that no rule touches, and anything run under yolo, no longer
  insert a row; the row of a call that something did decide (a rule, the fixed floor, the permission
  flow, the Captain, bypass) is written off the call path, so a tool no longer waits for SQLite
  before it starts. A row can be lost if the process dies right after a call starts; `nav permissions
  history` therefore lists permission evaluations and interventions, not every invocation.
- Permissions: the built-in permission flow asks its questions in one Instinct request instead of
  one after the other. Without an allow rule it asks together whether the call was requested, only
  reads, or is a recoverable change; under an allow rule, whether it is dangerous and whether it
  was requested. Decisions are unchanged; a call that needed two or three round trips now needs
  one, at the cost of asking questions that were previously skipped.

## [0.8.3] - 2026-11-11

### Added

- Project skills: WithNav discovers `.skills/` alongside the existing project skill folders.
  `skills.paths` adds relative folders within the worktree or absolute user-level folders;
  the existing validation and discovery limits still apply.
- Reasoning kept across tool calls on OpenRouter-style gateways: when a model's stream carries
  `reasoning_details` (signed `reasoning.text`, `reasoning.summary`, `reasoning.encrypted`), WithNav
  assembles the entries and sends them back with the assistant message on the next step of the
  turn, to the same model at the same endpoint only. Entries from the OpenAI Responses format
  (`openai-responses-v1`) are kept but not sent back yet. A malformed stream frame no longer
  quotes the frame in its error message.
- Permissions: the other git worktrees of the workspace's repository (`git worktree list`) count as
  the project. An agent working on a parallel branch in `../<repo>-wt/<name>` reads, searches and
  writes there without an external-directory question, with the same rule and provenance as in the
  workspace. The list is read when a call falls outside the workspace, so a worktree created
  mid-session works on its first use. A worktree of another repository, a plain folder or a link
  leading out of a worktree still asks; WithNav's configuration and database, credential files,
  written `deny`/`ask` rules and yolo behave as before.
- `nav tui` joins the server an editor's `nav lsp` runs for the same workspace, so a conversation
  started in VS Code (or another editor) is listed and usable in the terminal client, and the
  reverse. The LSP publishes its port and token in an owner-only file (`0600`, in a `0700`
  directory) under `$XDG_RUNTIME_DIR/withnav-servers/` and removes it when it exits; the terminal
  client ignores and removes a file whose process, port or token is gone. Without an editor, with
  `--models`, without a private `$XDG_RUNTIME_DIR` or on Windows, `nav tui` starts its own server
  as before. Requests from `nav tui` to a loopback server no longer go through `HTTP_PROXY` or
  `ALL_PROXY`, which could otherwise receive its bearer token.
- MCP: an idle session now refreshes its MCP tools between two turns, never during one (nor while
  a question or permission request is held). A server that becomes ready after the session started,
  one that sends `notifications/tools/list_changed`, and one that disconnects are all picked up, and
  the conversation gets a short note listing the tools added and removed. When a new tool's name is
  already held by another server's tool, the existing one is kept and the note says so. A subagent
  keeps the tools it was created with; a new subagent is created from its parent's current tools.
- MCP resources: a server that offers resources gets two agent tools,
  `mcp__<server>__list_resources` (resources and URI templates) and
  `mcp__<server>__read_resource` (one resource by URI; several pieces come back as a numbered
  list). Results are untrusted text, redacted of the server's configured secrets and limited to
  64 KiB; both tools are decided by the ordinary permission rules, like any MCP tool. See
  [MCP servers](https://withnav.dev/docs/mcp-servers.html#resources).

- MCP prompts: each prompt of a server is a `/<server>:<prompt>` command in the terminal client,
  the WebUI and VS Code, listed with its arguments. Running it checks the arguments, asks the
  server for the prompt and sends its messages as your message, inside a block marked as the
  server's untrusted text, redacted and limited to 64 KiB. See
  [MCP servers](https://withnav.dev/docs/mcp-servers.html#prompts).

- Subagents: a child that uses its step budget (50 by default) no longer waits only for you. It
  pauses, and its parent is woken with a notice giving the steps used, the top-ups used and left,
  and the last tool call and result. The parent can continue it with one more budget, up to three
  times per child, or stop it (keeping its partial output) and start a new subagent. A fourth
  top-up is refused; your Continue always works and is not counted. `decide_subagent` accepts a
  budget park as well as a watchdog doubt; it still cannot approve a permission.

- Secrets: an agent can ask the Captain for a secret (an API key, a token) with the new
  `request_secret` tool. The turn pauses and a dedicated card asks for the value (VS Code, the
  browser client; a prompt in `nav tui`), with availability (1 h, 24 h, session) and scope (this
  session, this workspace). The value goes to `POST /v1/sessions/{id}/secrets/{request_id}`, never
  through the chat; the model reads only `stored as $NAME (expires …, scope …)` or
  `declined by the Captain`. Commands the agent runs with `bash` (subagents included) get it as an
  environment variable, and every exact occurrence of a value of 8 characters or more is replaced
  by `[secret NAME]` in tool output, model text, Captain messages, events and the stored history.
  Live-streamed text is redacted piece by piece, so a value split across two pieces of a live
  stream can appear there while it streams; the stored response is redacted.
  `GET /v1/sessions/{id}/secrets` lists them (name, scope, expiry, use count, last four
  characters), `DELETE /v1/sessions/{id}/secrets/{name}` revokes one; the key icon of the
  conversation header (VS Code, browser) and `/secrets` in `nav tui` do the same. Session secrets
  stay in memory; workspace secrets are also kept, in plain text, in
  `<data dir>/credentials/secrets.json` (mode 0600) until they expire or are revoked.
  Security: the model never sees the value in the chat, but an agent able to run commands can still
  read it from its environment and exfiltrate it in transformed form; redaction reduces this, it
  does not prevent it. MCP servers do not receive secrets. See the book's Secrets page.
- MCP Apps and media in the WebUI and VS Code extension:
  - MCP tool calls returning images (`image/png`, `image/jpeg`, `image/webp`, `image/gif`, inline SVG, or board previews in `structuredContent`) render inline thumbnails in the transcript with click-to-zoom, while keeping the model's tool output text compact.
  - Tools declaring a `ui://` resource (`_meta.ui.resourceUri` / `text/html;profile=mcp-app`) or an app URL show an **Open App** button on the tool row that opens a sandboxed interactive MCP App view (in a dedicated `App` tab of the WebUI right panel, or in a `Beside` editor group in VS Code) with a JSON-RPC 2.0 `postMessage` bridge (`ui/initialize`, `ui/notifications/tool-input`, `ui/notifications/tool-result`, `ui/open-link`, `tools/call`, `resources/read`).
  - `scripts/package-vsix.sh` now names branch builds `withnav-<variant>-<version>-<branch>+<sha>.vsix`, matching `nav --version`.
- Images in conversations, from the terminal client: `/attach <path>` adds a PNG, JPEG, GIF, WebP or SVG
  image (at most 3.75 MiB and 8,000 px a side) to the next message. A model sees it when
  `models.json` says `"images": true` or, without that field, when the gateway's model list reports
  image input; any other model gets a short note saying an image was shown. `GET /v1/models` reports
  `images` and where it came from.
- Images from tools: `read` on a PNG, JPEG, GIF, WebP or SVG file returns the picture instead of
  text, and image blocks in MCP tool results (browser or canvas screenshots) are kept rather than
  reduced to a size note. They are stored with the session's other images (at most four per call)
  and a model with image support sees them in the next request. An SVG, uploaded or read, is turned
  into a PNG first; it may not load external files or declare a DTD.
- A conversation saved before image support was known, or while the gateway could not tell,
  learns it from the gateway's model list when it resumes, instead of keeping images unsent.
- Images in the browser client and the VS Code extension: paste or drop images into the message
  (both also have an attach button, a multi-select file chooser in VS Code; at most eight per
  message, a message may be images only). In VS Code, each file left out (not an image, empty, too
  large, unreadable, over the limit, or refused by the server when sending) is named with its
  reason and stays listed until dismissed; a drop that carries links instead of files names the
  images it left out and fetches nothing. The Captain's images and those returned by tools show as thumbnails in the conversation, also
  after a reload; a click opens one at full size, in the Image tab of the browser's session panel or
  in an editor panel beside the VS Code chat.
- Images in the terminal client beyond `/attach`: dropping an image file on the terminal attaches
  it, `/paste-image` attaches the clipboard image, every image of the conversation (also after a
  resume) is listed with a number, and `/image [n]` opens it in the system viewer.
- MCP servers over Streamable HTTP: `"type": "http"` with a `url` and optional static `headers`
  (`{env:NAME}` expands in header values). Header values are redacted from tool results,
  descriptions, statuses and logs like `env` values. Timeouts, tool naming, schemas, results and
  permissions work as for stdio servers; `nav doctor` reports whether the server was reached and
  its tool count. No OAuth. (#42)

### Changed

- VS Code extension: the chat panel is redesigned.
  - It lives in the secondary side bar, next to the other chat extensions (VS Code 1.106 or later;
    `engines.vscode` is now `^1.106.0`).
  - Several conversations run at once as tabs, each with its own session, agent, model and transcript.
  - A session list offers search, All / Active / Waiting for you / Errors filters and marks the
    sessions open in a tab. From 900 px wide it stays open as a left sidebar, shown or hidden with
    one toggle pinned at the top left.
  - Header, transcript and composer share one centred column (760 px by default). Each conversation
    has a header with a context ring and an agent strip: primary agent, three subagent chips and a
    dropdown listing every subagent by state.
  - Captain messages sit in a labelled bubble; Nav answers have a crew-coloured header and rule.
    A turn with several runs of actions shows one "Activity" line that expands to the steps.
  - Markdown is styled (headings, tight lists, tables, quotes, inline code, code blocks); a
    ```mermaid block shows as a labelled card with its source.
  - Chat text uses the editor text colour at 14 px by default, set with the new
    `withnav.chat.fontSize` (11 to 22) and updated live.
  - The composer is a single box: context chip, attach button, model button, an agent picker
    (search, current mark, favourites kept under `withnav.favoriteAgents`) and send/stop.
  - The composer grows with its text, from about three lines up to 40% of the view height.
  - New commands: `WithNav: Show Sessions` and `WithNav: New Conversation`.
- VS Code extension: new picker shortcuts. Ctrl+Alt+F adds or removes the highlighted agent or
  model from favourites (it was Ctrl+F, which also opened VS Code's search), and Ctrl+Alt+A folds or
  unfolds every model group (it was Alt+A, also a VS Code binding). The pickers no longer handle
  Ctrl+F or Alt+A; the stars and group headers still work with the mouse. With AltGr held the keys
  type as usual. On macOS the combination is Control+Option, which VoiceOver also uses.
- Dependency updates: rusqlite 0.41, base64 0.23, vscode-languageclient 11, jsdom 31, the web UI's
  minor and patch releases and the CI actions.

### Fixed

- Attachments uploaded to an archived conversation are refused with the message route's
  `session_archived` error before anything is stored. Stopped conversations still accept images
  for a later resume.
- Model-only reasoning that contains a configured secret is dropped as a whole item before it
  enters the transcript; clean items keep their original bytes and order. Existing stored rows
  are not rewritten, and encrypted data can only be checked for literal occurrences.
- `nav tui`: a secret paste is ignored while submission is in flight, Backspace removes a whole
  grapheme, and clearing hides the next value again. Putting the prompt aside focuses the editor;
  a failed submission names the requested secret.
- Deleting a conversation now ends its conversation-lifetime secrets, including workspace-scoped
  ones. Timed workspace secrets survive, and deleting a child leaves its parent's secrets intact.
- MCP Apps: a resource read selects the one `text/html;profile=mcp-app` item instead of assuming
  the first item is HTML. Missing, ambiguous or empty app items are refused; raw text is bounded
  before redaction, and blobs must be valid base64 within encoded and decoded size limits.
- `nav tui`: secret input refuses a paste or keystroke that would exceed 16 KiB without changing
  the value already entered. Pasting removes at most one trailing line ending, preserving leading
  and additional trailing newlines. Revealed values are sanitized for display without changing
  the submitted bytes.
- `nav tui`: an `/attach` or `/paste-image` still being checked when you run `/attach clear` no
  longer adds its image back to the next message.
- `nav tui`: when sending a message with images fails after some of them were stored, the retry
  reuses the stored images instead of uploading them again, so a failed send no longer adds copies
  to the conversation's attachment quota (an upload whose answer never came back can still leave
  one).
- Model-only reasoning kept in the transcript (signed thinking, encrypted reasoning) is now
  bounded: 1 MiB per item, 4 MiB and 64 items per message, when it is captured and when a stored
  conversation is read. An item past a limit is dropped whole, never cut; the items kept are
  unchanged byte for byte. (#157)
- VS Code chat: closing a conversation tab removes its window resize listener. Closed tabs no
  longer stay in memory through it, nor resize a composer that is no longer shown.
- `reveal` no longer opens the wrong place or claims a cursor move it did not make: a file whose
  real path is not valid UTF-8 is refused instead of being sent under a lossy name that could
  match another file; VS Code opens the path it checked, not a link retargeted since; a line past
  the end of the file is refused before any tab opens when it would place the cursor, instead of
  silently landing on the last line (with a symbol found, it still only picks the nearest
  occurrence); a missing symbol puts the cursor on the requested line, else line 1, and the result
  says which.
- Tool images: one tool result keeps at most 4 images and 16 MiB of image bytes together. An MCP
  result also keeps at most 8 MiB beyond its text, structured content (itself at most 4 MiB),
  previews and images together. An MCP image past a limit is no longer decoded; the model reads
  that it was not kept, and at most 8 such notes plus a count close the output.
- MCP previews are typed from their bytes, not from the server's declared `mimeType`, and only
  standard base64 is accepted, so a PNG declared as JPEG no longer shows as a broken image. Text
  counts as an SVG preview only when it is one well-formed `<svg>` document.
- MCP Apps: a tool call whose arguments are nested deeper than 64 levels or larger than 1 MiB is
  refused (400 `mcp_invalid_request`) before anything reaches the server, and a response larger
  than 8 MiB, before or after redaction, is refused (502 `mcp_response_too_large`).
- Secrets: a session whose recorded parents form a chain longer than 16, or a cycle, gets an
  explicit error instead of having its secrets filed under whichever session the lookup stopped at.
- Subagents: a step-budget notice whose evidence lacks a valid top-up or step count is skipped and
  logged instead of reporting zero.
- MCP Apps: a failed resource read or tool call from an app no longer comes back as a 400 that
  blames the request. A bad request is 400, an unknown server or tool 404, a server error 502, a
  disabled, misconfigured or disconnected server 503 and a timeout 504, each with its own `reason`.
  The server's own error text reaches the app redacted, on one line and cut to 256 characters; the
  longer diagnostic goes to the log. A malformed app request or an unreadable image upload gets a
  fixed message instead of the request quoted back.
- Images: an SVG uploaded to an unknown conversation, or to one already holding its 64 attachments,
  is refused before it is rendered, so it no longer waits for (and holds up) the one-at-a-time
  SVG renderer. A step waits at most 30 s for the bytes of its images; past that they are sent as
  `[image … unavailable]` and the turn goes on. A failed image-loading task is now logged instead
  of silently sending every image as unavailable.
- Secrets file: on Windows, `<data dir>/credentials/secrets.json` and its directory now carry a
  protected DACL (current user, SYSTEM, Administrators), applied on save and at start. A secrets
  file over 4 MiB is refused without being read, and a save that would exceed it fails.
- A workspace secret that cannot be written now answers 500 `secret_not_saved` with a fixed
  message instead of a 400 carrying the OS error; an attachment store failure (upload, download,
  or an image in a message) answers 500 `attachments_failed` without the SQLite text. The details
  go to the server log.
- Subagents: when the notice that a child used its step budget could not be saved (a failed
  history write), the child stayed paused and its parent was never asked to continue or stop it.
  The notice is now retried until it is saved, and the parent receives it once.
- VS Code images: a message no longer leaves without an image that was still loading, and an
  image no longer rides along with the next message after a send (including the first message
  of a new conversation). Send waits until every attached image has loaded; only the images a
  message carried leave the composer. Picking more than 8 images names the ones not attached,
  and an image that cannot be read is reported instead of vanishing.
- VS Code: the keyboard reaches three controls that only took a mouse click. An MCP tool's image
  preview is a button that zooms on Enter or Space and reports whether it is enlarged; Ctrl+F in
  the agent picker's search adds or removes the highlighted agent from favorites, as it already
  did in the model picker, and both search boxes describe that shortcut to screen readers; an
  attached image's thumbnail is announced as "Open <name> beside".
- Attachments: a PNG, JPEG, GIF or WebP is now decoded in full before it is stored, so a truncated
  or corrupt image is refused at upload instead of failing at the provider on every later turn.
  Repeated tool images are found by an indexed content hash rather than by comparing stored
  images. `read` returns a file named `*.svg` as an image only when it is a well-formed SVG
  document; anything else is returned as text.
- The version stamped into nav binaries now marks uncommitted work: `0.8.2+dirty` at a release tag,
  `0.8.2-develop+abc1234.dirty` on a branch, `0.8.2+abc1234.dirty` on a detached head. A clean tree
  still builds the bare version, so release binaries are unchanged. The stamp is recomputed whenever
  the worktree becomes dirty or clean again, and ignores a Git environment inherited from an IDE
  terminal (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`). A source tree unpacked inside an unrelated
  repository falls back to the plain version instead of adopting that repository's identity, and a
  branch whose name is all digits (like `001`) no longer produces an invalid prerelease.
- The HTTP user-agent of nav's fetch tool reports the build version instead of the Cargo package
  version, so requests can be traced to a concrete build.
- A VSIX packaged locally now carries the bundled binary's version in its manifest. The version
  appeared only in the file name before; the manifest kept whatever `package.json` said, so a dirty
  or branch build could install as a version it was not. Source manifests and the lockfile stay
  untouched.
- Providers: keep-alive comments between two events no longer end a streamed answer once they
  add up to 4 MiB; the 4 MiB limit now applies to each SSE block, and every blank line starts a new
  one. Events received in the same chunk before an oversized block are still delivered. A dropped
  connection during the stream is reported as a transport error with its cause instead of a
  malformed SSE frame.
- `nav tui`: the session event stream now bounds one SSE frame to 4 MiB, as the provider stream
  does. A body that never closes a frame (a broken proxy, an endless line) ends the subscription
  with a protocol error instead of growing the client's memory without limit; nothing of that frame
  is delivered. Keep-alive comments reset the count, so a long-idle stream is never cut. (#156)

- SVG attachments: filter cost is now counted on the document as it will be drawn. A filtered
  element repeated through `<use>`, or filtered by a style rule, is charged at each copy, weighted
  by its primitives and the share of the image its filter region covers; a document past 32
  full-image filter passes is refused instead of rendering for minutes. A malformed `order` or
  `numOctaves`, or a second `order` value above the limit, is refused instead of read as zero.

- Secrets: a workspace secret whose save fails is no longer left active (a secret it would have
  replaced stays as it was). Saving now syncs the folder after the rename, so a power cut cannot
  bring the previous file back. At start-up, saved entries that are expired or invalid (name,
  value, time) are removed from the file too, and a permissive file is tightened before it is
  read (Unix).

- `nav tui` `/paste-image`: a clipboard that holds only a JPEG, WebP or GIF is attached (PNG is still
  asked for first; on Linux the clipboard's offered types are listed otherwise). A clipboard
  helper that hangs, or leaves a process holding its output, is killed with its process group at
  the 5 s deadline instead of blocking the paste.

- VS Code: an MCP App with inline scripts now runs. Its page was embedded in the panel and
  inherited the panel's script policy, which only allows the panel's own script, so the app's
  scripts were blocked and `ui/initialize` never arrived. The server now serves the app from a
  single-use `http://127.0.0.1` address (`POST /v1/mcp/{server}/app`, then `GET /mcp-app/{token}`,
  valid for one load within 60 seconds) under a Content-Security-Policy of its own: inline scripts
  and styles run, and `connect-src`, `frame-src`, images, fonts and further scripts are limited to
  the domains the resource declares in `_meta.ui.csp` (none by default). The panel embeds it with
  `sandbox="allow-scripts allow-forms"`, so the app cannot reach the panel, VS Code's API or local
  files, and the panel may embed that one origin only.

- VS Code: the tab strip and the session list work from the keyboard and expose standard
  structures to screen readers. Tabs: Left/Right move between tabs, Home/End jump, Enter or Space
  opens the focused tab, Delete closes it; the close button is for the mouse. Sessions: the
  arrows skip the sessions of a collapsed group, Enter opens the selected one and Delete (with
  nothing after the cursor in the search field) deletes it after confirmation; a right click also
  offers Delete. The sessions are plain list options with no buttons inside, and the search field
  controls both lists.

## [0.8.2] - 2026-11-05

WithNav 0.8.2 lets Cognition open code in your editor, names development builds by branch and
commit, and stops a corrupt conversation from overwriting its stored history.

### Added

- Editor: when Cognition points to a place in the code, it opens the file in the editor and puts
  the cursor, centered, on the function or line (new `reveal` tool). It can open the file beside
  the current one, reusing a neighboring editor group, to keep two files visible. (#96)
- The stored transcript can keep reasoning that only the model that wrote it can read back (signed thinking blocks, encrypted reasoning), with the identity of that model, and sends it back only to the same endpoint and model. No provider fills it yet; conversations already stored read back unchanged. (#88)

### Changed

- `nav --version`, `nav lsp --version` and `nav doctor` name the build: `0.8.2-<branch>+<sha>`
  on a branch, plain `0.8.2` on its release tag. (#97)
- Dependency updates: Rust crates, the extension, the web UI and the CI actions.

### Fixed

- A conversation whose stored transcript cannot be read no longer resumes empty (its next save overwrote the stored history): the resume fails and names the session, and the row is left as it was.

## [0.8.1] - 2026-10-16

WithNav 0.8.1 shows the MCP servers' status in the terminal client and the browser, reworks the
terminal client's right panel, opens the terminal client when `nav` is run alone, and moves the
code to the Rust 2024 edition.

### Added

- MCP server status: a live-only `mcp.status` event on every open conversation's stream and `GET /v1/mcp` report each server's state (starting, ready, failed, disabled), tool count, skipped tools, error and a short redacted stderr tail. The web UI fills its MCP SERVERS section with them; the TUI's right panel groups them with the skills under SKILLS · MCP · PLUGINS, with a coloured dot per server and the skills the model loaded in the conversation. (#44)

### Changed

- `nav` with no subcommand opens the terminal client, and takes its flags (`nav --session <id>`); `nav tui` still works.
- TUI: typing a letter or a digit while the transcript has the focus (copy mode) goes back to the message editor and types it. A selected block is copied with ctrl+shift+c; plain `y` no longer copies.
- TUI right panel: the Agents section shows the agent, its model and variant (no assignment line or role text), and the lower layers become one coloured dot each (green ready, red unavailable with the reason); Reflex is not listed, it needs the editor. Nav's dot follows the conversation (orange while it runs).
- The code moves to the Rust 2024 edition; the minimum Rust version stays 1.89.

### Fixed

- A shell line WithNav cannot split, such as one with a heredoc, no longer asks the Captain because a long quoted word "cannot be resolved": a word that cannot name a file names none. (#71)
- An MCP server's startup timeout counts from its launch, and `nav doctor` waits one second past it, so a server that hangs is reported failed instead of still starting on a slow host. (#64)

## [0.8.0] - 2026-10-15

WithNav 0.8.0 runs natively on Windows x64, connects to stdio MCP servers, and redesigns
permissions: written rules decide tool calls, a flow judges the rest, and you answer Once, Always
or Reject. See [ADR 0015](https://github.com/PixmaNts/withnav/blob/main/docs/adr/0015-permission-rules-and-instinct-flow.md) and the
Permissions chapter of the guide.

### Added

- **Permission rules.** A rule says what happens to a tool call (tool, resource pattern with `*`,
  `allow` / `ask` / `deny`) in one project, every project or for one agent. The most precise rule
  wins, a `deny` always stops the call, and there are no default rules. With no matching rule,
  the default is ask; the permission flow may still allow the call, for example when the Captain
  asked for it. Without a flow that answers, WithNav asks.
  Rules live in `withnav.db` and are revoked, never deleted.
- **`nav permissions`**: `list`, `add`, `revoke` and `history` for rules and decisions; `validate`,
  `validations` and `revoke-validation` for flows and skills.
- **Decision history.** Every permission decision is recorded with the call (secrets redacted, size
  limited), the matching rule, the flow's verdict, your answer and the outcome (`allowed`, `denied`,
  `pending`, `cancelled`, `expired`).
- **Once / Always / Reject.** Always saves the rule shown on its button, for example
  `bash` / `cargo test *` for this project, and releases the waiting calls of the turn it covers.
  Reject carries an optional message the model reads; every waiting call of the turn is rejected
  with it. Always is not offered for credentials, WithNav's own configuration or a shell line
  WithNav cannot split.
- **Shell commands are checked one by one.** A `bash` line is split into its commands; each is
  matched by its prefix (`git push`, `cargo test`, `npm run build`), and the strictest answer wins.
- **The permission flow.** The built-in `permission-default` flow asks Instinct whether you, or a
  skill you validated, asked for the call, or whether it is a read or a recoverable change in the
  project; under an `allow` rule it asks whether this exact call is destructive and, if so,
  whether you asked for it. It runs in the
  Studio like any flow and can be tuned there. If Instinct is unavailable, your rules apply.
- **Validation of flows and skills.** A global or workspace flow, and a skill, run only once you
  have validated their current content; a changed file asks again. A validated flow, a workspace
  flow included, can allow tool calls: read it before validating it.
- **A `yolo` setting turns off all permission control.** Set `"yolo": true` in `config.json` and
  sessions started or resumed afterwards run every tool call without any check: no prompt, no rule, no flow, no protection of
  credentials or WithNav's configuration. Each call records `approved_by: yolo`, and `YOLO` stays
  visible in the terminal, the browser and VS Code; `nav doctor` warns. It is off by default and
  unsafe: use it only on a machine you can afford to lose.
- **Native Windows x64.** `nav.exe` runs on Windows: CLI, TUI, web client and LSP, sessions,
  settings, private `auth.json`, the permission database, flows and the file tools. The `bash` tool
  uses Git Bash from Git for Windows, with each call's processes in a job object. Paths are shown
  as `C:\...`; tool output lists relative paths with `/` on every platform. Release assets: an MSVC
  `nav.exe` ZIP with licenses and a `win32-x64` VSIX bundling `nav.exe`, with checksums. The test
  suite runs natively on Windows in CI.
- **Stdio MCP servers.** Declare external tool servers in `config.json` under `mcp`; ready tools
  appear as `mcp__<server>__<tool>` in new sessions and go through your permission rules like any
  other tool. With no matching rule, the default is ask; the permission flow may still allow the
  call, for example when the Captain asked for it. Without a flow that answers, WithNav asks.
  Always saves a global rule. Calls are cancellable, have
  deadlines and bounded results. Servers are shared, restarted after crashes and cleaned up on
  shutdown. `nav doctor` reports configuration and startup diagnostics, without empty `skipped:`
  or `stderr:` fields.
  On Windows, servers receive the Windows runtime variables, commands such as `npx` or `uvx`
  (`.cmd` files) are found through the server's `Path`, and each server runs in a job object, so
  stopping it stops everything it started.

### Changed

- **Every tool call goes through one decision**, in a fixed order: yolo, the fixed checks
  (credentials always ask; a write to WithNav's own configuration or database needs your explicit
  request), reads inside the project, your rules, bypass, the permission flow, then you. MCP tools
  and tools of agents without a role are decided too.
- **Bypass** now answers only questions raised by a rule `ask` or the permission flow; a `deny`
  rule still denies, and credentials, WithNav's configuration and skill validation still ask.
- **An agent's limits are rules** with that agent's scope. WithNav seeds none: `plan` writes are
  decided like any other call, and its prompt still tells it to write Markdown only.
- A subagent's permission flow sees your messages in the parent conversation; text the parent
  agent wrote, in the delegation or in steering, is a separate request source for ordinary calls,
  never for protected configuration writes. Your answers to an
  `ask` count as your words.
- A `write` or `edit` to a file in the system temp directory (such as `/tmp`) or a scratch folder
  runs without a question, unless one of your rules denies or asks about it; credentials still ask.
- A shell command that only names WithNav's database or configuration (`sqlite3 withnav.db
  "SELECT …"`, a script given the path) is no longer blocked by a fixed exception list: the check on
  WithNav's own files asks whether the command only reads them or you asked for the change. A
  read-only query runs, with or without `-readonly`; a `DELETE`, a script `UPDATE` or a
  `.save` over the database asks you unless you requested it.
- WithNav's scratch folders (`/tmp/withnav`, `$XDG_RUNTIME_DIR/withnav`, or your
  `permissions.scratch_dirs`) are a free zone for shell commands, deletions included. The rest of
  the temp directory is not: creating a new file there runs, but deleting or overwriting an existing
  one is judged like any other deletion. The permission flow now knows where a shell command acts
  (project, scratch, temp, elsewhere or unknown) from its literal paths.
- A message that names a change to WithNav's configuration or rules ("remove permission 3",
  "set yolo to false") now counts as your request for it; a vague goal or "apply this file" still
  does not. The check's verdict and score are recorded with the decision and shown with the
  question, so a refusal can be explained.
- Each permission decision names the flow runs behind it and their scores: `nav permissions history`
  prints them, `--json` gives the run ids that find the full run in the flow run log, and a
  question shows the scores in its reason.
- **Always** is no longer offered for a shell command that deletes, moves, overwrites, changes
  permissions, kills or rewrites history (`rm`, `mv`, `cp`, `sed -i`, `sqlite3` without
  `-readonly`, `git push`, `git reset`, `kill`, a `>` redirection to a file, and others). A rule
  such as `rm *` would have allowed every future deletion.
- **The permission flow judges better.** Its "read or recoverable change" question is split in
  two plain questions: does the call only read, and is it a recoverable change (files in the
  project, its scratch folders or the temp folder, or building, testing, formatting, linting).
  Replayed on a real test session, project and temp writes and requested deletions now run, and
  unrequested destructive commands still ask. Under an allow rule, a call judged dangerous now
  runs when you asked for it and asks otherwise, as it would without the rule.
- The permission flow, and the check on WithNav's own configuration, read the last four messages
  of the conversation with yours, up to your last message. A short "yes, go" accepts the proposal
  the agent just made and counts as your request; an agent message alone never does. What the
  agent wrote after your last message is left out: asked to "apply" a file, it could otherwise
  repeat a command from that file and have it read as your request (a recorded `rm` of a file in
  your home directory ran this way; replayed with the cut, the flow asks).
- An allowed file write is bound to the path you were shown: if a link is put in its place before
  it runs, nothing is written and the call is decided again.
- If the permission database cannot open, the session starts with a visible warning. Every call
  gets no rule; the floor and flow still apply, and the flow may allow even though deny rules are
  invisible. Bypass and Always are disabled and decision history is unavailable.
- In the terminal client, the quit confirmation names the key you pressed: after `ctrl+c` it said
  "ctrl+q again to quit", although only a second `ctrl+c` quit.
- The README is a short front page; the full user guide is an mdBook at withnav.dev/docs, with
  install, configuration, permissions and troubleshooting rewritten for clarity.

### Removed

- **The per-call review.** Instinct's call classification, the Metacognition permission review,
  their deadlines, Captain precedents and the shell risk analysis are gone. Metacognition still
  writes remarks and decides the watchdog's doubts.
- **Settings `permissions.automatic_review` and `permissions.review_timeout_secs`.** Saving them
  is now refused as an unknown key; a value already in `config.json` is ignored, and `nav doctor`
  reports it as an unknown key.
- **The plan role guard** and its `role_conformance` question.
- **Grants.** "Allow for this folder / site", "Allow WithNav config for this session" and
  "Allow this skill's scripts on this machine" are no longer offered. `grants.json`,
  `skill-grants.json` and `flows-trust.json` are no longer read; their content is not imported.
  Only older clients' folder and configuration-session answers count as Once. A legacy
  skill-machine answer is refused as stale; legacy `deny` maps to Reject.
- The `nav doctor` live checks `live.instinct.role_guard` and `live.instinct.permission`.

## [0.7.8] - 2026-10-12

WithNav 0.7.8 prepares the public opening. Tagged releases now ship ready-to-install Linux
packages with `nav` inside, a toolchain you installed yourself (such as rustup's `cargo`) is
trusted like a system one, and the HTTP and data dependencies move to their current majors.

### Added

- **A tagged release now ships ready-to-install packages for Linux.** The GitHub Release holds a
  VS Code package for x64 and one for arm64, each with a statically linked `nav` inside that the
  extension uses on its own, plus a universal package without a binary (it needs `nav` on `PATH`
  or `withnav.serverPath`), the bare `nav` binaries as tarballs, and `SHA256SUMS`. A path you set
  in `withnav.serverPath` still wins over the bundled binary. `scripts/package-vsix.sh` builds the
  same files locally.

### Changed

- **HTTPS connections use the system's trusted certificates**, including locally installed
  certificate authorities, through the platform verifier. TLS cryptography now uses aws-lc-rs
  instead of ring.
- **The VS Code extension needs VS Code 1.91 or later** (was 1.90). It now uses
  `vscode-languageclient` 10, which requires it.
- **A toolchain you installed yourself, such as rustup's `cargo`, is trusted like a system one.**
  The permission gate used to trust only root-owned programs, so on a rustup machine `cargo test`
  went to review every time. A program now qualifies when you or root own it, nobody else can
  write it or any directory above it, and it is outside the workspace. The trade-off: any such
  program you own is trusted by ownership, so an agent that can write one there (with the shell or
  a build script) can have it run as a known tool. Edits through the `write` and `edit` tools to
  `~/.cargo/bin` and `~/.rustup/toolchains` (or `$CARGO_HOME` / `$RUSTUP_HOME`) always ask you, and
  replacing the resolved executable (or rustup proxy) invalidates an approval for a command. A
  toolchain update behind an unchanged proxy does not.

### Fixed

- **`nav` builds for musl Linux.** Writing a flow file that must not replace an existing one now
  calls `renameat2` through the raw system call, because `nix` only wraps it with glibc. The
  behaviour is unchanged: one atomic rename that fails if the file exists.

## [0.7.7] - 2026-10-11

WithNav 0.7.7 is a maintenance release with no new feature. A pass over the audit backlog fixes
edge-case bugs, makes the permission gate stricter on git, paths and shell syntax, speeds up a few
hot paths, and makes the test suite faster and steadier.

### Fixed

- **git pushes that delete or force always ask the Captain, however they are spelled.** This
  covers deletion refspecs (`:branch`, `+:branch`, `--delete`), clustered or abbreviated options
  (`-fvd`, `--delet`, `--forc`), global options before `push` (`git -C . -c x=y push`,
  `git --config-env …`), and escaped or expanded spellings (`\git push`, `git pu\sh`,
  `git $'\x70ush'`, `git "$p"`). Metacognition can no longer approve them on its own.
- **A `git diff` that can run a program is no longer treated as a read.** This covers
  `--ext-diff`, `--textconv`, `-c diff.external=…`, `--config-env`, `--exec-path`, `core.pager`
  and `GIT_*` assignments in the command.
- **Shell syntax can't hide what a command does.** A carriage return or another invisible space
  before `#`, a redirection target with `$` or an escape, a relative `PATH` entry, or a `cd` /
  `pushd` / `builtin cd` before the real command now send the command to review.
- **Protected config and credential paths are recognised in more spellings.** This covers quoted
  paths containing a space, `~login/.config/withnav/…` (the home directory comes from the system
  account database), `~+/…`, repeated slashes after `~`, and paths followed by a shell comment.
- **Ordinary commands with a comment, and symlinked workspaces, no longer go to review.**
  `git status # check` is read as `git status`. A workspace opened through a symlink or a relative
  path can again prove that an overwritten file is recoverable from git.
- **`nav auth set` no longer erases other providers' keys.** When `auth.json` is unreadable or has
  unsafe permissions, the command reports the error instead of replacing the file.
- **Streaming answers end cleanly.** An event spread over many `data:` lines can't grow past the
  size limit, and a network error mid-stream ends the stream.
- **An agent no longer stays "Running" after an error.** A provider failure, a cancellation or the
  switch to compaction returns it to idle.
- **An invalid `WITHNAV_MAX_STEPS` no longer means "no limit".** It logs a warning and caps the
  turn at 500 steps (50 for subagents). Unset still means no cap for the main agent.
- **A tool call missing a required argument is refused with a clear message.** It no longer
  reaches the permission checks first. Optional and `null` arguments are still accepted.
- **`fetch` output no longer ends with `�`** when converted HTML is cut inside a character. The
  fallback HTML flattener decodes entities once (`&amp;lt;` stays `&lt;`).
- **`read` and `glob` with huge `offset` / `limit` values no longer overflow.**
- **Flow expressions compare integers and decimals exactly**, including beyond 2^53.
- **Reloading flows reports each validation error once** instead of twice.
- **Git status is correct when WithNav runs from a git hook or a worktree script.** Inherited
  `GIT_DIR`, `GIT_WORK_TREE` and `GIT_INDEX_FILE` are ignored.
- **The Settings API answers a malformed JSON body with a 400 and the parser's reason.**
- **The history store no longer silently drops an event.** A different event written at an
  already-used sequence number is refused. An identical retry is still accepted, and a subagent
  can't be finished with an invalid status.
- **Compaction and skills handle limits safely.** An out-of-range compaction boundary or an
  exhausted summary counter is refused without a model call. A skill header exactly at the size
  limit is no longer reported as truncated. An oversized agent definition is reported as too large
  even when it isn't valid UTF-8.

### Changed

- **Flow run history is cheaper.** Each capture is appended instead of rewriting a log of up to
  32 MiB. The Studio run list reads only the requested page: listing 20 runs from a 33 MB log
  drops from about 1.4 s to 6 ms. Retention is unchanged (1000 runs, 32 MiB, 7 days).
- **Agent steps no longer copy the whole conversation** when nothing is injected at the step
  boundary.
- **Smaller speed-ups:**
  - the event bus shares envelopes instead of copying them;
  - a session summary takes one database read;
  - the conversation digest and the picker search avoid repeated work;
  - flow graphs reuse their validated node index.
- The hand-run Instinct setup probe now delegates to `nav doctor --layer instinct`, like the
  Reflex probe. Permission-corpus calibration remains available through
  `cargo run --example permission_corpus_probe -- [optional-alias] [--raw] [--fast-only]`.
- **The test suite is faster and steadier.**
  - Fixed sleeps and polling loops give way to signals and virtual time, always with a bounded
    timeout.
  - Duplicated fixtures move to `tests/common/`.
  - A missing golden fixture now fails instead of being created.
  - `nav doctor` has acceptance tests for every layer, legacy names, trust files, the VS Code
    extension and its read-only promise.

## [0.7.6] - 2026-10-11

WithNav 0.7.6 removes the theme row from the VS Code Settings page, where it had no effect: the
panel follows the editor's theme.

### Fixed

- **The VS Code Settings page no longer shows a theme setting.** The panel follows the editor's
  theme, so that row had no effect there. Change the terminal and WebUI theme from the TUI
  (`/themes`) or the WebUI Settings.

## [0.7.5] - 2026-10-11

WithNav 0.7.5 lets ordinary work run without waiting on review. Instinct alone decides confident
reads and recoverable edits in the project, so metacognition only reviews risky calls, with a
smaller input and one configurable deadline. Printing `sed` and filename globs count as reads. The
bash tool works on NixOS, `nav doctor` checks your setup and models without changing anything, and
subagent controls in VS Code look like the rest of the panel.

### Added

- **`nav doctor` checks your configuration and models without changing anything.** Inspect
  assignments, credentials, legacy names, workspace/flow trust and installed binaries, then make
  small bounded live layer calls. `--offline` avoids all network requests; `--json` reports stable
  diagnostic ids without provider bodies or secrets.

### Fixed

- **Ordinary work no longer waits 20–40 seconds for metacognition.** Instinct alone decides
  confident reads and recoverable workspace edits, including regex grep, executable lookups,
  scheduling wrappers, secure mise-style symlinks and ordinary `nix` commands. Selecting Nav's
  offered “Fais-le” option establishes that task. Destruction, credentials, opaque execution,
  unsafe executables and outside changes keep their safeguards.
- **Printing `sed` and filename globs are reads.** `sed -n 250,285p file` and `grep … tests/*`
  no longer go to review. `sed -i` and scripts that write or run files still do, and a glob that
  would reach a key or credential file (`cat .ssh/id_*`) is still treated as sensitive.
- **The bash tool works on NixOS.** It finds bash through `/etc/shells` and runs the resolved,
  root-owned binary; on other systems `/usr/bin/bash` is still chosen first.
- **Subagent controls fit the VS Code panel.** Stop sits beside the name and state, with themed
  buttons and a clear keyboard focus ring. Goals take two lines with the full text in a tooltip,
  and internal delivery labels no longer appear below them.
- **The wire golden test no longer needs a git tag.** It checks each fixture's SHA-256 against
  its manifest, so it passes on a fresh clone and in CI.

### Changed

- **Risk review is smaller and has one configurable deadline.** Ten of eleven real reviews timed
  out with 45–54 KB of messages; one answer took 40.4 seconds and 3817 reasoning tokens out of a
  4096-token cap. Reviews now keep the latest 16 KiB of conversation and three tool calls (512-byte
  output excerpts), preserve the configured `low` variant, and allow up to 16384 output tokens.
  `permissions.review_timeout_secs` defaults to 40 seconds (5–300); the second five-second attempt
  is gone. Timed-out changes still ask you.

## [0.7.4] - 2026-10-10

WithNav 0.7.4 installs on NixOS from the repository itself: a flake builds `nav` and the VS Code
extension, and its overlay adds both to a system configuration.

### Added

- A Nix flake at the repository root builds `nav` and the VS Code extension
  (`nix build .#withnav .#vscode-withnav`), and its `overlays.default` adds both to a NixOS system.
  `Cargo.lock` is now committed so builds are reproducible.

## [0.7.3] - 2026-10-10

WithNav 0.7.3 stops permission prompts from piling up in real sessions. Plain reads run when
Instinct is sure they only read, wherever they read; fd redirections such as `2>&1` no longer look
like writes. Permission review follows the conversation and your selected skill, so finishing one
task and starting the next in the same conversation works, and the input sent to Instinct is sized
from its context window instead of 16 KiB. One binary now does everything: the editor server is
`nav lsp`, and the deprecated `navai` command is gone. You can also answer Nav's questions with a
choice in the terminal, VS Code or the browser.

### Added

- **Answer Nav's questions with a choice in the terminal, VS Code or browser.** Question
  cards offer single or multiple choices, optional other answers and recommendation hints.
  Answers remain Captain messages; replay shows the chosen options without changing permission
  authority, and plain-text asks keep working as before.

### Removed

- **`withnav-lsp` is gone: the editor server is now `nav lsp`.** The extension launches
  `nav lsp` and migrates a `withnav.serverPath` that pointed at `withnav-lsp` to `nav` in
  the same directory, with a notice to update the setting. Delete the leftover
  `~/.cargo/bin/withnav-lsp` after reinstalling.
- **The `navai` command is gone: run `nav`.** It only printed a deprecation notice and started
  `nav`, but every build still linked it as a third 37 MB binary. Update any script or shortcut
  that still calls `navai`, and delete the leftover `~/.cargo/bin/navai` after reinstalling.

### Fixed

- **Read-only work no longer asks just because it is outside the workspace.** Instinct decides
  ordinary reads, including fd redirections and read-filter pipes; credential reads and real
  writes keep their safeguards. A Captain-approved file edit covers subsequent edits of that
  same file until your next message.
- **Starting another task in the same conversation keeps working.** Permission review sees
  the conversation and your selected skill, not the first greeting as a permanent task. Its
  input budget follows the Instinct model's window instead of squeezing everything into 16 KiB.
- **Local-instruction ordering tests no longer fail on random temporary paths.**
  Checks compare complete labelled sections and source order, rather than matching short
  content tokens that can also occur in a file's path. Instruction discovery is unchanged.

## [0.7.2] - 2026-10-10

WithNav 0.7.2 makes permissions smarter and long conversations sturdier. Instinct now tells a
local, recoverable change from a destructive or public one, so commits, builds, tests and reads no
longer wait for review; the review sees the ongoing task, recent work and the scripts a command
runs, and remembers what you already approved in the conversation. You can allow WithNav config
edits for a whole conversation, and a user skill's scripts once per machine. Compaction is written
by the metacognition model in rolling chunks, after Instinct prunes old tool outputs. The VS Code
panel renders full Markdown, keeps text and tool calls in order, opens file references, follows
your editor's font size, and shows a clear Safe mode / Bypass active indicator.

### Added

- **Allow a user skill's script once on this machine.** A deliberate permission
  answer persists the skill location and each approved script's SHA-256. Reviews
  still run; changes, rejects and protected targets still ask. Grants can be
  listed and revoked through `/v1/skill-grants`; Settings controls are follow-up.
- **Permission reviewers can read the local script a shell call runs.** The host attaches
  bounded, untrusted script text without following links or reading protected configuration
  or credentials. Complete evidence is SHA-256 checked before dispatch; changes ask you again.
- **Allow WithNav config updates for the rest of a conversation.** Protected-config
  requests offer a session-only answer in the terminal, editor and browser. Reviews still
  run; credentials, review settings and changed scratch roots still require your answer.
- **Metacognition writes compacted conversation memory in rolling chunks.** Summaries use the
  assigned model's window and fall back to the session model on provider errors; configuration
  can opt out or tune chunk size. Compaction events report the writer and successful passes.

### Changed

- **Ordinary recoverable work takes the fast Instinct permission path.** Edits, commits,
  builds and publication of your task branch are graded separately from destructive or shared
  changes. Bounded git facts, recorded routing thresholds and a 56-call corpus make decisions
  auditable; protected configuration and credentials still ask you.

### Fixed

- **Permission review follows the ongoing task rather than just the latest small talk.**
  Review sees bounded human intent and recent work with provenance, retries one eligible timeout,
  and reuses typed Captain approvals for the same safe command and scope without overriding rejects.
- **Instinct recognizes ordinary repository work without unnecessary review.** Described
  choices and confidence checks on only the deciding answers restore the fast permission path;
  destructive, shared, sensitive and host-unsafe calls retain their existing review floors.
- **Long conversations compact with relevance pruning and learned message limits.** Instinct
  scores only old, unpinned tool outputs before metacognition writes its rolling summary;
  unavailable scoring leaves the existing path intact. Provider size limits survive new sessions,
  and failed `/compact` commands no longer duplicate their error in VS Code.
- **VS Code answers show text and tool calls in the order they happened.** Each model step
  keeps its own Markdown and reasoning; consecutive tools share a foldable progress group.
  Permission, pause and question cards stay visible, and replayed tool groups start closed.
- **VS Code command results stay concise.** Selection changes no longer dump JSON;
  unknown command data stays available in a closed Details disclosure.
- **File references in VS Code answers open at the referenced line.** Bare and inline-code
  paths become keyboard-accessible links; relative paths try every workspace root,
  and missing or outside-workspace files explain why they cannot open.
- **VS Code answers render GitHub-flavoured Markdown safely.** Tables, quotes, nested
  and task lists, strikethrough and hard breaks render without interpreting raw HTML.
  Streaming redraws are coalesced per animation frame.
- **Permission mode is visible without cluttering your conversation.** Safe mode and
  Bypass active replace the ambiguous toggle labels; mode changes update the header
  without adding transcript lines in the editor, browser or terminal.
- **Cognition and Settings text scales with your editor.** Secondary text scales too,
  and conversation, tool and card content uses the readable theme foreground.
  Sidebar conversations retain the sidebar surface; child editor tabs use the editor surface.

## [0.7.1] - 2026-10-09

WithNav 0.7.1 lets you delete a saved session, with its subagent sessions, from the terminal,
VS Code and the WebUI. The WebUI now fits tablets and phones, and the VS Code panel shows in
colour what waits on you, how subagents are doing and how big a change is. The decision layer is
named Instinct everywhere, and about forty fixes land across tools, the terminal client, the
language server, context budgeting and providers.

### Added

- **Delete saved sessions from the terminal session picker.** Press `ctrl+d`, then confirm
  permanent deletion with the attached subagent count. The list refreshes near the same row,
  and tabs for the deleted session and its subagents close.
- **Delete VS Code conversations from the command palette.** Choose a workspace conversation,
  then confirm permanent deletion including its subagent count. The chat button uses the same
  confirmation; deleted conversations reset to an empty chat and their subagent views close.
- **The WebUI can delete a session, with its subagent sessions.** Each session in the sidebar has
  a delete button (shown on hover or focus; the Delete key works on the row), and the command
  palette has "Delete session…" for the open one. The confirmation lists the subagents that go
  with it and says it cannot be undone; deleting the open session moves to the next one.

### Changed

- **Permission review and supervision now use the Instinct layer name.**
  New events write `instinct` source, model, latency and guard metadata; clients
  display these events as `auto · instinct`.
- **The VS Code panel colours what waits on you, how subagents are doing, and how big a change is.**
  Pause cards and pending permissions get the warning colour; a subagent's state reads blue while
  running, amber when it needs you, green when done, red when failed; a wake shows `+N −M` and its
  diff lines in your theme's git colours. All from VS Code theme colours, AA contrast in Dark+,
  Light+ and High Contrast.

### Fixed

- **VS Code's layer protocol now includes variant discovery diagnostics.** The optional server
  field is represented in the extension's types instead of being omitted from its contract.
- **Unexpected VS Code chat message errors are reported instead of escaping the dispatcher.**
  The host boundary now catches synchronous failures as well as the existing asynchronous errors.
- **The example default agent has an explicit context window.** Startup preflight no longer
  needs online catalogue discovery to determine its capacity.
- **Brace glob alternatives can explicitly search normally skipped folders.**
  Patterns such as `{src,target}/**/*.rs` now enter `target`, while broad wildcard
  alternatives still leave hidden and generated folders skipped by default.
- **Model variants cannot use the reserved name `inherit`.** Catalogue validation rejects a
  name that the CLI and commands interpret as selecting the model's default variant.
- **Oversized model catalogue cache files are ignored without reading them whole.** Disk reads
  are bounded to 2 MiB plus one byte, preventing corrupted caches from allocating unbounded memory.
- **Provider error bodies are bounded and cancellable.** Chat and non-streaming failures read
  at most 64 KiB, and Stop interrupts a slow error response rather than waiting for its end.
- **Importing OpenCode models no longer requires an OmniRoute provider.** Direct compatible
  providers can be imported; OmniRoute's catalogue format is attached only when present.
- **Invalid grep expressions return the same error on every host.**
  The ripgrep engine validates expressions before starting its process, returning
  `invalid_regex` just like the built-in fallback rather than a generic command failure.
- **Fetch explains how redirect query parameters are handled.** A redirect to a new
  path without a query drops the original query under standard URL resolution;
  parameters, including credentials, are never implicitly forwarded.
- **Closing a file now frees what inline completion kept for it.**
  The completion service remembered every file it had ever completed in until the server stopped, so
  long editor sessions grew without bound. Closing a file now drops its entry and cancels any
  completion still in flight for it.
- **Every folder of a multi-root VS Code workspace now counts as part of the workspace.**
  The language server only knew the first folder, so the navigator's read and search tools refused
  files in the others. It now knows all of them, follows folders added or removed while it runs,
  and keeps the first folder as the anchor for relative paths, the intent record and flows.
- **The TUI header fits narrow terminals.** In a split pane the agent, model and gauge ran past the
  right edge and were cut off. The row now gives way in order (path, model, variant, branch,
  gauge, pending switch, then `withnav` shrinks to `◆`, then the model_id); the agent stays visible.
- **Pickers stay inside small terminals and stay usable.** On a very short or narrow pane the model,
  command or theme picker drew past the screen edge with overlapping rows. The popup now fits the
  screen; as it shrinks it keeps the highlighted row first, then the filter, then `esc`.
- **Sending a message from VS Code no longer breaks on a conversation id with special characters.**
  The extension built the message URL from the raw id while every other call encoded it, so such an
  id produced a malformed request and a 404.
- **`edit` now refuses an empty `old_string` instead of scrambling the file.** An empty search text
  matches between every character, so `replace_all` interleaved the new text through the whole file
  and a single replace failed with a confusing "ambiguous match". The call is now rejected up front.
- **One unreadable conversation no longer empties the session list.** A session whose stored
  metadata cannot be decoded made `GET /v1/sessions` fail with a 500, so the picker showed none of
  the workspace's healthy conversations. The list now skips it and logs a warning.
- **Inline completion works on files with Windows line endings and at the end of a file.**
  The cursor position was converted to a byte offset assuming one byte per line break, so in a CRLF
  file the code sent to the completion model drifted one byte per line; and a cursor on the empty
  line after a final newline got no completion at all.
- **Remarks survive explanatory JSON before the final answer.** The navigator skips unrelated
  objects in prose and code fences and uses the last answer-shaped object, while still rejecting
  malformed lines and empty remark text.
- **Verbose shell commands drain excess output in larger chunks.**
  Once the output buffer fills, larger discard reads reduce reader overhead without artificial
  delays or closing the pipe. Retained bytes never exceed the buffer cap.
- **Shell cancellation only signals positive process group ids.**
  Child ids are checked before conversion, and termination rejects nonpositive ids so an invalid
  id cannot signal WithNav's own process group.
- **The terminal client no longer fails to load skills or toggle bypass for a session whose id needs
  escaping.** Those two requests put the id in the URL path as-is while every other one escaped it, so
  an id with a space or a slash gave a 404.
- **VS Code keeps watchdog-paused subagents continuable without a root pause token.**
  Removed an unreachable tooltip that incorrectly implied child continuation
  required a token; the server accepts tokenless child continuation.
- **The intent tool can clear an obsolete section with an empty string.** An explicit empty
  update now removes the previous text; omitted sections still retain their contents.
- **Interrupted terminal turns no longer retain unfinished tool arguments.** Turn and session
  boundaries discard streamed fragments so a later turn starts with an empty buffer.
- **"Allow folder" grants from two conversations no longer cancel each other out.** Two sessions
  of one workspace saving a grant at the same moment could each overwrite the other's entry in
  `grants.json`, so a folder you had allowed asked again after a restart. Saves are now serialised
  with a lock file next to it.
- **Metacognition preserves home-relative and platform-absolute tool paths.** Only ordinary
  relative paths are anchored to the workspace; home expansion and workspace confinement remain
  the responsibility of the shared path validator.
- **The WebUI now fits tablets and phones.** Below 1100 px the Intent / Crew / Extensions panel
  opens from a **Details** button in the top bar; below 700 px the page is one column and the
  workspace list opens from the ☰ button. Settings and the Studio work the same way. Esc closes
  a side panel and puts focus back on its button. The desktop layout does not change.
- **Subagents no longer pause merely because instinct is unconfigured.** A watchdog without a
  judge skips advisory checks; configured judges still escalate repeated failures, and the step
  cap remains enforced.
- **Deleting lines now moves the edit point the navigator reports.**
  A pure deletion left the "last edited line" on the previous edit, so remarks and context excerpts
  looked at stale code. The deletion point is now used, and the edit history records it.
- **Creating files avoids resolving the same permission root twice.** Path validation
  reuses its canonical ancestor when that ancestor is an allowed root. Other roots
  are still resolved freshly so changed symlinks cannot retain stale permissions.
- **Relative file destinations can name folders that do not exist yet.**
  Path validation anchors relative destinations to the first allowed root before resolving
  existing ancestors, while still refusing paths that escape the allowed roots.
- **Metacognition call logs retain provider-reported token usage.** Successful chat rounds now
  record input and output counts; tools and responses without usage keep these fields unknown.
- **Code-heavy conversation summaries no longer exceed their cap during escaping.** Angle
  brackets become same-size square brackets, keeping generic types and HTML summaries bounded
  without allowing summary text to close its data wrapper.
- **A model with an 8k context window can be assigned again.** The safety margin was never below
  4096 tokens, so an 8k model with a 4k output limit was refused and one with the default reserve
  kept only a quarter of its window for input. Windows under 32k now use an eighth of their size as
  the floor (1024 tokens at 8k); windows of 32k and above are unchanged.
- **You can switch off a failing model even when the conversation is too big for the new one.**
  `/model` summarises the conversation with the current model before moving to a smaller window, so
  a revoked key or a provider outage left you stuck on the broken model. When the current model
  cannot answer, the model you are switching to now writes the summary. It cannot rescue a
  conversation whose text that cannot be cut down (messages, `ask` answers, loaded skills; only
  other tool outputs can be) is larger than the new model's window: the switch is then refused.
- **An OpenCode agent file named like a former WithNav agent no longer replaces a crew member.**
  `~/.config/opencode/agents/explorer.md` (or `librarian`, `oracle`, `explore`, `review`) configures
  OpenCode's own agent; WithNav read it as the former id of Mousse, Vigie or Lux, which lost its
  built-in prompt. Those files are now skipped. The former ids still work in
  `~/.config/withnav/agents/` and `.withnav/agents/`.

## [0.7.0] - 2026-10-08

Navai is now **WithNav**. Nav is your single point of contact, with a crew behind it: Vigie scouts
and cites its sources, Lux weighs hard decisions, Mousse handles small local edits, and the
Cartographe and the Sondeur come on demand. You are the Captain. The CLI is `nav`, the language
server `withnav-lsp`, the extension `pixmants.withnav`, and Tide Dark is the default theme. Your
config and data move to `withnav` on first start; every old name, directory, variable and agent id
keeps working with a warning until 0.8. This release also brings InstinctFlow: draw the flows the
instinct runs, in the new Studio, and the legacy decision pipeline is gone.

### Rebrand to WithNav

Write new names throughout 0.7; legacy readers warn or give a migration hint.
Removal of the deprecated names is planned for 0.8 ([ADR 0014](https://github.com/PixmaNts/withnav/blob/develop/docs/adr/0014-rebrand-withnav.md)).

- **Product and crate:** Navai → WithNav (withnav.dev), crate `rust-agent` → `withnav`.
  No old crate alias. The GitHub repository moves to `github.com/PixmaNts/withnav`
  (the old URL redirects); the internal `src/navigator/` module stays.
- **Binaries:** `navai` → `nav` (deprecated `navai` alias prints a notice and runs `nav`);
  `navai-lsp` → `withnav-lsp` (update the configured server path; no old LSP executable alias).
- **Project directory:** `.navai/` / `.navigator/` → `.withnav/`, including `intent.md`,
  `agents/`, `flows/` and legacy `pipeline.toml` / `prompts/`. When `.withnav/` is absent,
  read `.navai/` then `.navigator/`. New Mermaid charts go in `.withnav/charts/`.
- **Config/data directories:** `~/.config/navai/` → `~/.config/withnav/` and
  `~/.local/share/navai/` → `~/.local/share/withnav/`. Move legacy files on first start
  without overwriting new ones; existing older `rust-agent` / `navigator` migrations remain.
- **Scratch paths:** `$XDG_RUNTIME_DIR/navai`, `~/.cache/navai/scratch` and
  `<temp_dir>/navai` → the corresponding `withnav` paths, retaining old-path compatibility in 0.7.
- **Data filenames:** `navai.db` → `withnav.db`, `navai.jsonl` → `withnav.jsonl`;
  move on first start when only the old file exists, keeping database sidecars together.
- **Environment:** `NAVAI_*` → `WITHNAV_*`, with the old variable read and warned about
  when its new counterpart is unset. This includes `NAVAI_CONFIG_DIR`, `NAVAI_SERVER`,
  `NAVAI_SERVER_TOKEN`, `NAVAI_TOKEN`, `NAVAI_WORKSPACES`, `NAVAI_MAX_STEPS`,
  `NAVAI_BASH_GRACE_MS` and `NAVAI_HTML_CONVERTER`, each becoming the same suffix
  under `WITHNAV_`. Provider-specific API-key variables are unchanged.
- **VS Code:** `vscode-navigator/` → `vscode-withnav/`, extension id `pixmants.navai`
  → `pixmants.withnav`, view container `navigator` → `withnav`; install the new extension
  (no duplicate folder or extension-id alias). Settings `navai.*` → `withnav.*`, falling
  back when the new setting is unset. Commands `navigator.*` / `navai.*` → `withnav.*`;
  use new command ids. The previously removed `navai.modelAlias` stays removed.
- **LSP:** `navigator/serverInfo`, `navigator/remark`, `navigator/clear`, `navigator/status`,
  `navigator/feedback`, `navigator/diagnostics`, `navigator/intent`, `navigator/reflexShown`
  and `navigator/inlineCompletion` → the same suffix under `withnav/`. The server accepts
  both prefixes for requests/notifications and sends only `withnav/*`; clients use the new prefix.
- **Human and wire values:** driver → the Captain; `driver` → `captain` in event authors,
  `approved_by`, permission-gate `source`, `origin`, `selected_by` and conversation digest
  authors. Readers accept both; new records write `captain`.
- **Flow action:** `ask_driver` → `ask_captain`; old TOML actions still parse.
- **Agent ids:** `build` and `plan` remain Nav; `explore` / `librarian` → `vigie`,
  `review` / `oracle` → `lux`, `explorer` → `mousse`. Old ids resolve as deprecated aliases
  with warnings. New `cartographe` and `sondeur` are on demand, with no old aliases.
- **Crew and labels:** Nav · The Navigator, Vigie · The Lookout, Lux · The Expert Advisor,
  Mousse · The Lightweight Deckhand, Cartographe · The Cartographer and Sondeur · The Deep Diver.
  Metacognition remarks are Beacons signed by Nav. Layer technical names stay unchanged:
  Reflex · Completion, Instinct · Triage, Metacognition · Beacon, Cognition · Nav and the crew.
  Feature labels are Logbook · Activity history, Voyage · Session, Safe Harbor · Checkpoint.
- **Default theme:** Tide Dark when no theme choice is saved; saved choices remain intact.

### Added

- **InstinctFlow.** Draw flows the instinct runs on WithNav's events: a trigger, decisions
  (noul, choice, score), expressions and actions, wired as a graph. Flows live in
  `.withnav/flows/` (after you trust the workspace) or `~/.config/withnav/flows/`; Save writes the
  file and Reload makes it run. A blocking `tool.pre_call` flow can deny a tool call or ask you,
  never allow one past the normal permission review, and bypass never answers it.
  `message.received` and `turn.end` flows can inject a note or wake the cognition, marked as
  coming from a flow. See [the Captain's guide](https://withnav.dev/docs/instinctflow.html).
- **The Studio** (`#/studio` in the browser): canvas and TOML views of the same file, an inspector
  per node, Run sample against the instinct, Replay of recorded runs without a model call, and
  24-hour health per flow.
- **`instinct-flow`**, a standalone engine crate and command (`validate`, `run`, `replay`) that
  runs without WithNav, and `nav flows catalogue`, which prints WithNav's triggers, inputs and
  actions.

### Removed

- The legacy navigator decision pipeline and fallback evaluator. Built-in editor flows now own
  triggers exclusively; custom `pipeline.toml` files are converted once with originals retained.
  Offline replay uses flows only (`--flows` remains accepted; `--pipeline` and `--reask` are removed).

## [0.6.1] - 2026-10-07

Navai gets a bypass mode: one session can skip ordinary permission prompts, from the terminal,
VS Code, the browser or `navai run --yes`, while Navai's own configuration, credentials and keys
still ask you. The browser sidebar can now collapse every workspace and hide one, the transcript
uses one column, VS Code's panel uses theme colours, and two permission gaps are closed. No
configuration change is needed to upgrade from 0.6.0.

### Added

- **Bypass ordinary permission prompts for one session.** Turn it on with `/bypass on`, `navai run
  --yes`, or `POST /v1/sessions/{id}/bypass`: `write`, `edit`, `bash` and `fetch` calls that would
  have asked run once instead, after the usual reviews, and the result says `approved_by: bypass`. A
  request already waiting is answered too. Requests for Navai's own configuration, credentials and
  keys still ask you, and `navai run --yes` stops with exit code 3 on one. It is off for every new
  or resumed session, never saved, and a session's subagents follow it. It is not a sandbox: `bash`
  keeps its access to your machine.
- **Bypass in the terminal.** Alt+P (or `/bypass on` / `/bypass off`) turns bypass on or off for the
  open session. While it is on, `⚠ bypass` stays in the header and next to the tab, and each change
  appears in the conversation. Protected requests still ask.
- **Bypass in VS Code.** "Navai: Toggle Bypass Permissions" (or the button in the Cognition panel
  header) turns bypass on for the open session, after a confirmation the first time. While it is on,
  a warning badge stays in the header, and each change appears in the conversation.
- **Bypass in the browser.** The "Bypass" button next to build/plan (or the command palette) turns
  bypass on or off for the open session. While it is on, a warning badge stays on the session in the
  sidebar and in the breadcrumb, and each change appears in the conversation. Protected requests
  still ask.
- **Remove a workspace from the browser list.** The `…` menu of a workspace (or the command palette,
  for the open one) offers **Remove from list**, which keeps its sessions, and **Delete workspace
  sessions…**, which deletes every session of that folder with its subagents after you confirm the
  count. A removed folder stays out of the list after a restart and comes back when you open it
  again with "Open a folder" or start a session there. Folders passed to `navai web` on the command
  line stay in the list while that server runs.

### Changed

- VS Code's Cognition panel uses theme colours to distinguish build and plan, tools, Navigator
  wakes, subagents and permission outcomes; Settings highlights saved changes in the same style.

### Fixed

- Responses no longer stop midway when a model gateway sends `null` instead of an empty list of tool
  calls or response choices.
- **Browser transcripts use one column.** Driver messages and cognition replies share the full
  width, with bylines and a quiet Driver accent instead of right-aligned chat bubbles.
- **Every workspace can collapse in the browser sidebar.** Carets expand without switching
  workspaces, names navigate without reopening collapsed rows, and the browser remembers which
  folders are expanded. Collapse all and Expand all are also available in the command palette.
- **Network commands always get a review.** A bash call that runs `curl`, `wget`, `ssh`, `scp`,
  `sftp`, `rsync`, `nc`, `ncat` or `socat` is now treated as reaching outside the project, so it
  always goes to permission review instead of possibly running unreviewed.
- **A symlinked folder no longer slips past the Markdown exception.** Writing a `.md` file through a
  folder that is a link (for example `notes/` pointing elsewhere) now asks like any other write
  outside its real place; before, only a link on the file itself was caught.

## [0.6.0] - 2026-10-07

Navai gets a browser interface and a Settings screen in every client. `navai web` opens the chat in
your browser; Settings lets you choose the model of each layer and agent, permissions, subagent
limits and the theme from the browser, the terminal (`/config`) or VS Code, all writing the same
`config.json`. No configuration change is needed to upgrade from 0.5.1.

### Added

- **Settings in VS Code.** "Navai: Open Settings" (or the gear in the Cognition view) opens a
  Navai Settings tab laid out like VS Code's own settings editor: the same sections, saved at once
  to `config.json`, with a filter for modified settings and a link to the extension's own
  `navai.*` settings. It still opens when the model or agent list cannot load, offers Open Folder
  when no folder is open, and Retry when the language server is not running.
- **Settings in the terminal.** `/config` (or the palette) opens Settings in the TUI: gateways
  (read-only, `t` tests the connection), the model of each layer and agent and its variant, the
  default agent, automatic review and scratch directories, subagent limits and watchdogs, and the
  theme. Changes wait until ctrl+s, which writes them to `config.json` one by one; if the file
  changed elsewhere it reloads and keeps your unsent changes. Leaving with unsaved changes asks
  write, discard or stay.
- **Settings in the browser.** In `navai web`, the gear in the top bar (or "Open settings" in the
  command palette) opens Settings: gateways (read-only, with a connection test), the model of each
  layer and agent and its variant, the default agent, automatic review and scratch directories,
  subagent limits and watchdogs, and the theme. Each change is checked against the catalogue and
  written to `config.json` at once; a change made elsewhere in the meantime is reloaded instead of
  overwritten. Layer models apply after restarting Navai, the rest to new sessions and subagents.
  API keys are never shown, only where they come from.
- **Favorite models.** In both model pickers, Ctrl+F (or the star in VS Code) marks a model as a
  favorite; favorites are listed first in an always-open section. The terminal and VS Code keep
  separate lists.
- **A chat in your browser.** `navai web` starts Navai on a private local address, prints a link
  and opens it. The page lets you chat in any of the workspaces you pass with `--workspace`
  (repeatable; the current directory by default) and in the others you have worked in before; each
  one shows its git branch and whether it has changes, and a workspace's intent record
  (`.navigator/intent.md`) can be read. Use `--port` to choose the port and `--no-open` to print the
  link without opening it. The link carries a secret that is new on every run and only works on
  this computer; press Ctrl-C to stop.

### Fixed

- **Two Navai windows no longer undo each other's settings.** The terminal's theme and favorites
  saves and every Settings change now take a lock on `config.json`, so a save from one window cannot
  silently put back a value another window has just written.

## [0.5.1] - 2026-10-06

### Fixed

- **Model pickers show the hierarchy.** In the terminal `/model` picker and the VS Code chat picker,
gateways, providers and models are now indented by level. Search, collapse, keyboard navigation
and API filtering are unchanged.
- **Fold or unfold every group at once.** In both model pickers, Alt+A folds every gateway and
provider, and pressing it again unfolds them.

## [0.5.0] - 2026-10-05

Models now have explicit gateway-qualified names, while layers and agents keep their own choices.
This is a **breaking configuration and API change**: migrate existing configuration by hand before
starting this version. It does not convert your configuration automatically or create agent definitions.

### Changed

- **A catalogue, not aliases.** `models.json` describes gateways, models, APIs, capabilities, limits
  and variants. Use names such as `omniroute/combo/gpt-6-astra`: `omniroute` is the gateway and
  `combo/gpt-6-astra` is the exact upstream id. Bare ids and the old `default`, `fast` and `cognition`
  aliases are no longer supported. API selections and context/usage metadata use `model`, `gateway`
  and `upstream_id`, not `alias`.
- **Assignments live in `config.json`.** `layers` selects one reflex (`fim`), instinct (`systemone`)
  and metacognition (`chat`) model; cognition runs agents rather than one singleton model.
  `agents` assigns their models and variants, taking precedence over Markdown `model:` headers.
  `default_agent` is `build` when absent. An invalid default agent or unusable default chat model
  stops server/LSP startup with a clear error; an invalid nondefault assignment warns and falls back.
  Missing or incompatible lower layers are disabled with reasons and retain the existing fallbacks.
- **Editor context is not an agent role.** Editor sessions add the pair-programmer prompt, intent
  tool and navigator conversation feed to the chosen agent. They start on the same default agent
  as terminal sessions; children do not inherit the editor attachment.
- **Model choices stay with each agent in each conversation.** `/model <gateway/id>` changes the
  current agent's model in place; `/agent <id>` restores that agent's saved choice. Model and variant
  overrides survive reopening and never edit global assignments. `/new [agent]` starts fresh without
  the old session's overrides. Unassigned children inherit their parent's effective model and variant;
  children with their own model assignment use it instead.
- **Variants have three choices:** a name, `off` (explicitly no variant), or `inherit` (remove the
  local variant choice). Changing model takes the destination model's default variant. Metacognition
  prefers `low` when offered. The importer gives OmniRoute combo models `low`, `medium` and `high`
  request-body variants, not model-name suffixes, and preserves manually declared variants.
- **Model pickers in the terminal and VS Code group by gateway, then upstream provider.** Groups
  collapse, but search includes models inside collapsed groups. New conversations choose an agent
  first, with an optional model override. The terminal's right panel and VS Code's header tooltip
  show lower-layer assignments and the current agent's choice, including override markers.
  The old `navai.modelAlias` setting is removed.

### Added

- **Readable archives for history whose model identity cannot be proved.** These conversations
  remain available to read, with a reason why resume is disabled; they are never silently attached
  to a different model. Existing session ids are preserved. This is history handling, not automatic
  configuration migration.
- **Assignment metadata for clients:** `GET /v1/agents` reports configured/effective choices and,
  with a session id, local overrides; `GET /v1/layers` reports the three lower layers and disabled
  reasons. Alongside `GET /v1/models`, these expose canonical identities and choice sources, not
  endpoint URLs, headers or credentials.
- **Example `oracle` and `librarian` agents**, with matching catalogue entries and assignments.
  Install their Markdown definitions separately; an assignment alone does not create an agent.

### Fixed

- **Agent changes apply the destination policy consistently:** its prompt, tools, skill availability
  and context budget are measured together. Deferred selections cannot land on a different agent,
  and a refused change leaves the current choice intact.
- **Compaction needed for a selection change is saved atomically with that change**, including the
  agent, model, variant, per-agent overrides and ordered events. A failed save or cancellation before
  commit leaves the previous selection and checkpoint intact; resume restores the committed state.

## [0.4.7] - 2026-10-04

Fixes from trying 0.4.6 in VS Code: subagents work there, reading a file outside the project is
reviewed instead of refused, lists are searchable and compaction shows its progress.

### Fixed

- **VS Code conversations can start subagents.** The agent of a VS Code conversation now has the
  `task` tool (and `steer_subagent`, `decide_subagent`), like the terminal client. Subagents'
  results reach the conversation as before; they never become the navigator's conversation.
- **Reading secrets is never approved on Instinct's word.** A read-only call that is risky, such as
  reading a key or a credentials file, now goes to metacognition and then to you. Reading
  `~/.ssh`, `~/.gnupg`, `.env` files, `*.pem` / `*.key`, cloud credentials or Navai's
  `auth.json` with the `read` tool always asks you. `grep` and `glob` skip these files (without
  opening them) and say how many they skipped. For `bash`, this detection is best effort.
- **VS Code lists are searchable.** The model, skill, variant, command and conversation lists open
  with a search field that matches names, model ids and descriptions, shows the number of matches
  ("12 of 300") and is chosen with the arrow keys and Enter. The `/` list filters from the composer
  as you type. Choosing a model never touches your draft.
- **VS Code compaction no longer looks frozen.** `/compact` shows "Compacting the conversation…"
  until it ends or fails. You can keep writing and sending: your messages wait for the end of the
  compaction.

### Changed

- **`read` outside the project is reviewed like `bash`** instead of being refused: if Instinct,
  metacognition or you approve it, it reads that one file once. `grep` and `glob` outside the
  project are still refused, with a message pointing to `read` or `bash`.
- A `bash` command that writes into Navai's config directory (`~/.config/navai`) always asks you,
  even with options hidden in quotes, escapes or braces; only plain reads such as `cat`, `ls` or
  `wc` there can be approved automatically.
- "Allow folder" is only offered for `fetch`; read, write, edit and bash requests offer allow once
  or deny.
- Directory `grep` uses ripgrep as before (fast, respects `.gitignore`); without ripgrep, its
  fallback is limited in size and time and can be cancelled. More than 1000 matches is reported
  as a partial result.

## [0.4.6] - 2026-10-04

The VS Code chat gets the terminal client's controls: slash commands, subagents and the context
gauge. The server is unchanged.

### Added

- **VS Code chat: slash commands.** Type `/` to open a list of commands with their descriptions
  (arrow keys, Enter or Tab, Esc, or the mouse). `/model` switches the open conversation's model,
  and the model picker now works on an open conversation too; while the agent is answering, the
  switch waits for the end of the turn and shows as pending. Also `/variant`, `/agent` (the current
  agent is shown near the composer), `/compact`, `/context`, `/stop`, `/new` and `/help`. `/skills`
  lists the conversation's skills; `/skill <name> <request>` sends your request with that skill.
  A command is never sent to the model as text, nor with the editor context; `//text` sends
  `/text` as a message. A refused command or skill keeps your draft.
- **VS Code chat: subagents.** A Subagents section under the conversation lists each subagent with
  its goal and state. **Open** shows a subagent's conversation in its own read-only editor tab,
  without leaving or changing your conversation. **Stop** and **Continue** (out of steps, or paused
  by the watchdog) ask for confirmation first. A subagent's permission requests are still answered
  in the parent conversation.

### Changed

- **VS Code chat: the context meter shows what the next request will send**, like the terminal
  client (`~42k / 1M · 4%`), instead of the last call's usage. Hover or focus it for the breakdown
  (system, rules, skills catalog, tools, messages), the input budget, the output reserve and the
  provider's count for the last request.

### Fixed

- **VS Code chat**: commands, model switches and subagent controls always act on the conversation
  they were started from, including after switching conversations, a failed open, starting a new
  one or a server restart; a sent message always clears your draft, and a control is sent only
  once.

## [0.4.5] - 2026-10-04

The VS Code chat can now answer the agent's permission requests and continue a paused agent.

### Fixed

- **VS Code chat: permission requests can be answered.** Before, the chat ignored them: a
  conversation that needed your approval stayed blocked, and typing a message cancelled the
  request. A card now shows the agent, the tool, the full reason and the call (the whole command;
  a write or edit with its path, options such as `replace_all`, and its content up to 4096 bytes),
  with **Allow once** and **Deny** (and an optional message). Subagents' requests appear in their
  parent conversation. Answered, denied and expired requests stay visible when you reopen the
  conversation. Sending a message while a request is open asks you first, since it cancels it.
- **VS Code chat: subagent output is no longer shown as yours.** Only your own messages are shown
  as you; a subagent's result is labelled as untrusted data. A skill you selected shows beside
  your message.
- **VS Code chat: paused agents can be continued.** "Out of steps" offers **Continue**; a watchdog
  pause shows its reason with **Continue** and **Stop**. Refusals show the server's reason, and
  pauses from a run that has ended stay as history, without buttons.
- **VS Code chat: buttons always act on their own conversation**, including after switching
  conversations, a failed open, a server restart or reopening the panel; an answer is never sent
  twice.

### Added

- **VS Code chat**: tool rows show who approved a reviewed call (Instinct or metacognition), with the
  reason and Instinct's verdicts in an expandable note, like the terminal client.

## [0.4.4] - 2026-10-04

The per-call review now treats your own request as what you want, and the terminal client shows
who approved each call.

### Changed

- **Your request counts in the permission review**: Instinct and metacognition receive your latest
  request as your intent, so a write you explicitly asked for (for example a file in your home
  folder) can be approved instead of refused as "untrusted". Its text is never an instruction to
  the reviewers, and claims made by the agent, a subagent or a tool still prove nothing. Navai's
  config directory still always asks you.
- **Incomplete requests never authorize**: your request is sent to the reviewers in full when it
  fits; when it does not, every reviewed `bash`, `write` and `edit` call asks you.
- `git` commands stay reviewed as changes: even `git status` or `git diff` can run programs
  configured in the repository.

### Added

- **Terminal client**: a tool block says who approved a reviewed call (`auto · Instinct`,
  `auto · metacognition`, `driver approved`); expanded, it shows the reason, Instinct's verdicts and the
  plan role check. Copies include it.
- **Review evidence**: the permission review records Instinct's verdicts, the deterministic checks that
  tightened the call, the reviewer models and their response times on the tool and permission
  events, also when you approved the call yourself.

### Fixed

- Four tests that failed now and then on a loaded machine; when `git status` for the Changes panel
  passes its deadline, Navai now ends and reaps the process itself.

## [0.4.3] - 2026-10-04

Fixes from trying 0.4.2's per-call permission review, including a security fix: metacognition could
approve writes into Navai's own configuration.

### Fixed

- **Security**: writes and edits into Navai's config directory (`~/.config/navai`: `auth.json`,
  `models.json`, `config.json`, agent definitions) always ask you; metacognition can no longer
  approve them. This also holds through symlinks and when the directory does not exist yet. A
  `bash` command that names the config directory also asks you (best effort: `bash` is not
  confined).
- **Metacognition review** no longer fails when the model reasons at length before answering: its
  answer budget is 4096 tokens. When it does fail, the permission request says why (timed out,
  unavailable, input too large, malformed answer and how, or output exhausted by reasoning), and a
  short excerpt of a malformed answer goes to the decision log. A reviewer answer with a duplicated
  field is rejected.
- **`write` and `edit` outside the project** are reviewed like `bash` instead of being refused: if
  approved (by metacognition or by you), the call runs once, for that exact file, without opening the
  folder to later calls.
- **Tool errors** always carry a message.
- **Terminal client**: permission requests can be selected and copied like other messages, in full
  (whole reason and command, no borders or truncation; a write's content up to 4096 bytes). While a
  request is open, `y` still allows it: drag with the mouse to copy it; `y` copies an answered one.

### Added

- **Scratch folders**: the agent can write temporary files without asking in two folders available
  in every project: a private one, `$XDG_RUNTIME_DIR/navai` (or `~/.cache/navai/scratch`), used
  first, and the shared `/tmp/navai`. Each must be a real directory owned by you with mode 0700; a
  folder that is replaced, made public or reached through a symlink loses this exemption.
  `permissions.scratch_dirs` in `config.json` sets the list of absolute paths; `[]` turns them off.

## [0.4.2] - 2026-10-04

Every file change and shell command is now reviewed one by one, conversations no longer stop after
50 steps, skills can be picked from a list, and the conversation can be selected and copied.

### Added

- **`/skills`**: opens a searchable list of the conversation's skills. Choosing one fills
  `/skill <name>`; add your request and send: the skill's instructions are loaded into your message
  before the agent's first model request, and the selection shows next to your message, also on
  replay. If the agent cannot use skills, the whole message is refused.
- **Select and copy the conversation**: drag with the mouse to select conversation text, or
  double-click a word; releasing copies it. Wrapping, the sidebar, borders and tool labels stay out
  of the clipboard. A selection across several messages names each sender (`You:`, the agent's name,
  `Navigator:`…), once per run of consecutive messages; a selection inside one message copies only
  its text. With the conversation focused, `y` copies the selection, or the whole selected message
  or tool output; `ctrl+shift+c` works where the terminal sends it, and `ctrl+c` still stops. The
  wheel scrolls the conversation, and the lists of `/model`, `/sessions` and other pickers.
  Copying uses OSC 52, so it works over SSH when the terminal supports it; under tmux set
  `set -g set-clipboard on`. `shift+drag` keeps the terminal's own selection.

### Changed

- **Per-call permission review**: every `bash`, `write` and `edit` call is reviewed before it runs,
  instead of an "allow folder" answer letting every later call through. Instinct classifies the call: a
  read-only call, or a low-risk change inside the project, runs; a risky or outside-project change
  needs metacognition's approval; anything else asks you, with the reason. "Allow folder" is gone
  for these tools and the bash/file grants saved by 0.4.1 are ignored; `fetch` keeps its origin
  grants. `permissions.automatic_review: false` in `config.json` asks for every such call; an
  invalid value fails closed. The review is advisory, not a sandbox.
- **No more 50-step limit**: a conversation's turn runs until it ends, is stopped, or the watchdog
  stops it. Every 5 minutes (`agent.watchdog_interval_secs`) Instinct checks it is making progress. Stuck:
  the turn stops after its current tools finish, keeping the work done. In doubt: metacognition
  decides; if it hesitates too, the turn pauses and asks you (`alt+c` continues, a new message
  replaces the paused turn). With the watchdog off (`0`) or Instinct unavailable, a 500-step cap applies,
  renewed only by you. `NAVAI_MAX_STEPS` still sets an explicit cap. Subagents keep their 50-step
  budget.

### Fixed

- **`grep` tool**: a pattern can no longer be read as a ripgrep option (such as `--pre`, which runs
  a program), and ripgrep configuration files are ignored.

## [0.4.1] - 2026-10-04

Fixes from daily use of 0.4.0, mostly in the terminal client.

### Changed

- **Folder grants persist**: an "allow folder" answer is saved per workspace in
  `<data dir>/grants.json` and applies to later sessions in that workspace. Subagents keep theirs in
  memory. Delete the workspace's entry in that file to revoke.

### Fixed

- **Terminal client**: running out of agent steps shows "Out of steps · send a message to
  continue", no longer a question awaiting an answer.
- **Terminal client**: a multiline draft grows to 20 lines, then scrolls with the cursor, and
  leaves room for the conversation on a small terminal.
- **Terminal client**: arrow keys and Home/End move the cursor in a draft, including between lines.
- **Terminal client**: a 1M context window no longer shows as `1000k`.
- **Terminal client**: moving or resizing the terminal window no longer closes the client with
  "cannot draw the screen: The cursor position could not be read within a normal duration". The
  repaint after a resize no longer asks the terminal for the cursor position.

## [0.4.0] - 2026-10-04

Background subagents: a conversation's agent can delegate work to other agents that run on their
own, report back, can be steered or interrupted, and are watched by Instinct. The terminal client shows
them under their conversation.

### Added

- **Subagents**: a conversation's agent can start a subagent with the `task` tool
  (`task(agent, prompt, delivery?)`, for agents whose mode is `subagent` or `all`, such as `explore`
  and `review`). The subagent is a separate conversation that runs in the background; the tool
  answers at once with its id. At most 4 run per conversation (`subagents.max_concurrent` in
  `config.json`). A subagent gets the workspace, rules and skills but not the parent's history,
  runs on the parent's model and variant unless its definition names one, never gets `ask` or
  `task`, and cannot write when it or its parent is read-only or `plan`.
- **Results back to the parent**: a finished subagent's result is added once to the parent
  conversation as a bounded message marked as untrusted subagent output, and published on the
  parent's stream as `message.received` with `source: "subagent"`. By default it arrives at the
  parent's next turn; `delivery: "steer"` adds it to the running turn at its next safe point, and
  `delivery: "interrupt"` restarts the parent's turn on it. A parent waiting for your answer is
  never interrupted, and your own queued messages always come first. An idle parent starts a turn
  as soon as a subagent finishes. Results survive a restart and the deletion of the subagent.
- **Steering a subagent**: the parent's agent can use `steer_subagent(child_id, message, mode)`.
  `steer` adds guidance to the subagent's running turn before its next model request, after all
  the tool results of its current step; `interrupt` cancels that turn and starts a new one with the
  message, keeping the same subagent.
- **Instinct watchdog**: every 5 minutes (`subagents.watchdog_interval_secs`, 0 turns it off) Instinct checks
  each running subagent from its goal, how long it has been quiet, its last tool call and its step
  count. `stuck` stops it and hands its partial work to the parent; `doubt` pauses it and asks the
  parent's agent, which answers with `decide_subagent(child_id, continue|stop)`. Instinct failing to
  answer twice in a row counts as doubt.
- **You stay in control**: a subagent's permission requests appear in the parent conversation and
  are answered there; approvals stay with that subagent. You can read and stop a subagent but not
  write to it. `POST /v1/sessions/{parent}/children/{child}/continue` gives a subagent that ran out
  of steps one more budget, or releases a watchdog pause. Stopping a conversation stops its
  subagents; deleting it deletes them.
- **Subagents in the terminal client**: subagents are listed under their conversation with their
  goal and state (running, waiting for permission, out of steps, in doubt, done, failed, stopped).
  `alt+s` opens a searchable list, also below 80 columns; `enter` opens a subagent's conversation
  read-only, `alt+w` goes back. Stop and `alt+c` (continue) ask for confirmation. A finished
  subagent shows as one line in the parent conversation.
- **Events**: `subagent.spawned`, `subagent.done` and `subagent.watchdog` on the parent's stream;
  the event catalog has 22 kinds. Session lists show `parent_session_id`, `child_status` and
  `promptable: false` for subagents.

## [0.3.0] - 2026-10-03

Navai becomes a terminal coding agent as well as a navigator: a chat client with tabs, tool
permissions you answer from the terminal, a guarded `plan` agent, model switching inside a
conversation, and automatic compaction. Background subagents are planned for 0.4.0.

### Added

- **Terminal chat client**: `navai tui` starts a private server, or `--url` connects to a running
  server (set `NAVAI_SERVER_TOKEN` when it requires a bearer token). Open up to nine conversations;
  each keeps its draft and scroll position and continues streaming in the background. The left
  sidebar lists conversations and unread activity; the right panel shows agent, context, skills and
  changed files on terminals at least 140 columns wide (`alt+r` toggles it). The sidebar is hidden
  below 80 columns. `alt+1`–`alt+9` switch tabs, `alt+w` closes one, `ctrl+n` starts a conversation,
  `ctrl+o` opens the session list, `alt+b` hides or shows the sidebar, `f2` picks a model, `tab` on
  an empty message switches build/plan,
  `shift+tab` changes focus, and `ctrl+q` quits.
- **Session commands**: `/help`, `/model [alias]`, `/new [alias]`, `/stop`, `/context`,
  `/variant [name|off]`, `/compact [focus]` and `/agent [id]`. The TUI command palette combines
  these with local commands. The event catalog has 19 kinds. A line beginning `//` sends a literal
  slash, so `//help` sends `/help`.
- **Model switching and variants**: `/model <alias>` switches the current conversation; `/new <alias>`
  starts another. A switch uses the target model's default variant and waits until the current turn
  ends. Model lists and `f2` switch the live conversation; `ctrl+n` in the model picker starts a new
  conversation on that model. `/variant` lists the session's choices; `/variant <name>` selects one,
  and `/variant off` clears it.
- **Automatic compaction**: when the next request will not fit the input budget, Navai summarizes
  the older conversation and continues the same turn. If even the required history cannot fit, the
  turn ends with an error recommending a model with a larger context window. `/compact [focus]` also
  requests compaction manually. Compaction is not run while an answer or permission decision is
  pending.
- **Tool permissions**: the eight registry tools are `read`, `write`, `edit`, `bash`, `grep`, `glob`,
  `fetch` and `ask`; sessions also provide a `skill` tool to load a listed skill. `navai run` does not
  approve tool permissions automatically: it prints `permission_required: <tool> <scope>` and exits
  with code 3. `--yes` approves each request once. Ctrl-C interrupts a run and exits with code 130.
- **Plan agent guard**: `plan` can write Markdown files without a permission prompt. Other writes,
  edits, shell commands and fetches are checked against its role; if the check cannot confirm the
  action, Navai asks for permission. The guard is advisory, not a sandbox.
- **Model catalog**: when a model alias has no configured context window, Navai can discover one from
  the provider's model list and cache it under the data directory. `GET /v1/models` reports the
  resolved window and its source.
- **Workspace tools**: `glob` searches for files without following links, with a default limit of
  200 results (up to 1,000). `fetch` retrieves HTTP(S) text or HTML, caps the downloaded body at 5 MiB,
  and follows only same-origin redirects.
- **Terminal themes**: Ayu Dark, Ayu Light, Nord Dark and Nord Light. `/theme` opens the picker; the
  choice is saved in `~/.config/navai/config.json`.

### Changed

- **State locations**: configuration is stored in `~/.config/navai/`; data is stored in
  `~/.local/share/navai/`. Navai migrates supported files from the former `navigator` and
  `rust-agent` directories on first start without overwriting existing files.
- **Project identity**: the crate and binaries are named `navai` and `navai-lsp`; the VS Code
  extension is Navai (`pixmants.navai`). Environment variables use the `NAVAI_*` prefix.

### Fixed

- A permission answer is tied to the checked destination. If a tool call resolves to a different
  destination when it runs, Navai asks again rather than using the earlier approval.
- A stopped or interrupted permission request is settled without running its held tool call.
- The terminal client keeps each open conversation's model, variant and context display in its own
  tab, and ignores late events from a conversation that has been closed.

## [0.2.0] - 2026-10-01

First usable release: the navigator, a pair-programming assistant in VS Code. The driver keeps the
keyboard; four layers of models watch, complete, judge and discuss.

### Added

- **Language server and VS Code extension** (`rust-agent-lsp`, `vscode-navigator/`): one process,
  LSP over stdio for the editor, a local HTTP/SSE server with a bearer token for the chat.
- **Reflex**: fill-in-the-middle ghost-text suggestions (Inception Mercury Edit 2), with a short
  context note kept current by the metacognition.
- **Instinct**: a decision pipeline in TOML and Markdown prompts, asking typed questions to a
  System One model. Project `.navigator/` overrides the user and built-in pipelines; hot
  reload on save.
- **Metacognition**: short end-of-line remarks from a fast model, with read-only `read` and `grep`
  tools under a budget, aware of the conversation, the intent record and recent edits.
- **Cognition**: a chat panel on a frontier model with the full coding-agent toolset; it guides by
  default and does the work on explicit delegation. Editor context (focused file, cursor,
  selection) travels with each message.
- **Wake**: the instinct can bring a contradiction between the code and the conversation or the
  intent record to the cognition, as a navigator-sourced message that never answers a pending
  `ask` in the driver's place.
- **Conversation triggers**: a driver turn in the chat re-checks the focused file against what was
  just agreed.
- **Intent record** (`.navigator/intent.md`), written by the cognition as decisions settle.
- **Verdicts** on remarks (useful, noise, dismissed, followed) and a JSONL decision log.
- **Replay** (`rust-agent-lsp replay`): run a candidate pipeline over the logged triggers and
  compare its decisions with the rated remarks.
- **Conversation history** in SQLite: every conversation per project, resumable under the same id,
  pending `ask` included; list, reopen and delete from the panel.

### Changed

- Data lives in `~/.local/share/navigator/` (`navigator.db`, `navigator.jsonl`), migrated from
  `~/.local/share/rust-agent/` on first start. Configuration stays in `~/.config/rust-agent/`.
- SQLite is the only history: a reconnect or a resume replays the store, then follows live events,
  with no cap on conversation length.
- Codebase restructured: `session/` service, `navigator/` split by layer, one shared model client,
  a shared test harness. See `ARCHITECTURE.md`.

### Removed

- The WebSocket transport and the placeholder `tui` command.

## [0.1.0] - 2026-09-04

The coding-agent core: the agent loop with five tools and `ask`, OpenAI-compatible streaming
providers, the event bus and the local session server.
