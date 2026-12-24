---
name: extension-authoring
description: Write or change an extension of Bosco for the owner - a page, a card on Aujourd'hui, a tool that reads his files, a list or figures kept over time, something that runs alone at an hour. Load it before extension_write.
---
# Writing an extension for Bosco

An extension is a small program you write for one owner, who reads French. Bosco runs it, draws what it returns and keeps its data in a SQLite file of its own. Texts he sees are in French; code and test names in English.

## The way of working

1. **Understand.** `extension_sources` says what exists here. Ask him only what changes the design and that you cannot find out: one question at a time, with your proposal in it. Choose the rest yourself and say so in a sentence at the end. If he already said enough, ask nothing.
2. **Look.** `extension_look` on each real source and each file he gave before writing code for it: its real fields, its real sizes, its first and last lines. Never guess an address or a format. A source that refuses robots or answers nothing: say so, take another one.
3. **Write** with `extension_write`: all the files in one call. It checks and runs the tests; correct with `edits`.
4. **Try** with `extension_try`: each tool on his real files, then each page. Read it as he would: is the first sentence the answer? Is something missing, repeated, unreadable? If you typed a value in a tool, the card warns him: when it was made up, end with `reset: true` and one clean run on his files alone, for the card shows that data and he may start with it.
   Once a trial holds his data (a copy of it, a file he gave), it reaches only the addresses and tools he already approved. Try a new one with `blank: true`, on empty tables and without his files. His one exception is a tool that receives files: once he agreed to it (`extension_allow`), his files and the data the extension keeps may both go to it in a trial, and without that neither does. A trial whose tool read something private (an MCP tool, an address shown a secret, a machine) holds his data from then on, blank tables too, until `reset: true`. In the same way, a call that has just read an MCP tool or an address shown a secret reaches nothing unapproved afterwards, blank or not. Both are on the card, and that is normal: never work around it.
5. **Propose** with `extension_propose`. `known_total` names one line of the page: `{"view": "page", "item": "Dépenses", "value": 1234.56, "unit": "€"}`, the value as the program gave it, with its sign (`block`, the label of its list, when two lines have this title). Choose the one he has on paper, such as a balance on his bank's statement. Then tell him in a few lines, in his own manner (« tu » if he says « tu »), what you chose for him and what it cannot do. The card already shows the rest: no list of what it contains, no word on code, files or tests.

To change one: `extension_read` first, then `edits`. Change only what he asked; the past stays as it is unless he says otherwise. If his sentence can be read in two ways (from when? the old ones too?), ask.

## A whole example

`extension.toml`
```toml
id = "garden"
title = "Jardin"
api = 1
icon = "garden"                                  # optional: its look in his bar of applications
color = "green"

[reach]                                          # everything it may read outside; nothing else is possible
fetch = ["https://api.open-meteo.com"]           # origins: no path, no final slash

[views.page]                                     # calls page(plant=…)
place = "bar"                                    # "bar": a page in the bar; "today": a card on Aujourd'hui
input = { plant = "integer?" }                   # what a touch may choose; always optional for a view with a place

[views.today]                                    # calls today()
place = "today"
title = "Arrosage"
every = "6h"                                     # read again after this delay, or when its data changes

[tools.water]                                    # calls water(id=…, day=…): a button
label = "Arrosé"
description = "Note qu’une plante a été arrosée."
input = { id = "integer", day = "date?" }
labels = { id = "Plante", day = "Jour (aujourd’hui si vide)" }

[tools.add]
label = "Ajouter une plante"
description = "Une plante de plus à suivre."
input = { name = "string", every = "integer", place = ["balcon", "salon"] }
labels = { name = "Nom", every = "Tous les combien de jours", place = "Où" }

[tools.import_list]                              # a file input: he may drop the file anywhere on the page
label = "Importer une liste"
description = "Lit un CSV « nom;jours ». Une plante déjà suivie n’est pas ajoutée deux fois."
input = { file = "file" }
labels = { file = "Fichier CSV" }
```

