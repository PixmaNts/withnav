# Add a page of your own: extensions

An extension adds a page to Bosco, a card on Aujourd’hui (Today), or both: a budget from your statements, a list of plants, a follow-up. You describe it in your own words, the Coordinateur (Coordinator) writes and tries it, you approve it.

## Ask

1. Open a conversation with the Coordinateur.
2. Say what you want to see and from what. Attach a real file if one is needed:

   > I would like a budget page. Every month I give you my account statement, and I see my spending by category. Here is November.

3. Answer its questions, if it has any.

It looks at your files and at the useful sites, writes the extension, then tries it. This may take a few minutes. **Nothing is in service during that time.**

Before you approve, it has to ask you, each time:

- to reach a device of your network;
- to present one of your secrets;
- to put into the extension an MCP tool that may act. The question names the server, the tool and the extension. No trial uses it.

A trial that holds your data reaches only what you already approved. A new address is tried apart, on an empty page. As soon as a tried button read something private (with one of your secrets, through an MCP tool or on a machine), the trial counts as holding your data, until it is begun again.

## Read the card and approve

The card shows on Aujourd’hui and on Telegram. If your data could leave your home, it says so first. Then it holds:

- what you will see, computed from your real data. If an address is not approved yet, a second page shows it, without your data;
- a figure to compare with what you already know, such as your bank’s own total. The Coordinateur chooses the line, Bosco checks that the page shows it with exactly this amount;
- what the extension may do, in sentences written by Bosco. Everything else is refused to it.

**Compare the figure before you approve.** If it is wrong, tell the Coordinateur: a new card replaces the first.

Three answers are possible the first time:

- « Approuver, avec les données déjà lues » (approve, with the data already read): you need not give your files again. The card warns you when the Coordinateur typed a part of this data itself;
- « Approuver, sans les données déjà lues » (approve, without the data already read): the page starts without anything the trials read;
- « Refuser » (refuse): nothing changes.

A program may bring starting rows of its own, such as a list of categories. The card then says how many, table by table.

The card waits for seven days. On Telegram, when it is too long for one message, you can only refuse: approve it on the page.

## Use it

The page is among your applications, on the left, or under the « Apps » tab on a phone.

- **Touch** a month, a bar or a coloured line to see its detail. « Retour » (Back) returns to the page.
- **Drop** a file anywhere on the page if it reads any. Only a file you give yourself is read as a file. The same file given twice must not count double: the Coordinateur sees to it, and the card shows its tests.
- **Click** a button: if something is missing, Bosco asks you for it. « Ajouter à mes tâches » (add to my tasks) shows you the title and the due date before it creates the task.

If the extension changed since you opened the page, the button does nothing and Bosco shows « La page a changé » (the page has changed).

Bosco does not keep the file dropped on the page. It keeps what the extension puts in its data from it, and what its buttons answered: both may hold text of the file.

You may also give the file to the Coordinateur, or ask it a question: it opens the extension to answer.

## Your applications

Your pages are gathered in a column on the left, which the button at its top folds to its icons. The theme button can put them in a second bar at the top instead.

« Organiser » (organise) makes folders, renames, empties or deletes them, moves a page into or out of one, and changes the order: by dragging the lines, or with their buttons. Deleting a folder deletes no page. Each page and folder has an icon and a colour: your choice wins over the extension’s, even after a new version; « D’origine » (original) takes it back.

Bosco keeps this arrangement: the same on your computer and on your phone, and in the backups. If two devices change it at once, the second is told and starts again from the present state. A removed page leaves no hole; if it comes back, it finds its place.

A badge counts what the page calls new since your last visit, and a folder adds up its pages, up to « 99+ ». A page that names nothing new has none. Reading it calls no model. It is apart from what waits for you on Aujourd’hui.

## Change it

On the page of an extension, « Modifier avec le Coordinateur » (change with the Coordinator) opens a conversation, on the side when the screen is wide enough, full screen otherwise (on a phone), which names the extension above your message. You can remove that line; nothing is sent before you write.

Tell the Coordinateur what is wrong: “put restaurants apart”. A card shows the difference, and the added rights if there are any.

If installing the new version touches your data, the card says so table by table: the removed rows first, with the first few of them, then the changed and added rows. **Read the removed rows before you approve.** This describes the installation, not what the extension may do later. Nothing is touched before you answer, and a copy of the data as it was is kept.

If your data changed since the card and it is no longer exact, Bosco refuses the approval and does nothing. Ask for a new card.

## Go back, remove, repair

At the bottom of its page, open « Gérer cette extension » (Manage this extension).

