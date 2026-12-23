# Add a page of your own: extensions

An extension adds a page to Bosco, a card on Aujourd’hui (Today), or both: a budget from your statements, a list of plants, a follow-up. You describe it in your own words, the Coordinateur (Coordinator) writes and tries it, you approve it.

## Ask

1. Open a conversation with the Coordinateur.
2. Say what you want to see and from what. Attach a real file if one is needed:

   > I would like a budget page. Every month I give you my account statement, and I see my spending by category. Here is November.

3. Answer its questions, if it has any.

It looks at your files and at the useful sites, writes the extension, then tries it. This may take a few minutes. **Nothing is in service during that time.**

If it has to reach a device of your network, or present one of your secrets, before you approved, Bosco asks you each time.

## Read the card and approve

The card shows on Aujourd’hui and on Telegram. It holds:

- what you will see, computed from your real data;
- a figure to compare with what you already know, such as your bank’s own total. The Coordinateur chooses it, Bosco checks that the page shows it;
- what the extension may do, in sentences written by Bosco. Everything else is refused to it.

**Compare the figure before you approve.** If it is wrong, tell the Coordinateur: a new card replaces the first.

Three answers are possible the first time:

- « Approuver, avec les données déjà lues » (approve, with the data already read): you need not give your files again;
- « Approuver, sans aucune donnée » (approve, without any data): the page starts empty;
- « Refuser » (refuse): nothing changes.

The card waits for seven days.

## Use it

The page is in the bar, or under « Plus » (More) on a phone.

- **Touch** a month, a bar or a coloured line to see its detail. « Retour » (Back) returns to the page.
- **Drop** a file anywhere on the page if it reads any. The same file given twice must not count double: the Coordinateur sees to it, and the card shows its tests.
- **Click** a button: if something is missing, Bosco asks you for it.

You may also give the file to the Coordinateur, or ask it a question: it opens the extension to answer.

## Change it

Tell the Coordinateur what is wrong: “put restaurants apart”. A card shows the difference, and the added rights if there are any. Your data stays, and a copy of it is kept.

## Go back, remove, repair

At the bottom of its page, open « Gérer cette extension » (Manage this extension).

- **Y revenir** (go back to it) prepares a card for an earlier version. If that version does not know the present form of the data, the card says what you would lose sight of. Today’s data is set aside, not erased.
- **Retirer cette extension** (remove this extension) prepares a card that asks whether the data is set aside or erased.
- **Ses données** (its data) downloads as SQLite, or table by table as CSV.

An extension that no longer works is suspended, and Aujourd’hui says why. The rest of Bosco goes on. Click « Regarder de nouveau » (look again) once the cause is repaired, or ask the Coordinateur.

## What it does not do yet

- It does not start by itself at a given time. Its page is computed again when you open it.
- It sends and orders nothing outside.
- It does not read PDF files: give the CSV of the same statement.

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