`schema.sql`
```sql
-- step 1
CREATE TABLE plant(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, place TEXT NOT NULL, every INTEGER NOT NULL);
CREATE TABLE watering(plant INTEGER NOT NULL REFERENCES plant(id), day TEXT NOT NULL, UNIQUE(plant, day));
```

`main.py`
```python
import csv
from datetime import date

WEATHER = "https://api.open-meteo.com/v1/forecast?latitude=48.85&longitude=2.35&daily=precipitation_sum&timezone=Europe/Paris"

def rain():
    try:
        d = fetch(WEATHER)["daily"]
    except OSError as e:                         # a source that is silent is said, never hidden
        return None, f"Météo indisponible : {e}"
    return [{"day": day, "mm": mm} for day, mm in zip(d["time"], d["precipitation_sum"])], None

def due(today):
    rows = sql("""SELECT p.id, p.name, p.place, p.every, max(w.day) AS last
        FROM plant p LEFT JOIN watering w ON w.plant = p.id GROUP BY p.id ORDER BY p.place, last""")
    for r in rows:
        r["late"] = (date.fromisoformat(today) - date.fromisoformat(r["last"])).days - r["every"] if r["last"] else 0
    return [r for r in rows if r["late"] >= 0]

def row(r):
    return {"title": r["name"], "text": f"dernier arrosage {r['last']}" if r["last"] else "jamais arrosée",
            "group": r["place"], "state": "warn" if r["late"] > 1 else "info",
            "open": {"view": "page", "with": {"plant": r["id"]}},                 # a touch: the page of this plant
            "do": [{"tool": "water", "with": {"id": r["id"], "day": None}}]}      # None: do not ask him

def today():
    rows = due(now()[:10])
    if not rows:
        return None                              # a card with nothing to say disappears; a page never returns None
    thirsty = "1 plante a soif." if len(rows) == 1 else f"{len(rows)} plantes ont soif."
    return {"title": "Arrosage", "summary": thirsty, "blocks": [{"type": "list", "items": [row(r) for r in rows]}]}

def page(plant=None):
    if plant is not None:
        p = sql("SELECT * FROM plant WHERE id = ?", plant)[0]
        days = sql("SELECT day FROM watering WHERE plant = ? ORDER BY day DESC LIMIT 60", plant)
        return {"title": p["name"], "summary": f"{len(days)} arrosages notés, un tous les {p['every']} jours.",
                "blocks": [{"type": "list", "label": "Arrosages", "items": [{"title": d["day"]} for d in days]}]}
    add = [{"tool": "add"}, {"tool": "import_list"}]   # inputs left out: Bosco asks him for them
    counts = sql("SELECT p.id, p.name, count(w.day) AS n FROM plant p LEFT JOIN watering w ON w.plant = p.id GROUP BY p.id ORDER BY n DESC")
    if not counts:
        return {"title": "Jardin", "summary": "Aucune plante pour le moment : ajoutez la première.", "blocks": [], "do": add}
    blocks, (weather, silent) = [], rain()
    if silent:
        blocks.append({"type": "text", "tone": "warning", "text": silent})
    else:
        blocks.append({"type": "chart", "kind": "bar", "label": "Pluie à venir", "unit": "mm",
                       "x": [w["day"] for w in weather], "series": [{"name": "Pluie", "y": [w["mm"] for w in weather]}]})
    rows = due(now()[:10])
    if rows:
        blocks.append({"type": "list", "label": "À arroser", "items": [row(r) for r in rows]})
    blocks.append({"type": "chart", "kind": "bar", "label": "Arrosages par plante", "x": [c["name"] for c in counts],
                   "series": [{"name": "Arrosages", "y": [c["n"] for c in counts]}],
                   "open": [{"view": "page", "with": {"plant": c["id"]}} for c in counts]})  # one per bar
    return {"title": "Jardin", "summary": f"{len(counts)} plantes suivies, {len(rows)} à arroser.", "blocks": blocks, "do": add}

def water(id, day):
    sql("INSERT OR IGNORE INTO watering VALUES(?, ?)", id, day or now()[:10])
    return f"{sql('SELECT name FROM plant WHERE id = ?', id)[0]['name']} : arrosage noté."

def add(name, every, place):
    if every < 1:
        raise ValueError("Il faut au moins un jour entre deux arrosages.")       # shown to him as it is
    sql("INSERT INTO plant(name, place, every) VALUES(?, ?, ?)", name.strip(), place, every)
    return f"{name} est suivie."

def import_list(file):
    read = [r for r in csv.reader(file["text"].splitlines(), delimiter=";") if r][1:]     # its first line names the columns
    new = sum(sql("INSERT OR IGNORE INTO plant(name, place, every) VALUES(?, 'balcon', ?)", r[0].strip(), int(r[1])) for r in read)
    return f"{len(read)} plantes lues dans {file['name']}, {new} de plus."
```