- **Y revenir** (go back to it) prepares a card for an earlier version. If that version does not know the present form of the data, the card says what you would lose sight of. Today’s data is set aside, not erased.
- **Retirer cette extension** (remove this extension) prepares a card that asks whether the data is set aside or erased, and says which folder it goes to.
- **Ses données** (its data) downloads as SQLite, or table by table as CSV.

### Data set aside

Administration, « Données de côté » (data set aside), lists the data of removed extensions and the data a return replaced: the extension, the version it came from, the day and time, the size, the rows of each table. You can download it (SQLite, or CSV table by table) or erase it for good, after a confirmation.

« Remettre ces données » (bring this data back) prepares a card, if an extension of the same name is in service. Otherwise ask the Coordinateur to write it again, or go back to a former version Bosco still holds. The card says where this data comes from, whether the program in service is another one and whether it could send it outside, then, table by table, what is replaced. Data set aside by Bosco 0.13.0 has no known origin. Today’s data is set aside in turn, never erased.

- Data of an older shape takes, on a copy, the steps of the version in service. Data of a later shape, or with different steps, is refused.
- If either data changed since the card, the approval is refused.
- Rendez-vous keep their hour and nothing that was waiting is published. What they reported since that data was set aside may be reported again.

You can also ask the Coordinateur to list this data and prepare the card. It can neither erase nor approve.

An extension that no longer works is suspended, and Aujourd’hui says why. The rest of Bosco goes on. Click « Regarder de nouveau » (look again) once the cause is repaired, or ask the Coordinateur.

## Rendez-vous: what runs by itself

An extension may collect something at an hour, each day, each week or every few hours, in your time zone: a morning digest, a weekly summary. You ask the Coordinateur in your own words.

The card then says, in Bosco’s sentences, when it runs, whether a model reads what it collected, which one, and at most how many calls a day. That model has no tool. A tool that acts is never used by a rendez-vous. A new version that adds or changes one shows it as an added right. The Coordinateur may run it once while writing it; the card says what came of it.

On the extension’s page, **Rendez-vous** shows for each one its last run, its next one and what went wrong:

- « Lancer maintenant » (start now) runs it at once. While it runs, the page shows what is already saved: what was just collected appears without waiting for the model;
- « Mettre en pause » (pause) and « Reprendre » (resume). Nothing missed during a pause is run.

If there is nothing new and nothing waiting, no model is called. If Bosco was asleep, one run catches up, not one per missed day. If the model does not answer, or a source is silent, the page says so, and what was collected is offered to the model again at the next scheduled run, even if nothing new came, within the day’s limit. At most fourteen collections wait; past that, the oldest goes and the page says so.

While it is writing the extension, the trials ask a model at most ten times a day; the card says how many trials and requests were made. The card and the page name the model that reads and its provider, as set today: changing a persona’s model asks for no new card. If a new version changes the program a rendez-vous runs, the card says so. A pause also holds for a run a stop left unfinished; only « Lancer maintenant » passes it.

## When it writes to you

A rendez-vous may send you one short message, for example a reminder to note your mood each day at 18:00. The card says so before you approve: when, and at most how often.

- It arrives on Aujourd’hui and, if Telegram is set up with notifications, in your private chat with the bot. It names the extension, and its text is quoted.
- At most one message per run; an unread one is replaced by the next.
- On Telegram, its text goes to Telegram’s servers: at most two an hour for one extension, within your limit per hour, after what Bosco itself has to tell you and never in the last place of the hour, outside quiet hours. A message published while Telegram was not set up, or left waiting for more than a day, stays on Aujourd’hui.
- It no longer leaves if meanwhile you have read it, silenced it or paused the rendez-vous, or another version is in service.
- « Ne plus recevoir ses messages » (stop its messages), under the Telegram message or in « Gérer cette extension », silences it. Its rendez-vous go on.
- On a paused rendez-vous, « Lancer maintenant » updates the page without writing to you.
- If Telegram refuses it or no confirmation comes back, it stays on Aujourd’hui and the extension’s page says so. Bosco does not resend what may have arrived.

## A PDF or another file

Bosco reads no format. An extension can read a PDF or a spreadsheet, at most 10 MB, by handing it to a tool of an MCP server that reads it, declared read-only and granted to the Coordinator. The card says so, in French: « Confie les fichiers que vous lui donnez à l’outil « … » du serveur … ». Before the card, the Coordinator asks whether, for his trials, your files and the data the extension keeps may be handed to that tool. He can use for this every file you have given him, whatever the conversation. Without such a tool, Bosco refuses the file and says that one is needed.

## Buttons that act outside

