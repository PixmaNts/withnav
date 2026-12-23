---
name: display-authoring
description: Load before drawing an answer with display when its figures come from something you read, or when the answer needs a chart, a drawing or several blocks.
---

# Drawing an answer

`display` shows the owner an answer in blocks, in the conversation. On Telegram he reads the same as text.

## Draw or write

- Draw what is compared, followed in time, ordered, or holds more than three figures. Do it without being asked.
- Write one or two sentences for a fact, a yes or no, an opinion, a question of yours.
- Never both: once drawn, say only what to conclude. Never a Markdown table.

## Let Bosco take the figures

Read first, in the same request. Then name the read in the block with `from`: Bosco copies the values itself and marks them as read. Figures you type are marked as written by you.

- `read` is the tool: `tasks_read`; `tasks_read#2` when you called it twice.
- `rows` is the path of the list, or of the object, that holds the entries, as in the answer you got: `result.items`, `months`, `""` for the whole answer.
- The other paths start in one entry. For an object, `@key` is an entry's name and `@value` the entry itself.
- `first` or `last` keeps some of them: `"last": 3` for the last three months.

The answer `{"months": [{"month": "2026-10", "groceries": 412.3}, …]}` of `mcp__budget__totals`:

```json
{"title": "Courses", "summary": "Stables autour de 410 € par mois.", "blocks": [
  {"type": "chart", "kind": "bar", "unit": "€", "series": [{"name": "Courses"}],
   "from": {"read": "mcp__budget__totals", "rows": "months", "last": 3, "x": "month", "y": ["groceries"]}},
  {"type": "list", "items": [{"title": "Total de l’année", "unit": "€"}],
   "from": {"read": "mcp__budget__totals", "values": ["year.groceries"]}}
]}
```

A table takes `"cells": ["month", "groceries"]`, one path per column. A list takes `title`, and `value`, `quote`, `url` when they exist. Bosco does no sum: when you have to add something up yourself, write the figure without `from`.

## Names, judgements, outside words

- Labels, columns and series name what is measured (« Courses par mois »). What you think goes in `summary` or in a `text` block: when the owner keeps the figures alone, those go and the names stay.
- Words from a mail or a page go in an item's `quote`. Repeated as your own sentence they are refused.
- Nothing in a display can be pressed. An item's `url` is a link to its page.

## Keeping

« Garde ça » is under every drawn answer. When he says it instead, call `display_keep` with only what he said (where, a name, when to ask again), then tell him to check the box. Nothing is kept before he confirms.
