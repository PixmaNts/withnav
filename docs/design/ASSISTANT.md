# Handoff: personal assistant — web app

> **Historical design, December 2026; not kept up to date.** The assistant exists: see [the product specification](../architecture/assistant-engine.md) and [its README](../../crates/assistant/README.md).

Design reference: `Personal Assistant.dc.html` (open it in a browser next to `support.js`). The top
bar switches **screen**, **width** (desktop / phone), the simulated **Telegram** panel and the
**theme**. The dashed **Simulate** bar injects outside events (a receipt, a recovery, three days
passing) so shared state visibly changes; its **Data** switch (Demo / Worst case / Empty) feeds the
same screens worst-case or empty data. Neither is product UI.

The prototype is hand-drawn HTML because the `.dc.html` format cannot import React components. The
app itself is **built from existing libraries**, not from this markup: see *Build with*.

This is a design, not as-built. Today `crates/assistant` runs one routine (fixture mail → analysis
→ daily digest, source health kept in `work.db`); it has no work items, decisions, reminders,
general workflows, Telegram adapter or web UI. Everything below except the digest and source
health is **(proposal)**.

Product promise: *take it off my mind, without taking over my decisions.* WithNav helps while the
owner works; the assistant keeps track while they do something else. Its home is the state of
their life admin, not a chat and not a code workspace.

## Vocabulary (keep distinct)

| Term | Is | Is not |
| --- | --- | --- |
| **Work item** | A durable thing that still matters after a conversation ends: status, **next actor**, reason, optional deadline and evidence. | A log line, a run, a message. |
| **Decision** | One question the owner can answer in one gesture, from the web or from Telegram. One answer closes it on every surface. | A work item (it is attached to one). |
| **Suggestion** | An optional offer with an expiry. Expires silently; never reminds. | A decision; it needs no answer. |
| **Activity** | Something that happened (a passing backup check, a sent digest). Timeline and digest only. | A task. |
| **Workflow** | The recurring agreement: what happens, when, within which permissions. Versioned. | The work item it creates. |
| **Run** | One execution of a workflow; explains why an item exists or changed. | The item. |
| **Decision flow** | An InstinctFlow graph: one sub-second choice inside a workflow step. Never waits. | The workflow, which waits for days. |
| **Conversation** | Where the owner asks the Coordinator or a persona. Links to items and workflow versions. | The source of truth for deadlines or completed actions. |
| **Persona** | Coordinator, Budget, Ops, Shopper: a name, a **mandate** (may do without asking / asks first) and one Telegram topic. | A decorative avatar. |
| **Source health** | Per source: checked OK (with time), or **couldn't check** (with last success). | "Nothing new" — never conflated (same rule as the digest's NOT CHECKED). |

## Screens

Grid (desktop): sidebar 212px · main (fluid). The same screen markup reflows to a 390px phone:
side-by-side regions wrap, buttons grow to 44px, the sidebar becomes a 4-tab bar
(Today · Work · Workflows · Team) and Ask moves to the header.

### Today (Home)
Order is fixed and domain-free:
1. **Needs you** — decisions and items whose next actor is the owner. Each card: kind
   (Your move / Question / Approval), the persona that asks, title, one paragraph of context,
   evidence chips, the answer buttons, and a footer saying where else it was asked
   ("Also asked in Telegram › Budget. One answer closes both."). Never a backlog.