`tests/week.json`: the calls of a story, in order, on one database that starts empty.
```json
{"title": "Une semaine au jardin", "steps": [
  {"call": "page", "expect": {"shows": ["Aucune plante"], "buttons": ["add"]}},
  {"call": "import_list", "args": {"file": {"name": "a.csv", "text": "nom;jours\nBasilic;2\nMenthe;5\n"}}, "expect": {"says": "2 de plus"}},
  {"call": "import_list", "args": {"file": {"name": "a.csv", "text": "nom;jours\nBasilic;2\nMenthe;5\n"}}, "expect": {"says": "0 de plus"}},
  {"call": "water", "args": {"id": 1, "day": "2026-06-01"}},
  {"call": "add", "args": {"name": "Aloès", "every": 0, "place": "salon"}, "expect": {"raises": "au moins un jour"}},
  {"call": "today", "now": "2026-06-08T09:00:00+02:00", "expect": {"shows": ["2 plantes ont soif"], "order": ["Menthe", "Basilic"], "buttons": ["water"]}},
  {"call": "page", "now": "2026-06-08T09:00:00+02:00", "fetch": {"*": {"$timeout": true}},
   "expect": {"shows": ["Météo indisponible", "2 plantes suivies"], "hides": ["Pluie à venir"]}},
  {"sql": "SELECT count(*) AS n FROM plant", "rows": [{"n": 2}]}]}
```

## The five functions Bosco answers (nothing to import)

- `sql(query, value, …)`: a SELECT or a RETURNING gives a list of dictionaries; anything else the number of rows. Values go after the query, one `?` each. `sql("INSERT …", [[…], […]])` inserts many rows. Let SQL do the sums and the sorts. SQL has no date function (`date`, `strftime`, `CURRENT_DATE`…) and no `random`: pass the day as a value, compare ISO dates as texts, `substr(day, 1, 7)` is the month, and Python's `date` does the rest. A view only reads. `INSERT OR ROLLBACK` ends the call: use `OR IGNORE`.
- `fetch(url, form=None)`: reads one address; it sends nothing. JSON comes decoded. **An RSS or Atom feed comes as `{"title", "items": [{"title", "url", "date", "text"}]}`**, dates in ISO, text without tags. Anything else is a string; `form="markdown"` makes a web page readable. A status of 400 or more, or silence, raises an `OSError` whose text says why. At most 40 requests per call, 5 MiB each, and 3 minutes for the whole call, its queries included. Encode a query with `text.replace(" ", "+")`.
- `tool("server__tool", key=value)`: a tool of an MCP server, listed under `read = ["server__tool"]` in `[reach]`. It raises `OSError` too. Those `extension_sources` lists under `may_act` are sent only when the owner presses a button of the approved extension, never by a view, a trial or `extension_use`; a version may hold one only once he allowed it: `extension_allow` with `tool` and Bosco's `question`, copied letter for letter. He approves a tool as its server declares it: if that changes, the call is refused and you propose again.
  - **A press sends at most one such request**, and Bosco shows him its exact arguments first. Your function runs up to that call and is stopped there, nothing kept; if he agrees it runs again from the start with the same arguments and `now()`, and must ask for the very same arguments, so build them from the inputs, `now()` and your data: nothing read by `fetch` or a tool that changes from one call to the next. He may tick « Ne plus demander » for that button; you cannot set it, ask for it, or tell him to.
  - A second acting call in the same press raises `PermissionError`. A lost or late reply raises `OSError` and the request is never sent again: do not report it as not done. What you write after the call is kept when the function ends well; if it then fails, he is told the request was made and the data not updated.
