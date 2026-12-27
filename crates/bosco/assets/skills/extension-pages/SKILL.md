---
name: extension-pages
description: Give a view of an extension its own HTML page - sliders, filters, a layout Bosco's displays do not have. Load it before writing page.html.
---
# A page of the extension's own

Worth it only when he has to **play with what he reads**: move a slider and see a total change, filter and sort many lines, see a layout that blocks, charts and a drawing cannot give. For anything else the display is better: it looks like Bosco, shows on Aujourd'hui and in the chat, and you can read it. Never a page for one chart or one list.

- `html = "page.html"` under a view with `place = "bar"`. The page is that one file, everything inlined (`<style>`, `<script>`, `data:` pictures): no address outside, no `<link>`, `<iframe>` or file beside it. The check names the line. It counts in the 256 KiB of the extension.
- The view returns its display **as always**, plus `"data"`: what the page draws from (JSON, 256 KiB at most). The display is what he sees under « Voir sans mise en page », when the page fails, on Aujourd'hui and in the chat, and what you read: keep it complete.
- The page **only reads**. No request, no link, no form, no window, no storage, no cookie, no focus before he touches it. What he can do are the display's `do` buttons, which Bosco draws above the page. What he sets in the page is lost at the next opening.
- Write `bosco((d) => { … })`: called with `d.data`, `d.dark`, `d.lang` and `d.theme`, again each time they change, so redraw from nothing. A page that does not call it, or shows nothing within 5 seconds (say « Chargement… » before a long computation), is replaced by the display; so is one with any script error.
- Tell him the truth: the page receives the `data`, even what it does not draw, and what he types in it, and could send them elsewhere; no browser lets Bosco prevent that entirely. Give it no more than it draws, and never ask for a password in it.
- Theme: use the variables, never your own colours: `var(--background)`, `--foreground`, `--card`, `--muted`, `--muted-foreground`, `--border`, `--primary`, `--primary-foreground`, `--destructive`, `--chart-1` to `--chart-5`, `--radius`, `--font-sans`.
- He opens it on a phone: one column at 360 px, controls of 44 px, nothing wider than the page. Write text with `textContent`, never `innerHTML` with data.

`page: extension.toml`
```toml
id = "trip"
title = "Voyage"
api = 1

[views.page]
place = "bar"
html = "page.html"
```

`page: main.py`
```python
def page():
    costs = [{"name": "Train", "cents": 9000}, {"name": "Hôtel", "cents": 24000}]
    return {"title": "Voyage", "summary": "330 € pour une personne.", "data": {"costs": costs},
            "blocks": [{"type": "list", "items": [{"title": c["name"], "value": c["cents"] / 100, "unit": "€"} for c in costs]}]}
```

`page: page.html`
```html
<style>
  label, li { display: block; padding: .5rem 0 } input { width: 100%; min-height: 44px; accent-color: var(--primary) }
  output { font-size: 2rem; color: var(--primary) }
</style>
<label>Voyageurs : <b id="n">1</b><input id="people" type="range" min="1" max="6" value="1"></label>
<output id="total"></output>
<ul id="list"></ul>
<script>
  let costs = []
  const draw = () => {
    n.textContent = people.value
    total.textContent = (costs.reduce((all, c) => all + c.cents, 0) * people.value / 100).toLocaleString("fr") + " €"
    list.replaceChildren(...costs.map((c) => Object.assign(document.createElement("li"), { textContent: c.name })))
  }
  people.addEventListener("input", draw)
  bosco((d) => { costs = d.data.costs; draw() })
</script>
```

Try it with `extension_try`: it returns the display, then the exact `data` the page receives. You do not see the page: keep it simple, and ask him to look at it after he approves.
