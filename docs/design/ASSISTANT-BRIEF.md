# Brief: build the personal assistant's web UI

> **Historical brief, December 2026; not kept up to date.** The assistant exists: see [the product specification](../architecture/assistant-engine.md) and [its README](../../crates/assistant/README.md).

For the agent that writes the code. The design and every decision are in `ASSISTANT.md`, next to
this file; this page says where things are, what exists today, and what to do first.

## Where things are

- Repository: `PixmaNts/withnav` (local checkout `~/dev/Navai`). Work in the **`feat/assistant`**
  worktree, `~/dev/Navai-worktrees/assistant`. Read `AGENTS.md` and `CONTEXT.md` there first.
- Design reference: **`docs/design/v2/`**, a runnable React reference built on the decided stack
  (open `v2/dist-single/index.html`, or `npm install && npm run dev` in `v2/`; read `v2/README.md`).
  Copy its components, layout and rules; replace its mock data. The earlier
  `docs/design/Personal Assistant.dc.html` and `docs/design/ASSISTANT.md` hold the reasoning.
- The same prototype on a Claude Design canvas, owner-only:
  https://claude.ai/artifact/4eDJytLLabKf8omJUf1HJC
- Backend: `crates/assistant` (read its `README.md`). The shared session harness is
  `crates/withnav-harness`.

## What exists today, and what does not

`crates/assistant` runs one routine: fixture mail → analysis → daily digest, with source health and
digests in `data/work.db`. There is **no** HTTP API for the UI, no work items, decisions,
reminders, general workflows, personas or Telegram adapter. Do not write UI code that assumes
them: start on a mock data layer (WithNav's webui does the same for the Studio,
`webui/src/studio/mock/`) shaped like the state model and rules in *Interactions and state* of
`ASSISTANT.md`, so the real API can replace it later behind the same queries.

## Decisions already taken (do not reopen)

- **Reuse proven components before writing any**, in three levels: native HTML/CSS first, then
  shadcn/ui on its **UI SDK base**, never hand-rolled controls. Stack: React + TypeScript + Vite,
  Tailwind CSS v4, shadcn/ui (UI SDK base, *nova* style), UI SDK Toast, Command and Drawer,
  motion, NumberFlow, `@xyflow/react`, Phosphor icons, TanStack Query. Full table in *Build with*.
- **Owner-only actions** carry `data-agent-confirm` (see *Build with*); the app registers one agent
  with UI SDK's `createAgent`.
- Not used: Radix, Sonner, cmdk, Vaul, Magic UI, Aceternity, RareUI.
- Install Modern Web Guidance before starting:
  `claude plugin install modern-web-guidance@claude-plugins-official`.
- WithNav's own webui (`webui/`) is **not** changed in this work; it follows the same principle
  later.
- Copy and vocabulary in English, as in the prototype (Work item, Decision, Suggestion, Activity,
  Workflow, Run, Persona, Source health).

## Ask the owner before starting

1. Where the front end lives (a new top-level folder such as `assistant-web/`, or under
   `crates/assistant/`), and whether the `assistant` binary serves it embedded, as `nav web` does
   for WithNav.
2. Whether a simulated Telegram panel is wanted in development (the prototype has one to show that
   one answer closes a decision on both surfaces).

## Suggested order

1. Scaffold: start from `docs/design/v2/` (Vite, Tailwind v4, shadcn UI SDK base, theme mapping, fonts,
   Phosphor, the **mobile baseline** of `ASSISTANT.md`.
2. Mock data layer and queries (TanStack Query), with the rules: one decision record answered once,
   withdrawn decisions, items closed by their own condition, silent suggestion expiry, per-source
   health with `last_ok_at`.
3. Today, then Work and Work detail (desktop and 390px phone; detail as a pushed screen on phone).
4. Decision answer flow with the in-card acknowledgement and `AnimatePresence mode="popLayout"`.
5. Workflows, Studio (lane, decision-flow graph on `@xyflow/react`, runs, Coordinator edit with
   diff, tests and permission grant).
6. Team and channels, Ask.
7. A dev-only **Demo / Worst case / Empty** data switch with the fixtures of *Worst case*.

## Done means

- The four journeys of `ASSISTANT.md` work end to end on the mock data, on desktop and at 390px.
- Worst-case and empty fixtures render without overflow, clipped actions or empty boxes.
- Reduced motion keeps opacity only; hover styles are gated to mice; inputs are 16px.
- The repository's checks pass, and the web UI has its own build and tests (vitest, like `webui/`).

Emil Kowalski's skills are installed for this account: `/emil:prototype` is worth running on the
decision card before settling it; run `/emil:break-ui` and `/emil:review-animations` before the
pull request.
