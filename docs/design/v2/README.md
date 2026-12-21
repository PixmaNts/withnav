# Design v2 — personal assistant and WithNav, in React

A **design reference you can run**, for both products, built only from proven components. It is not
the product: all data is mock, nothing talks to a server. The agent that writes the real code
should copy patterns and components from here, not the mock data.

- `index.html` in `dist-single/` opens in any browser, offline, no install.
- Source: `npm install`, then `npm run dev` (or `npm run build`, `npm run build:single`,
  `npm test`, `npm run typecheck`).

The bar at the top belongs to the prototype, not to the products: **Product** (Personal assistant,
WithNav), **Screen**, **Width** (Desktop, Phone 390 × 844), **Data** (Demo, Worst case, Empty),
**Theme** (Moss, Tide, Ayu, Nord × Light, Dark) and **Agent bridge** (see below).

## What is in it

**Personal assistant** (`src/assistant/`): Today, Work, Work detail, Workflows, Studio (steps,
decision flow on `@xyflow/react` with replay, runs, change with the Coordinator: clarifying question
→ diff → test cases → activate, with a permission grant for a new permission), Team & channels,
Ask, and a simulated Telegram panel. A *Simulate* box (receipt arrives, ambiguous receipt, photo-sync
recovers, jump to Friday, reset) plays the four journeys of `../ASSISTANT.md`. The rules live in
`src/assistant/model.ts` and are tested in `model.test.ts`.

**WithNav** (`src/withnav/`): Session (transcript, tool list, reasoning, permission card with the
parallel Metacognition review in every state, compound command split, Hold for me, protected
calls, remark with verdicts, wake with the change, subagent result, goal note, remembered and
proposed lines, question card, composer with the model picker), right panel (Goal, Ledger, Memory,
Intent with drift, Crew, Extensions, Config), Waiting for you (all workspaces, the notification,
mute per session), Command palette, Model picker, Subagent view, Pipeline editor with Replay,
InstinctFlow studio (flow list, canvas, inspector, run bar, TOML view), Settings (Gateways,
Layers, Permissions, Subagents, Appearance), Memory (Needs you, filters, list, detail with quote,
versions and diff, relations, seen by, actions with Undo) and Projects (groups, worktrees,
sessions, history, the new-project question).

## The rule: three levels, in this order

1. **Native HTML and CSS first** (Modern Web Guidance). Disclosures are `<details>`/`<summary>`
   with `interpolate-size: allow-keywords` and `::details-content` for the height animation
   (reasoning, model groups, history, catalogue). Phone safe areas, `100dvh`, 16 px inputs.
2. **Then shadcn/ui on the UI SDK base.** Every interactive part is a component from
   `src/components/ui/`, copied from shadcn's `ui-sdk` base (behaviour from `@ui-sdk/react`,
   style from shadcn's *nova* style, colours from the WithNav tokens). Each one is visible to agents
   through the bridge, with its name.
3. **Never hand-roll** a dialog, menu, popover, select, toast, command list, tabs, switch,
   slider, checkbox or radio. The only local component is `src/components/seg.tsx`, a styled UI SDK
   `SegmentedControl` (shadcn has none yet).

Other libraries, each for one job: `motion` (the Needs-you list: `AnimatePresence mode="popLayout"`),
NumberFlow (counts), `@xyflow/react` (graphs), Phosphor (icons), `@fontsource` (fonts),
`tw-animate-css` (enter/exit keyframes), `cn` (class names).

Changed from the 2 Dec decision, because the UI SDK base exists: **UI SDK Toast instead of Sonner,
UI SDK Command instead of cmdk, UI SDK Drawer instead of Base UI's/Vaul**. Same jobs, and agents
can see them; Sonner and cmdk are invisible to the bridge.

## Owner-only actions and the agent bridge

`src/agent/bridge.ts` creates one agent with `createAgent` and registers it as WebMCP tools. An
agent reads the page as named components and acts through them, without screenshots. Try it with
**Agent bridge** in the top bar: each screen has scripted tasks, and the list shows what an agent
sees.

A control that only the owner may use carries `data-agent-confirm="<sentence>"`: the sentence says,
from the data on screen, what will happen. When an agent presses it, `allow` stops and asks the
person (the dialog *An agent wants to act for you*); without a yes, nothing happens. Marked here:

- Assistant: Mark paid, the receipt answers, Approve the repair, Mark signed and sent, the
  new-permission grant in Studio.
- WithNav: Once and Always on every permission card, Accept on a memory proposal.

Ordinary actions (hide a suggestion, a remark verdict, filters, a subagent Stop) run directly.
Reject and Not now are not marked: refusing is always safe. The prototype's own controls (top bar,
Simulate, the Telegram stand-in, the bridge panel) are `data-agent-hidden`.

Rules that matter when building: put `data-agent-confirm` on the button that commits, not on the
one that opens a dialog; name every control (`aria-label` with the object, e.g.
`Mark paid — Pay after-school care · November`) so labels are unique on the page; the bridge acts only
on what is in front, so a modal makes the page behind it read-only (that is why the bridge panel is
not a modal).

## Emil's rules, as applied

- Press feedback `scale(0.97)` on buttons, 160 ms, `cubic-bezier(0.23, 1, 0.32, 1)`; off under
  reduced motion.
- No animation on things used many times a day: the palette opens instantly, segmented controls
  don't slide, tabs don't animate, list rows don't stagger.
- Needs-you cards: an answer turns the card into a line in place (with Undo when Undo is honest);
  a card that leaves stops taking space at once (`popLayout`). Exit 120 ms, enter 220 ms.
- Hover styles only for mice; no tap highlight; inputs at 16 px on touch screens.
- Worst case: long names wrap (`overflow-wrap: anywhere`), file names keep their extension
  (`midTrunc`), nothing is clipped. Empty: every screen has a calm empty state with one next step.
- The phone frame is a size, not a fake phone: no status bar; overlays stay inside the frame.

## Install Modern Web Guidance (for the coding agent)

From the official Claude plugins marketplace (Chrome's docs, December 2026):

```sh
claude plugin install modern-web-guidance@claude-plugins-official
```

Or inside a Claude Code session, from Chrome's own marketplace:
`/plugin marketplace add GoogleChrome/modern-web-guidance`, then
`/plugin install modern-web-guidance@googlechrome`, then `/reload-plugins`. With no Baseline target
set for the project it assumes *Baseline Widely available*; add the target to `AGENTS.md` or
`CLAUDE.md`.

## Files

| Path | What |
| --- | --- |
| `src/shell/shell.tsx` | The prototype bar, phone frame, agent bridge panel, confirm prompt |
| `src/agent/bridge.ts` | `createAgent` + `registerTools`; owner-only confirm |
| `src/styles/` | Tailwind v4 entry, shadcn *nova* style (in the `components` layer so utilities win), WithNav themes → shadcn variables |
| `src/components/ui/` | shadcn `ui-sdk` base, unchanged except Phosphor icons and `Textarea` on UI SDK |
| `src/assistant/` | Model, rules, screens |
| `src/withnav/` | Mock data from `docs/design/*.md` and `webui/src`, screens |