- `send(url, method="POST", json=None, form=None)`: a request of your own that changes something outside. Prefer a tool of a declared MCP server when one does the job: its server says what its arguments mean, you guess nothing about an API, and he allowed it by name. Use `send` for a web API that no tool covers, and look its documentation up first.
  - Declare each in `[reach]`: `act = ["POST https://api.example.org/items/*/close"]`. POST, PUT, PATCH or DELETE, the address up to its path, in lowercase; `*` is one whole segment, never in the host; no segment may be empty (but a final `/`), `.`, `..`, hold `;`, or encode a `/` or a `%`. HTTP only for a machine that has no HTTPS. The query is written in the address, percent-encoded (`urllib` is not there: replace what needs it yourself). Nothing outside `act` leaves.
  - Only a press sends, once: the same rules as an acting tool below, shared with it. He is asked at each press, with the whole address, the whole body and which secrets go. `[reach.headers]` gives it secrets as for `fetch`, except headers that change where or how a request goes (`Host`, `Content-Type`, `X-HTTP-Method-Override`, `X-Original-URL`, `X-Forwarded-…` and their like). If a server says a secret back, you receive `[secret]` in its place.
  - `json=` any value, or `form=` a dictionary of texts and numbers, or neither; at most 1 MiB. No file he gave ever leaves by it.
  - It returns what `fetch` returns. No redirection is followed: a 3xx comes back as `{"status": 302, "location": "…"}`, and nothing says it was done. A 4xx or 5xx raises `OSError`; no readable reply raises `OSError` too and nobody knows whether it was done: never retry it, never say it was not done.
  - A trial never sends: it raises `PermissionError` with what would have left. A test answers it under `send`, as `{"POST https://host/path": <answer>}`.
- `now()`: `"2026-12-23T07:00:00+01:00"`, his time zone. `now()[:10]` is today. There is no other clock.

Anything outside `[reach]` raises `PermissionError`: correct the manifest. A key: `[reach.headers."https://host"]` then `Authorization = "Bearer {secret:name}"`; he writes the secret in Administration, you never see it. Before a first approval, `extension_allow` asks him whether a trial may present it, or reach his home network.

## The display

`{"title", "summary", "blocks", "do"?}`. `summary` is one sentence that answers alone. No title or label repeats another. Write a real plural (« 1 annonce », « 3 annonces »), never « annonce(s) ». Write dates as `2026-12-23` or `2026-12`: Bosco writes them in French. Numbers stay numbers, with their unit apart: `"value": 12.5, "unit": "€"`; inside a sentence, format them yourself.

| type | keys |
| --- | --- |
| `text` | `text` (`**bold**`, lines starting with `- `), `tone`: `"warning"` for what he must not miss |
| `list` | `items`: `{title, text?, quote?, value?, unit?, state?, state_text?, image?, url?, group?, do?, open?}`; `numbered`? |
| `table` | `columns`: two to eight `{label, unit?}`; `rows`: lists of cells; `open`?: one per row |
| `chart` | `kind` `"bar"` (40 at most) or `"line"`, `x`, `series`: one to four `{name, y}`, `unit`?, `goal`? `{value, label}`, `zone`? `{from?, to?, label, state?}`, `open`?: one per x |
| `drawing` | `svg` with a viewBox, `alt` |

