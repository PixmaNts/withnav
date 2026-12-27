# Apps

An **app** is a small program of your own, with its data: a budget built from your statements, a garden log, a morning weather report. It has a **page**, a **widget** in « Aujourd’hui », both or neither. Bosco writes it and tries it, you approve it.

## Ask for an app

1. In a conversation with Bosco, say what you want to see and with what. Attach a real file if one is needed:

   > I would like a budget app. Each month I give you my bank statement, and I see my spending by category. Here is November.

2. Answer his questions.

**Nothing is in service while he writes it.** Before joining a new site with your data, using a tool or having them read by another persona’s model, the try asks you, once per site or per tool.

## Read the proposal and accept

The app is proposed in the conversation and in « Aujourd’hui ». You accept it **in the page only**; Telegram announces it with a link.

1. Read **« Vos données et l’extérieur »** (your data and the outside), if there is one.
2. Look at **« Ce que vous verrez »** (what you will see), computed with your real data when possible.
3. Read **« Ce qu’elle peut faire »** (what it can do). These sentences are written by Bosco; everything else is refused to it.
4. Click:

| Button | Effect |
|---|---|
| **« Approuver, avec les données déjà lues »** (approve, with the data already read) | You do not give your files again |
| **« Approuver, sans les données déjà lues »** (approve, without the data already read) | The page starts empty |
| « Approuver » | When there is no choice to make about the data |
| « Écarter » | Nothing changes |

The proposal does not expire.

## Use it

Your apps are in the « Apps » bar, apart from the views, or under the « Apps » tab on a phone.

- **Touch** a month, a bar or a coloured line to see the detail.
- **Drop** a file on the page if it reads one: 3 MB for a CSV or a text, 10 MB for a PDF or a spreadsheet, which an MCP tool must know how to read.
- **A button** asks for what is missing. **« Ajouter à mes tâches »** (add to my tasks) shows the title and the due date before creating the task.
- **A button that acts outside** first shows [« Envoyer ? »](answering.md#answer--envoyer--). If the answer is lost, Bosco shows **« Résultat inconnu »** (result unknown) and never sends again alone: check at the destination.

**« Organiser »** (organise) arranges the bar: folders, order, icons, colours.

## An app’s triggers

An app may collect something at a set time: the week’s forecast, new bills. Ask Bosco for it; the proposal says when it starts, which model reads the collection and how many calls a day at most.

On its page, **« Déclencheurs »** (triggers) shows the last run, the next one and what did not work.

- « Lancer maintenant » starts it right away.
- « Mettre en pause » and « Reprendre ». What is missed during the pause is not caught up.
- **If the model is down**, the page keeps the raw titles and says the reason. Click « Lancer maintenant » when it comes back.

A trigger may also send you a short message, in « Aujourd’hui » and on Telegram. The proposal says so. **« Ne plus recevoir ses messages »** (stop receiving its messages) cuts it.

## Change it, go back, remove it

- « Modifier avec Bosco »: say what is wrong, for example `put restaurants apart`. A proposal shows the difference, the added rights and the data lines removed or changed. **Read the removed lines before accepting.**
- At the bottom of the page, **« Gérer cette app »** (manage this app):
  - **« Y revenir »** (go back to it) proposes an earlier version;
  - **« Retirer cette app »** (remove this app) proposes to remove it, with **« Retirer, garder ses données de côté »** (remove, keep its data aside) or **« Retirer et effacer ses données »** (remove and erase its data);
  - **« Ses données »** (its data) are downloaded as SQLite, or table by table as CSV.

### Take data aside back

« Administration », **« Données de côté »** (data set aside) lists the data of removed apps. You can download it or erase it.

To take it back, **put the app back**: **« Remettre l’app avec ces données »** (put the app back with this data) prepares a proposal with **« Approuver, avec les données mises de côté »** (approve, with the data set aside) or **« Approuver, en repartant de zéro »** (approve, starting from zero). An app already in service does not change its data.

## If it stops working

A broken app is suspended, and « Aujourd’hui » says why; the rest of Bosco goes on. Repair the cause then click **« Regarder de nouveau »** (look again), or ask Bosco.

## With a workflow

For work that comes back and needs judgement (a selection of ads), ask for the three together: a persona that chooses, a [workflow](workflows.md) that starts it, an app that keeps and shows. The workflow’s proposal says which app it reads and whether it writes to it.

## A page written by it

For a slider or a filter, an app may bring its own HTML page. The proposal warns you: this page receives the data and what you type in it, and could send them elsewhere.

- Bosco frames it and writes **« N’y tapez jamais un mot de passe »** (never type a password in it).
- **« Voir sans mise en page »** (see without the layout) goes back to Bosco’s display, **« Toujours sans mise en page »** (always without the layout) keeps it.
- A blocked page may freeze the tab, especially in Firefox: close the browser and open it again.

## Write your own

An app is a folder: `app.toml`, `main.py`, `schema.sql` if it keeps data, tests in `tests/`. The instructions Bosco follows, with a whole example, are in its configuration: `personas/bosco/.agents/skills/app-authoring/SKILL.md`.

```sh
bosco app check ~/jardin
bosco app propose ~/jardin --sentence "Suit mes plantes."
```

Add `--home` and Bosco’s folder after `bosco` if it is not in its default place. The proposal waits for you like the others.

Next: [Telegram](telegram.md).