2. **Couldn't check** — dashed orange card per failing source, with the last successful check and
   a fix (Reconnect). Healthy sources are one muted line under the team list ("Family mailbox ·
   08:58 · nothing new").
3. **The team is handling** — one row per item owned by a persona or waiting on an outside party:
   persona, title, what we wait for.
4. **Worth a look** — suggestions with their expiry. When one expires it leaves, and one muted line
   says so ("1 suggestion expired Thu 3 Dec without asking you. The bike watch continues.").
- Right column: **Today so far** (timeline; routine activities hidden by default, "Show routine (n)")
  and **Done recently** (four lines, then "All done work").

A list, not a board: the only grouping that matters on Home is *who has the next move*.

### Work and Work detail
- Work: tabs Open / Done / All; columns Item · Next move · Waiting for · When. Done rows are dimmed.
- Detail, always in this order:
  - **Next move / Waiting for / Why** (the three questions), with the item's actions.
  - A pending **decision** tied to the item, same component as on Home.
  - **Domain facts** in a key/value block (title varies: Bill, Watch, Incident, Form, Renewal).
  - Optional **domain block**: price checks and suggestions (watch); what Ops checked, the
    proposed repair with why/mandate/risk, or the outcome (incident).
  - Right: **Source and evidence** (mail, PDF, run link) and **Handoffs** (who did what, when —
    no transcript).

### Workflows and Studio
- Library groups: Needs attention (failing) · Active · Draft · Paused. A failing row names the
  source problem.
- Studio header: name, state, version, owner persona, trigger, permission chips **May** / **Never**
  (a newly granted permission is outlined).
- Tabs:
  - **Workflow** — vertical lane of typed steps: On event, Decision flow, Create, Schedule, Wait,
    Call workflow, Act, Record activity, Ask. Waits are drawn dashed: a run can sit there for days.
  - **Decision flow** — the InstinctFlow canvas (same node anatomy, run strip, taken wires, Replay
    bar as `INSTINCTFLOW.md`), with samples from real runs (#41 invoice, #42 receipt).
  - **Runs** — one row per run with its path and status; links to the item it created.
- **Change it with the Coordinator** (side panel): the owner asks, the Coordinator asks one
  clarifying question with answer buttons, then shows a classification banner, the TOML **diff**
  (vN → vN+1), **test cases** replayed on past runs and edge cases, and the effect on open work.
  - *Ordinary change* ("remind me two days earlier"): same permissions → **Activate vN+1**.
  - *New permission* ("delete confirmation emails after keeping the receipt"): orange banner, the
    added `[permissions]` line in the diff, and an explicit grant checkbox before **Grant and
    activate**. Trash (recoverable) is proposed before permanent delete.
  - After activation: Revert; the change shows on the workflow, the persona card, the affected
    item ("Reminder … (moved by v4)") and in Telegram › Budget.

### Team and channels
- Persona cards: topic, role, **Without asking**, **Asks you first**, workflows owned, open items.
- Telegram group "Home": General → Coordinator (digest + what you ask there), Budget → Budget,
  Tech → Ops, Shopping → Shopper.
- Routing rule: a proactive question goes **only** to the owning persona's topic, never also to
  General. Answering on any surface closes it everywhere; the other surface shows how
  ("✓ … — answered on the web").
- Recently routed (with live state) and Conversations (each linked to what it created or changed).

### Ask
The Coordinator conversation (same as Telegram › General). Its answer embeds live rows read from
Work, so it can't go stale.

## The four journeys in the prototype

| Journey | Try | What to see |
| --- | --- | --- |
| Budget, long-running obligation | Mark paid (Home, detail, or Telegram › Budget) → Simulate › Receipt arrives | Reminder cancelled; receipt attaches to a **done** item, which stays done. |
| Budget, ambiguous receipt | Mark paid → Simulate › Ambiguous receipt → answer in Telegram (or the web) | One question, both surfaces; answered once, the other shows the answer and origin. |
| Shopping, a watch | Simulate › +3 days (or Not now) | The offer leaves Today on its own; the watch item stays Watching. |
| Ops, delegated incident | Approve / Not now, or Simulate › photo-sync recovers | Recovery withdraws the request: "Recovered without intervention", no stale button, in both places. |
| Routines and source health | Today › Couldn't check; Show routine | Backup check is an activity, not a task; a failing source differs from "nothing new". |

## What is shared, what is domain-specific

Shared across every domain (Home and Work never mention a domain):
- **Work item shell**: title, status chip, persona, next actor, waiting for, why, due/when.
- **Decision card**: kind, asker, context, evidence chips, one-gesture options, "also asked in".
- **Suggestion row** with expiry; **team row**; **source health row**; **timeline event**
  (activity vs item event, with a link when it touches an item).
- **Detail skeleton**: next move → decision → facts → optional domain block → evidence → handoffs.
- **Workflow lane** step kinds, **runs** list, **Coordinator edit** (clarify → diff → tests →
  activate/grant).

Domain-specific, plugged into the shell:
- The **facts** (amount, payee, reference, reminder, receipt / target, shops, checks / service,
  impact, mandate).
- One optional **domain block**: price history and suggestions (watch); diagnostics, proposed
  repair and outcome (incident). A bill needs none.
- Evidence types (invoice PDF, product page, logs) and decision options.

## Adding a workflow without redesigning

A new workflow supplies: its steps (from the fixed step kinds), its permissions, the persona that
owns it, and — only if it creates items — a facts list and optionally one domain block.

- *School calendar reminders* (in the prototype, Draft): a schedule-based workflow with no mail.
  It reads an ICS feed, runs `needs-prep`, and either creates an item due the day before (same
  work item shell, facts "Event / Bring / Day") or records a digest line. Home shows its items in
  Needs you and its activities in the timeline; nothing on Home changes.
- *Nightly backup check*: never creates a task. It records activities; only a failure calls
  `open-incident`, which produces an Ops incident using the existing incident block.

## Interactions and state (prototype)

Single client state, shared by the web app and the Telegram panel:
`paid, paidVia, receipt (clear|ambiguous), rAns, rVia, offer (active|dismissed) + day,
incident (open|approved|declined|recovered), entOk, swimDone, earlier, delRule, edit{scn, step,
choice, grant}, log[]`. Every action appends a timeline event and may show a toast with Undo
(mark paid, hide suggestion). Derived per render: items, needs, suggestions, team rows, source
health, workflow version and steps, runs, graph, Telegram messages per topic.

Rules worth keeping in the real implementation:
- A decision is one record with `answered_via` and `answered_at`; every surface renders from it
  and edits its own message (Telegram `editMessage`) instead of posting a second one.
- A recovery or any event that makes a question moot **withdraws** it (`withdrawn_reason`); the
  UI shows the reason, never a dead button.
- Items are closed by their own condition (paid, healthy 24 h), never by a late event: late
  evidence attaches to the closed item.
- Suggestions carry `expires_at`; expiry is silent and keeps the parent watch active.
- Source health is per source with `last_ok_at`; "couldn't check" is a state, not an empty result.
- Workflow edits are versions with a diff, replayed test cases and a permission delta; a
  non-empty delta needs an explicit grant.

## Motion and feedback

Motion exists only where state changes under the owner's eyes; everything used many times a day is
instant.

| Moment | Motion | Why |
| --- | --- | --- |
| A decision is answered, approved, withdrawn (web or Telegram) | Its options fold away (260ms, `cubic-bezier(0.23,1,0.32,1)`) and an acknowledgement line appears **in the card** ("Answered in Telegram: …", "Withdrawn — recovered without intervention", "Marked paid · Undo"). After 5s the card folds shut (220ms) and the cards below close the gap together. | Feedback where the owner acted, and proof the other surface agreed. No toast for these. |
| A new decision, source problem or suggestion appears | The slot opens from zero height (260ms) and pushes siblings down. | One entrance per container, no stagger. |
| A Telegram message arrives; a message is edited by an answer elsewhere | New bubble rises 6px with a fade (240ms); an edited note flashes the accent tint (1.4s ease-out). | Makes "answered on the web" visible in Telegram. |
| New timeline event, handoff, Coordinator reply, diff | Rise + fade, once (240ms). Arrival is tracked by key, so revisiting a screen never replays it. | |
| Toast (simulation narration only) | Enters from below at 400ms `ease`, leaves in 180ms, auto-hides after 4.5s. Always mounted, so it can leave. | Exit faster than entry. |
| Buttons, Telegram inline buttons | `scale(0.97)` on press, 160ms. Hover only under `(hover: hover) and (pointer: fine)`. | Press feedback; no sticky hover on touch. |
| Navigation, tabs, segmented controls, screen switches | None. | High frequency. |

Prototype-only workaround: folds are `grid-template-rows: 1fr ↔ 0fr` on fixed slots (one slot per
kind of decision), because the `.dc.html` runtime keys lists by index and cannot animate a leaving
element; a shut slot is `visibility: hidden`, so its buttons leave the tab order. **In the app, use
motion's `AnimatePresence mode="popLayout"` with `layout` on the siblings instead** (see *Build
with*). Under `prefers-reduced-motion: reduce`
movement is dropped and only opacity remains. `:focus-visible` shows a 2px accent ring; times and
amounts use tabular figures.

## Build with (decided 2 Dec 2026, updated 6 Dec 2026)

**Principle: reuse proven components before writing any.** A running React reference of every
screen, for this assistant and for WithNav, is in `docs/design/v2/` (read its `README.md`): copy
its patterns and components. The rule, in this order:

1. **Native HTML and CSS first** (Modern Web Guidance): `<details>`/`<summary>` for disclosures,
   `interpolate-size: allow-keywords`, `100dvh`, safe areas, 16 px inputs.
2. **Then shadcn/ui on its UI SDK base** (`@ui-sdk/react` behaviour, shadcn *nova* style, WithNav
   tokens), copied into `src/components/ui/`.
3. **Never hand-roll** a dialog, menu, popover, select, toast, command list, tabs, switch,
   slider, checkbox or radio.

Why the UI SDK base: same shadcn components, and every one of them is readable and usable by an
agent through UI SDK's bridge (`createAgent`, WebMCP), so an assistant can act in this UI without
screenshots, and the owner keeps the last word (see *Owner-only actions*).

### Stack

| Layer | Choice | Note |
| --- | --- | --- |
| App | React + TypeScript + Vite | Same as WithNav's webui |
| Data | TanStack Query, SSE | Same patterns as `webui/src/api/` (`queries.ts`, `sse.ts`) |
| Styling | Tailwind CSS v4 | Import the shadcn style into the `components` layer so utilities win |
| Components | shadcn/ui, **UI SDK base** (`@ui-sdk/react`, beta) | Copied into `src/components/ui/`; `Textarea` wrapped on UI SDK so agents see it |
| Toasts | **UI SDK Toast** (shadcn `toast`) | Replaces Sonner: Sonner is invisible to agents. `action` for Undo |
| Bottom sheet on phone | **UI SDK Drawer** | Replaces Base UI Drawer / Vaul |
| Enter/exit and list motion | motion (`AnimatePresence`, `layout`) | CSS transitions for everything simpler |
| Animated numbers | NumberFlow | The Needs-you count |
| Command menu | **UI SDK Command** (shadcn `command`) | Replaces cmdk; no open animation |
| Segmented control | UI SDK `SegmentedControl`, styled locally (`seg.tsx`) | shadcn has none yet |
| Graph | `@xyflow/react` | Already used by WithNav's Studio |
| Icons | Phosphor (`@phosphor-icons/react`) | Replace the icon placeholders of copied code |
| Fonts | `@fontsource` Bricolage Grotesque, IBM Plex Sans, JetBrains Mono (latin, latin-ext) | |
| Agent bridge | `@ui-sdk/react/agent`: `createAgent` + `registerTools` | One agent for the app |

Not used: **Radix**, **Sonner**, **cmdk**, **Vaul**, **Magic UI, Aceternity, RareUI** and the
decorative parts of **21st.dev**. Beautiful UI stays a source of layout ideas only (it publishes no
install or dependency list).

### Owner-only actions

A control only the owner may use carries `data-agent-confirm="<one sentence>"`, written from the
data on screen ("Marks the November after-school invoice (€148.60) as paid, which cancels its
reminder"). When an agent presses it, the bridge's `allow` asks the person; nothing happens without
a yes. Put it on the button that commits, never on the one that opens a dialog. Owner-only here:
paying or marking paid, answering a receipt question, approving a repair, signing, granting a
workflow permission. Refusals ("Not now", "Reject") are not marked. Name every control with its
object so labels are unique. A modal makes the page behind it read-only for the bridge.
Prototype-only controls are `data-agent-hidden`.

### Modern Web Guidance

Install it for the coding agent: `claude plugin install modern-web-guidance@claude-plugins-official`
(or `/plugin marketplace add GoogleChrome/modern-web-guidance`,
`/plugin install modern-web-guidance@googlechrome`, `/reload-plugins` in a session). Set the
project's Baseline target in `AGENTS.md`.

### Theme: WithNav tokens → shadcn variables

shadcn reads a fixed set of CSS variables; set them from the WithNav theme of the moment. Check the
names against the shadcn version installed.

| shadcn variable | WithNav token | Note |
| --- | --- | --- |
| `--background` / `--foreground` | `--bg` / `--tx` | |
| `--card`, `--popover` (+ `-foreground`) | `--sf` (+ `--tx`) | |
| `--primary` / `--primary-foreground` | `--ac` / `--acfg` | The brand accent |
| `--secondary`, `--muted` | `--pn` | |
| `--muted-foreground` | `--mu` | |
| `--accent` / `--accent-foreground` | accent at 15% (`--tint`) / `--tx` | In shadcn, *accent* is the hover and selected background, not the brand colour |
| `--destructive` | `--rd` | |
| `--border`, `--input` | `--bd` | |
| `--ring` | `--ac` | Focus ring |
| `--radius` | 8px | Controls 6px, pills 10px |
| `--sidebar*` | `--pn`, `--tx`, `--tint`, `--bd` | |
| extra: `--color-ok/-warn/-info` | `--gr`, `--or`, `--bl` | Add with Tailwind `@theme inline` |
| extra: `--color-persona-*` | `--nav`, `--lux`, `--vig`, `--car` | Persona marks only |

### Element → component

| In the prototype | Build from | Reuse also |
| --- | --- | --- |
| App shell, sidebar, phone tab bar | shadcn `Sidebar` (becomes a sheet on phone) + a small bottom tab bar | |
| Buttons, segmented controls | shadcn `Button`, `ToggleGroup`, `Tabs` | |
| Decision card (Needs you) | shadcn `Card` + `Button`; layout ideas from Beautiful UI's *Approval Card* | WithNav `PermissionCard`: its states (waiting, sending, answered, error, outcome line) are the same lifecycle |
| Answered / withdrawn line, then the card leaves | motion `AnimatePresence mode="popLayout"`, `layout` on siblings | Replaces the prototype's fixed slots |
| Evidence chips | shadcn `Badge` (outline) + `Tooltip` with the full value | |
| Toasts, global Undo | UI SDK Toast, `action` for Undo | Replaces WithNav's hand-made `UndoToast` pattern |
| Undo after answering a decision | Inline in the card, not a toast | |
| Work list | shadcn `Table`; Beautiful UI *Task Rows* / *Filter Table* for the Done tab later | |
| Work detail: evidence, handoffs | shadcn `Card`, `Separator`; Beautiful UI *Context Cards* for evidence | WithNav `VersionTimeline` for the handoff list |
| Phone: work detail | A pushed screen inside the app (the v2 reference); UI SDK Drawer for true sheets | |
| Workflow lane | Plain list on the tokens; no library needed | |
| Decision-flow graph | `@xyflow/react` | WithNav Studio's card anatomy (`studio/canvasModel.ts`, `meta.tsx`) |
| Workflow diff | Beautiful UI *Diff Table*, or the diff lines of WithNav `PermissionCard` | |
| New-permission grant | shadcn `Checkbox` + `Label`; `AlertDialog` for a permanent delete | WithNav `ConfirmDialog` rule: focus on Cancel when destructive |
| Coordinator edit panel, Ask | Beautiful UI *Chat* + *Prompt Bar* | |
| Loading states | shadcn `Skeleton`; Beautiful UI *Loading State* | |
| Counts and prices | NumberFlow | |
| Browser notification when something needs you | | WithNav `lib/notify.ts`: one notification per question, closed when answered anywhere |
| Relative times | `Intl.RelativeTimeFormat` | |

Beautiful UI publishes no install command or dependency list: read each component's code before
copying it.

### Bringing WithNav along (later)

The v2 reference (`docs/design/v2/`, product *WithNav*) shows every WithNav screen rebuilt on the
same stack: Session, Waiting for you, palette, model picker, subagent, Pipeline, InstinctFlow,
Settings, Memory, Projects. Migrate in small steps; none of the first ones needs Tailwind:

1. The mobile baseline below (16px inputs, hover gated to mice, no tap flash, safe areas).
2. UI SDK Toast in place of `UndoToast` and ad-hoc toasts.
3. UI SDK under `ConfirmDialog`, `lib/drawer.tsx` and the menus; UI SDK Command under `CommandPalette`.
4. Then shadcn/ui and Tailwind screen by screen, starting with a new screen rather than a rewrite;
   mark Once/Always on permission cards and Accept on memory proposals as owner-only.

## Mobile baseline (Emil's `mobile-native`)

Ship before the first component:

```html
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover, interactive-widget=resizes-content" />
<meta name="theme-color" media="(prefers-color-scheme: light)" content="<header colour, light>" />
<meta name="theme-color" media="(prefers-color-scheme: dark)" content="<header colour, dark>" />
```

```css
html { -webkit-tap-highlight-color: transparent; -webkit-text-size-adjust: 100%; overscroll-behavior: none; }
input, textarea, select { font-size: 16px; }              /* below 16px, iOS zooms on focus */
button, a, [role="button"] { touch-action: manipulation; }
button, [role="button"] { user-select: none; -webkit-user-select: none; }
@media (hover: hover) and (pointer: fine) { /* every :hover rule lives here */ }
```

- App shell height `100dvh`, never `100vh`; the phone tab bar and the sheet pad with
  `env(safe-area-inset-bottom)`, the header with `env(safe-area-inset-top)`.
- Inner scroll areas (lists, the Coordinator panel) get `overscroll-behavior: contain`.
- `theme-color` follows the app theme when it is switched in the app, not only the OS setting.
- Never `user-scalable=no` or `maximum-scale=1`.
- To confirm on a real phone (emulation does not reproduce them): tap delay, sticky hover, safe
  areas, keyboard over the prompt bar.

Seen in WithNav's webui today, to fix in step 1 above: inputs inherit 13px (iOS zoom on focus), 23
ungated `:hover` rules, no tap-highlight reset, no `viewport-fit=cover` or safe-area padding.

## Worst case (Emil's `break-ui`)

The prototype's **Data** switch renders every screen with worst-case values (long official names,
unbreakable file names and email addresses, long product and company names, a four-figure amount)
and with empty data. What broke, and what the app must do:

| # | Severity | Field | Worst-case value | What happened | Rule for the app | Prototype |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | Broken | evidence chip | `Facture_Periscolaire_Novembre_2026_FAC-2026-11-PERI-000412_JEAN-JAURES_ELEMENTAIRE_definitif(1).pdf` | Chip ran past the card edge, extension lost | Truncate file names **in the middle** (keep the extension), full name in a tooltip and in the detail view | fixed |
| 2 | Broken | next actor in Work | `Mutuelle d'Assurance des Instituteurs et Professeurs de France (insurer)` | No-wrap name pushed the When column onto its own line | Actor names wrap (`min-width: 0`), dot top-aligned | fixed |
| 3 | Ugly | decision title | a two-line bill title | The chevron drifted to the card's right edge | Chevron inline after the last word | fixed |
| 4 | Ugly | empty lists | no team work, no suggestion, quiet day | Bordered empty box, or a header with nothing under it | Every list has an empty sentence that says what would appear there | fixed |
| 5 | Ugly | layout gaps | a source back in reach, folded away | A 24px gap stayed where it was | Spacing belongs to the element that leaves | fixed |
| 6 | Fragile | source name | `famille.wisniewska-oberhauser@messagerie-familiale.example` | Wrapped only thanks to its hyphens | `overflow-wrap: anywhere` on names and addresses; prefer a user label ("Family mailbox") with the address secondary | fixed |
| 7 | Fragile | Work tabs | Empty data | Counts stayed at "Open · 5" | Counts come from the same query as the list | fixed |

Decisions taken (change them if you disagree): file names truncate in the middle on cards and wrap
in the detail view; titles and actor names wrap, never truncate; amounts and dates never truncate.
Still to test in the app, which the prototype cannot show: 200% zoom, non-Latin names, a
1,000-item Done list (virtualise or paginate), and translated (French) labels, about 30% longer.

## Motion review (Emil's `review-animations`)

| Before | After | Why |
| --- | --- | --- |
| Handoffs and workflow steps rose in on the first visit to a screen | Every existing entry is registered at load; only entries that arrive while you look animate | Opening a screen is frequent: navigation never animates |
| Data switch made everything rise | Switching datasets is instant | Chrome, not content |

Kept as is: press `scale(0.97)` 160ms, folds 260ms in / 220ms out with `cubic-bezier(0.23,1,0.32,1)`,
toast 400ms `ease` in / 180ms out, hover gated to mice, reduced motion keeps opacity only. The fold
animates row height, which is the documented accordion exception. Verdict: approve.

## Design tokens

WithNav tokens and fonts (`README.md`, Design tokens — themes), default **Moss Light** for a calmer,
personal feel; all four families and dark modes work. Personas reuse the crew colors as small
square marks only: Coordinator `--nav`, Budget `--lux`, Ops `--vig`, Shopper `--car`. Status color
is reserved for: accent (needs you, selected), orange (couldn't check, new permission), red
(failing workflow, failed check), green (done, passed). The prototype draws icons as inline SVG;
the app uses **Phosphor** (already a WithNav dependency, and the brand book's icon set).

## Not decided here

- Product name and mark (the prototype uses a neutral two-circle mark; the brand book reserves the
  maritime metaphor and the WithNav logo).
- Whether the owner can reassign a topic to another persona from the web (shown read-only).
- Retention of mail bodies and evidence (the crate README flags it as open).