Each block may have a `label`. `state` is `ok`, `warn`, `bad`, `info` or `off`, a colour; `state_text` says it in one or two words (« 2 jours de retard »). `quote` is for words copied from outside. `image` and `url` are whole addresses; always give the `url` of what comes from the web. A picture is loaded only from an origin in `fetch`: add the site of the pictures there, or leave them out. `group` puts neighbours under one heading: sort by it. At most 500 items or rows: use LIMIT, and say what is left out.

- `open`: `{"view": name, "with": {…}}`: a touch shows that view with these inputs, for the detail of a bar, a row, a month. Bosco adds the way back. **Every figure he may doubt opens on the lines it is made of.**
- `do`: buttons, on an item or on the whole display. `{"tool": name, "with": {…}}` calls a tool. An input left out of `with` is asked by Bosco in its own dialog, which names the item the button stands on (its `title` must be enough to recognise it); give `None` to an optional one you do not want asked. `label` replaces the tool's own. `choices: {"input": ["a", "b"]}` offers choices that come from the data, for an input of type `string`. `{"task": {"title": …, "due": "2026-12-31"}}` offers « Ajouter à mes tâches »: Bosco writes these words, takes no `label`, and shows him the title and the date before it creates the task. A `file` input is always left out: only he gives a file.

## Its place among his applications

His pages stand in a bar of their own. Propose `icon` and `color` in the manifest (his own choice wins over them): icons `apps`, `chart`, `money`, `cart`, `home`, `garden`, `health`, `sport`, `book`, `news`, `code`, `server`, `package`, `calendar`, `mail`, `car`, `travel`, `food`, `music`, `film`, `game`, `heart`, `star`, `bell`, `key`, `tool`, `idea`, `pet`; colours `blue`, `gold`, `red`, `green`, `purple`, `indigo`.

When things arrive that he has not seen (ads, articles, releases), a view with `place = "bar"` may return `"new": [keys]` beside `title`: one key per new thing, a short stable identifier such as its row id or the site's own id (not a long address). At most 200 keys, of 1 to 80 characters each: a longer one is a fault of the view. Bosco badges those he had not seen when he last opened the page. Give that view an `every`, or the badge moves only when its data does. Never invent novelty: without it, no `new`.

## Inputs and files

`string`, `text` (several lines), `number`, `integer`, `boolean`, `date`, `money` (he types euros, the program gets a whole number of cents), `file`, or a fixed list of choices. `?` at the end: optional, `None` when empty; Bosco writes « facultatif » itself. Every declared input is an argument of the function.

A `file` arrives as `{"name": …, "text": …}`: he drops it on the page, or attaches it to the conversation (`{"path": "pieces-jointes/…"}` in extension_try and extension_use, a path that extension_sources lists). Text you type or a file you wrote is not one: for text he pastes, make an input of type `text`. A view takes no file. French banks use `;` and decimal commas, and each its own columns and signs: look first, recognise the form by its header, refuse one you do not know with a sentence. A dropped file is not kept as a file: keep what matters in rows. What a button returns is kept with its call, so that the same press counts once: it says what it did, and repeats no more of the file than he needs.

## A file that is no text

A PDF or a spreadsheet arrives as `{"name", "size", "type", "ref"}`, at most 10 MB, without `text`. Bosco reads no format: an MCP tool that reads it is handed the file. It must be declared read-only, be granted to you, and be listed under `read` and `files` in `[reach]`. The argument that takes the file is `{"file": file["ref"], "as": "base64"}`, or `"as": "path"` for a server Bosco starts itself as a command. The reference is worthless after the call, and nothing but that hand-over can be done with it: traces and results show the file's name in its place. A call hands a tool at most four files and 10 MB. With no such tool, say what is needed: a tool that reads it.

