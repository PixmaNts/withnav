---
name: extension-meetings
description: Load before writing or changing a part of an extension that runs by itself at an hour (a rendez-vous) - a reminder, a daily digest, a check that tells the owner something new, on Aujourd'hui or Telegram. Load extension-authoring first.
---
# A rendez-vous of an extension

`[meetings.<name>]` (at most 4) runs alone, at his hour and in his time zone: `at = "07:30"` each day, with `on = "monday"` each week, or `every = "6h"` (1h, 2h, 3h, 4h, 6h, 8h, 12h). It has a `title`, a `before` function, an `after` function and, if it needs a judgement, one `model` step. Ask for one only when he wants something without opening a page, or wants to be told.

To tell him something, set `message = true` on the rendez-vous (the card then says so) and let `after` return `{"message": {"title": "…", "text": "…"}}`: title 1 to 80 characters, text 1 to 500, plain French. Return nothing, or `None`, to stay silent.

- Write only what is worth interrupting him: a reminder he asked for, something that changed and calls for him. A digest or a count belongs on the page. When nothing is new, send nothing. A daily reminder returns the same thing from `before` each time and is sent every day.
- A message is the same one when its words and the collections it was published from are: a retry or a late model that publishes them again sends nothing. At most one per run; an unread one is replaced by the next. A paused rendez-vous, a trial, a view and a button send nothing. He can silence the extension.
- On Telegram: at most 2 an hour for the extension, within his limit per hour and after what Bosco itself has to say, outside his quiet hours. One published while Telegram was not set up stays on Aujourd'hui.
- It reaches him on Aujourd'hui, and on Telegram when `extension_sources` (`owner_reached_by`) or a trial says so: tell him which.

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