A button may act with a tool able to act, or send a request of its own to an address the approval card names. It does not send at once. Bosco shows « Envoyer ? » (send?): the extension, the button, the tool or the method and whole address, the names of your secrets that go with it (never their value), and the whole content. Characters that are invisible or reorder the text are written by their code.

- **Envoyer** (send) sends what you read. If what would leave changed meanwhile, or you answer after fifteen minutes or a restart, nothing leaves and Bosco asks again.
- **Ne pas envoyer** (do not send) leaves everything as it was.
- **Ne plus demander** (do not ask again), unticked at first: with « Envoyer », this button then sends without showing anything, whatever the content. It covers this button and this tool, and is kept only if the tool answers. For a request to an address, it covers this button, this method and the address as the card names it: a `*` there covers any one segment, and the query is free. A new version of the extension, or a tool its server declares otherwise, asks again. To take it back: « Administration », « Droits ».

Bosco follows no redirection: it says the address answered with one, and does not claim it was done. A file you give never leaves by such a request. If a secret changes between the question and your answer, Bosco asks again. If an address sends your secret back, the program receives « [secret] » in its place. After a success Bosco gives the number of the answer (200, 202…): it does not claim the thing is done. A trial sends nothing.

One press sends at most one request. If Bosco stops, or the reply is lost or too slow, it shows « Résultat inconnu » (unknown outcome): the request may have been made. Bosco never sends it again by itself: check at the other end before you press again. If the request succeeded and what followed failed, it shows « C’est fait » (done), and says the data was not updated.

## What a persona prepares for it

For work that comes back and needs judgement (a watch, a selection), Bosco puts three things together: a persona that searches and chooses, a workflow that starts it at the hour, and an extension that keeps and shows. The workflow reads from the extension (what was already told, the sources followed) and writes into it. Nothing goes outside through these calls. To search, the persona uses the MCP tools you granted it (a web search, its memory): the workflow names them one by one and its card shows them. It can also read any public web page, if the card says so, and so change its own sources. Once the workflow is approved, « Lancer maintenant » (run now), on its page, tries it without waiting for the hour; the next occurrence is unchanged. Withdrawing one of these grants refuses the next call without stopping the run.

The extension has to open each action to workflows, and you approve the workflow: its card says which extension and which action, and whether it writes. The extension’s page says which workflows read or write in it. If a new version of the extension changes an action, its card names the workflows that will stop working; they are not run blindly and say why. An open page reads itself again when a workflow has written.

## A page of its own

When you need to handle what you read (a slider, a filter, a layout), an extension can bring its own HTML page. Ask the Coordinateur. The card says it first: the page receives the data of the view, even what it does not show, and what you type in it; it could send them elsewhere, which no browser lets anyone prevent entirely. The card shows its HTML, the difference at each change and the whole file.

- The page is only among your applications, never on Aujourd’hui nor in a conversation.
- Bosco writes above it « Page écrite par l’extension « … », version N » and « N’y tapez jamais un mot de passe » (never type a password there), always in sight, and draws a dashed line around it. Everything inside that frame comes from it.
- It only reads. To act, Bosco’s buttons are above it, as always. What you set in it is lost at the next opening.
- « Voir sans mise en page » shows Bosco’s display; « Toujours sans mise en page » keeps that choice for this extension, in this browser.
- If the page draws nothing, has an error or gets stuck, Bosco’s display takes its place. In Firefox and on some phones, a stuck page freezes the whole tab. Firefox on a computer, after a click, shows « Cette page ralentit Firefox » (this page slows Firefox down): « Arrêter » (stop) frees it, and Bosco shows its own display. Else quit the browser and open it again: closing the tab may not be enough.

## What it does not do yet

- It sends nothing by itself: not when a page is shown, not at a rendez-vous, not from a conversation. Only your press sends, to an address named on the card or with a tool you allowed.
- It watches nothing as it changes: it starts no workflow, and no other persona uses it in conversation.
- It brings no persona.
- It does not itself read a PDF or any file that is not text: it takes a tool that reads it (see above).

## Write your own

An extension is a folder: `extension.toml`, `main.py`, `schema.sql` if it keeps data, and tests in `tests/`. The guide the Coordinateur follows, with a whole example, is in Bosco’s configuration: `personas/coordinator/.agents/skills/extension-authoring/SKILL.md`.

Check your folder:

```sh
bosco ext check ~/jardin
```

Then propose it to the running Bosco. The same card waits for you:

```sh
bosco ext propose ~/jardin --sentence "Suit mes plantes."
```

Add `--home` and Bosco’s folder after `bosco` if you installed it elsewhere than by default.

Next: [follow tasks](tasks.md).