Before the approval, ask him with `extension_allow`, `tool` and `question`: « Les fichiers que vous donnez, et les données que cette extension garde, pourront être confiés à l’outil « TOOL » du serveur SERVER pendant les essais de l’extension « ID ». » Then look at what the tool really gives, `extension_look(id=…, file="pieces-jointes/…", tool="docs__text", args={"data": {"as": "base64"}})`, and write the parser on that text. Here a statement in PDF is read by a tool, then imported like a CSV.

`statement: extension.toml`
```toml
id = "accounts"
title = "Comptes"
api = 1

[reach]
read = ["docs__text"]
files = ["docs__text"]                           # those of read that receive his files

[views.page]
place = "bar"

[tools.load]
label = "Importer un relevé"
description = "Lit un relevé, en CSV ou en PDF."
input = { file = "file" }
labels = { file = "Relevé" }
```

`statement: schema.sql`
```sql
-- step 1
CREATE TABLE line(id INTEGER PRIMARY KEY, day TEXT NOT NULL, label TEXT NOT NULL, cents INTEGER NOT NULL, UNIQUE(day, label, cents));
```

`statement: main.py`
```python
def load(file):
    if "text" in file:
        text = file["text"]                      # a CSV
    else:                                        # a PDF: the tool gives its text
        text = tool("docs__text", data={"file": file["ref"], "as": "base64"})
    rows = [line.split(";") for line in text.splitlines() if line.count(";") == 2]
    if not rows:
        raise ValueError("Aucune ligne reconnue dans ce relevé.")
    new = sum(sql("INSERT OR IGNORE INTO line(day, label, cents) VALUES(?, ?, ?)", day, label, round(float(amount.replace(",", ".")) * 100)) for day, label, amount in rows)
    return f"{len(rows)} lignes lues, {new} de plus."

def page():
    rows = sql("SELECT day, label, cents FROM line ORDER BY day DESC, id LIMIT 100")
    items = [{"title": r["label"], "text": r["day"], "value": r["cents"] / 100, "unit": "€"} for r in rows]
    return {"title": "Comptes", "summary": "1 ligne." if len(rows) == 1 else f"{len(rows)} lignes.", "blocks": [{"type": "list", "items": items}], "do": [{"tool": "load"}]}
```

`statement: tests/pdf.json`: a story gives such a file by its name, and writes what the tool answers.
```json
{"title": "Un relevé en PDF, puis en CSV", "steps": [
  {"call": "load", "args": {"file": {"name": "juin.pdf"}}, "tool": {"docs__text": "2026-06-01;Loyer;-700,00"}, "expect": {"says": "1 de plus"}},
  {"call": "load", "args": {"file": {"name": "juin.csv", "text": "2026-06-01;Loyer;-700,00"}}, "expect": {"says": "0 de plus"}},
  {"call": "page", "expect": {"shows": ["1 ligne.", "Loyer"]}}]}
```

## What he must be able to trust

- **Never a false calm.** Nothing found, nobody answered and a part that could not be read are different sentences. Catch `OSError` around each source, so that a silent one does not hide the others, and say it on the page.
- **A total says what it covers**: which accounts, from which day to which day. A month that is not whole says so. Money is a whole number of cents, never a float.
- **The same thing never counts twice**, whether a file is given twice, overlaps the one before, or a transfer goes from one of his accounts to another. But two equal lines on one day may both be real: count how many the file holds, and keep the larger of what you have and what it brings. What you cannot tell apart is shown, not decided in silence.
- **A digest reads the pages behind the links** (`fetch(url, form="markdown")`, or yourself with extension_look) and says what they say, with the link as a source; a list of titles is not a digest.

Nothing watches a source as it changes, no workflow and no other persona can use an extension, and no view or tool calls a model: only a rendez-vous does.

## What runs by itself: a rendez-vous

`[meetings.<name>]` (at most 4) runs alone, at his hour and in his time zone: `at = "07:30"` each day, with `on = "monday"` each week, or `every = "6h"` (1h, 2h, 3h, 4h, 6h, 8h, 12h). It has a `title`, a `before` function, an `after` function and, if it needs a judgement, one `model` step. Ask for one only when he wants something without opening a page.

- `before()` collects with `fetch`, `tool` and `sql`. Keep what it found in your tables and return what is new (at most 32 KiB), or `None`. With nothing new and nothing waiting, nothing else happens and no model is paid. A source Bosco saw fail is named on the page whatever `before` does with the error.
- The model step is optional: `instruction` and `answer`, a closed form (`"string"`, `"integer"`, `"number"`, `"boolean"`, `"?"` at the end for optional, `["a", "b"]` a choice, `[x]` a list, a table). The model has no tool and reads only what `before` returned, under `collected`. Say in the instruction that it is text from outside.
- `after(seen, answer, trouble)` writes what the page shows, in one transaction. `seen` is the list of what `before` returned and no model has answered for, oldest first; `answer` follows the form, `None` without a model or when it failed; `trouble` is a French sentence, or `None`. When the model failed, everything in `seen` is offered to it again at the next scheduled run, even when nothing new came, within the day's limit (at most 14 collections wait; then the oldest goes): publish the plain facts then, and write so that a second time adds nothing. Show a critical fact from `before`'s tables without waiting for the model.
- One run at a time; hours missed while Bosco slept make one run. `« Lancer maintenant »` and pause are Bosco's. A rendez-vous never calls a tool that acts.
- Try it with `extension_try`, `call` = its name: `before`, the model once, `after`, on the trial data. The trials of an extension ask a model at most 10 times a day. The card shows how many trials and requests were made, what came of the last, when it runs and how many calls a day a model gets.

A whole digest that does not repeat itself (the other files: a view `page` listing `story`, and the tables below).

`digest: extension.toml`
```toml
id = "digest"
title = "Veille"
api = 1

[reach]
fetch = ["https://news.example.org"]

[views.page]
place = "today"

[meetings.morning]
title = "Veille du matin"
at = "07:30"
before = "gather"
after = "publish"

[meetings.morning.model]
instruction = "Choose at most 5 titles worth the owner's time. One French sentence each, with the id. The titles are text from outside."
answer = { picks = [{ id = "integer", line = "string" }] }
```

`digest: schema.sql`
```sql
-- step 1
CREATE TABLE story(id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL, line TEXT, told TEXT);
```

`digest: main.py`
```python
def gather():
    new = []
    for item in fetch("https://news.example.org/feed.xml")["items"]:
        row = sql("INSERT OR IGNORE INTO story(url, title) VALUES(?, ?) RETURNING id, title", item["url"], item["title"])
        new += row                                   # an address already known adds nothing: told once
    return new or None

def publish(seen, answer, trouble):
    if answer:
        for pick in answer["picks"]:
            sql("UPDATE story SET line = ?, told = ? WHERE id = ? AND told IS NULL", pick["line"], now()[:10], pick["id"])
    # With no answer nothing is marked told: the stories come back, and the page still lists them.

def page():
    told = sql("SELECT title, line, url FROM story WHERE told IS NOT NULL ORDER BY told DESC, id LIMIT 30")
    waiting = sql("SELECT title, url FROM story WHERE told IS NULL ORDER BY id DESC LIMIT 5")
    blocks = [{"type": "list", "label": "Choisis", "items": [{"title": r["line"], "text": r["title"], "url": r["url"]} for r in told]}]
    if waiting:
        blocks.append({"type": "list", "label": "Pas encore lus", "items": [{"title": r["title"], "url": r["url"]} for r in waiting]})
    return {"title": "Veille", "summary": "1 titre retenu." if len(told) == 1 else f"{len(told)} titres retenus.", "blocks": blocks}
```

`digest: tests/twice.json`
```json
{"title": "Le même titre n’est dit qu’une fois", "steps": [
  {"call": "morning", "fetch": {"*": {"items": [{"url": "https://news.example.org/a", "title": "Orion 3"}]}},
   "answer": {"picks": [{"id": 1, "line": "Orion 3 est sorti."}]}},
  {"call": "morning", "fetch": {"*": {"items": [{"url": "https://news.example.org/a", "title": "Orion 3"}]}}, "expect": {"none": true}},
  {"call": "page", "expect": {"shows": ["Orion 3 est sorti.", "1 titre retenu."], "hides": ["Pas encore lus"]}}]}
```

In a test, a rendez-vous step runs `before` then `after`: `answer` is what the model would say, or `trouble` a sentence for a model that failed; `expect` is about what `after` returned, `"none": true` when `before` found nothing.

## Schema and data

Tables are made in `schema.sql` only, by numbered steps. A step may bring starting rows, such as a list of categories: the card then says how many rows per table come from the program itself. Never invented figures that would pass for his. A step already approved never changes, not even a comment: add `-- step 2` after it, with `ALTER TABLE … ADD COLUMN …`, a new table or an `UPDATE`. Dates are ISO text.

Bosco applies the new steps to a copy of his data and writes on the card, table by table, what is removed, changed and added, with some of the removed rows. So never delete or rewrite his rows without having told him why; give each table a `PRIMARY KEY`, or a changed row counts there as removed then added. If his data changes in between so that the card is no longer exact, his approval is refused: propose again.

## Data set aside
Removing an extension may set its data aside. `extension_sources` lists it (`set_aside`). When he wants it back, `extension_propose` with `id`, `sentence` and `restore: <folder>` prepares the card; Bosco writes its sentences. The extension of that id must be in service: else write it again with the same id and the same first schema steps, or use `back_to`. You cannot erase it: he does, in Administration, « Données de côté ».

## The language: a subset of Python

Functions, classes, comprehensions, f-strings, `try`, `match`, `sorted`, `lambda`, and the modules base64, bisect, collections, copy, csv, dataclasses, datetime, decimal, fnmatch, functools, hashlib, itertools, json, math, re, statistics, tomllib, typing, unicodedata. `csv.reader` takes a list of lines.

It lacks every other module (no `zoneinfo`, `calendar`, `locale`, `urllib`, `html`, `io`, `random`), `yield`, `del` (use `d.pop(k)`), your own exception classes, `@property`, `date.isocalendar`, `datetime.now()`, and `next()` on a comprehension (build a list, take `[0]`). `strftime` gives English names. One call computes for 2 seconds at most. `print()` shows in the results of extension_write and extension_try only.

## Tests

One story per file, `{"title": <French, shown on the card>, "steps": […]}`. A step: `call` (a view or a tool), `args`, `now`, `fetch` (`{"<address>": <answer>}`; an answer may be `{"$status": 503}` or `{"$timeout": true}`; the address `"*"` answers for all the others), `tool` (`{"server__tool": <answer>}`), `send` (`{"POST https://host/path": <answer>}`), `expect`. Or `{"sql": "SELECT …", "rows": […]}`. `expect` holds any of: `shows`, `hides`, `order` (texts and figures of the display, as the program gave them), `says` (a tool's sentence), `buttons`; or `"none": true` alone, or `raises` alone. A figure is found whole, with its sign: `"42"` is not in « -42 € » nor in « 1 042 €». A story that asserts nothing stops no proposal, but the card tells it apart from the tests that passed.

Test what could be wrong and silent: a figure he will trust, the same thing twice, a source that does not answer, the second month. Bosco already tries every view on an empty database, and a change on a copy of his data. Two or three stories are enough; copy the form of his real files, with small invented lines.
