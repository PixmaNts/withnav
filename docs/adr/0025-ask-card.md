# An `ask` step pauses a run for one owner decision, answered on a card

Date: 2026-12-16

Status: Accepted. Specification: [bosco-engine.md](../architecture/bosco-engine.md) §4.2,
§6.3; [01-execution-core.md](../architecture/bosco-tech/01-execution-core.md) §8;
[03-definitions.md](../architecture/bosco-tech/03-definitions.md) §2. Related:
[0017](../adr/0017-assistant-generic-engine.md), [0023](../adr/0023-task-steps-composable.md),
[0024](../adr/0024-workflow-modification.md).

## Context

The workflow schema had already declared `askStep` (`id`, `ask: {context, options, on_answer,
on_refused, urgent}`) and the card table already stored a `Subject::Step { run_id, node_id,
iteration }` with a unique `request_id`, but nothing ran the step: the validator refused it as an
unregistered executor, `SUPPORTED_STEPS` omitted it, the driver had no branch, and a step card's
answer only recorded the option without resuming the run. The `waiting` run state and the
`Running --Wait--> Waiting --Resume--> Queued` transitions already existed in `run.rs`, unused.

## Decision

- **`ask` is a first-class step.** It evaluates `context` (an N0 value expression, validated like a
  `transform` argument) against the visible scope, offers 1–4 option strings, and branches into
  `on_answer[option]` or `on_refused`. The validator is extended to check the context, the option
  bounds (1–120 non-blank characters), and that `on_answer`'s keys are exactly the options; the
  branch walk (`blocks::arms`) treats `on_answer` and `on_refused` as arms, so output coverage and
  scope work as for `if`/`decide`. An `ask` step exposes no readable result (`blocks::result_type`
  returns `None`): the branch it takes is the outcome; the answer is stored only as the run's node
  result for its history.
- **Waiting is a persistent park.** When a run reaches an `ask` step with no card, the driver
  creates one `Subject::Step` card (request holding exactly `context`, `options` and `urgent`)
  and, in the same writer transaction, releases the claim into `waiting` without advancing the
  position. The card id is `fresh_id`; its deterministic `request_id` is
  `ask:{run}:{node}:{iteration}`, collision-safe because `request_id` is unique and each (run,
  node, iteration) is claimed by one driver at a time. The deadline follows the existing card
  rules (one hour, or one hour after quiet hours end for a non-urgent card). Waiting does not
  consume the run's execution allowance: no checkpoint charges active time for the wait.
- **The card is the single source of the outcome.** Answering a step card is one compare-and-swap
  (`record`) on `pending`, so of two concurrent answers (web and Telegram, or across a restart)
  exactly one applies. On accept, the run moves `waiting -> queued` in the same transaction as the
  answer; a refusal and expiry both resume into `on_refused`. Expiry is a store operation that
  marks each overdue pending step card `expired` and requeues its run together, run at the start of
  every drain (and therefore on each existing periodic worker's tick). A withdrawn card (a run
  cancelled while waiting) ends the run cancelled and never blocks.
- **Resume never duplicates a card.** The driver re-reads the card by `request_id` when it reaches
  the step; only a missing card is created. A pending card re-parks; an answered, refused, expired
  or withdrawn card resolves to its branch. A crash or reopen preserves the card and the `waiting`
  run, and answering after a reopen resumes it without a second card.
- **No N0 result, no Telegram in this phase.** `ask` promises no `ask.answer`; later steps read only
  the outputs the branch writes. Telegram buttons for step cards are a later phase; the web app
  is the only answer surface now, and the existing Telegram path still ignores step cards.
  (Replaced by the next point for Telegram.)

- **Telegram phase 2.** A pending ask card is also sent to the owner on Telegram: to the
  configured private chat, or to the forum's General topic when no private chat is configured.
  The message carries the step name, the evaluated context as bounded untrusted JSON, the
  deadline, an urgent marker and an inline keyboard with one button per option plus « Refuser ».
  `callback_data` is `ask:<card_id>:<index|r>` (under Telegram's 64-byte bound), so the card id
  and choice travel without the binding or context; the channel looks the card up through the
  Engine and answers it with `Surface::Telegram`. Only callbacks from the configured owner in an
  accepted chat are handled; each is acknowledged best effort, a valid answer uses the same
  compare-and-swap as the web app (one answer across surfaces) and triggers the event-run drain,
  and the keyboard is cleared after answering or expiry. `telegram-state.json` records the ids of
  cards already sent (`asks_sent`, old state files still load); the set is pruned to still-pending
  cards, a failed send is retried on the next sweep unless Telegram refused the card, which then waits on the web app, and a card answered on the web is never sent.
  A click on an expired card marks it expired, requeues its waiting run and resumes into
  `on_refused`; Telegram does not accept free text as an answer and still refers the owner to the
  web app for permission cards.

## Consequences

- One card per (run, node, iteration); an `ask` in a loop would get one card per iteration through
  `iteration` in the subject and `request_id`, but the loop schema still restricts a loop body to
  `task` steps, so this is latent until the loop body is widened.
- A run waiting on a card holds no worker and no allowance; a `queued`-mode workflow keeps its
  turn while its run waits (product-accepted: several pending cards could hold the queue, which is
  unlikely in practice).
- The deadline is timed from the clock read inside the card's writer transaction, so a card is
  never overdue the moment it is created; expiry uses the same comparison an answer uses.
- The owner's answer is decoupled from the run: the store only requeues the run, and the host's
  event-run worker (or the next drain) finishes it, so a slow branch never blocks the answer.

Out of scope when written: Telegram step-card buttons, and `ask` inside a loop body.

## Notes

2026-12-22. Both limits are gone. Telegram sends the buttons, as « Telegram phase 2 » above says, and a loop body
admits `ask`, with one card per iteration.

2026-12-30. The code now calls this card a question (table `run_question`, `run_questions/mod.rs`). What
changed with it:

- It waits one day. There are no quiet hours, and `urgent` is gone.
- « Ignorer » is a third answer on the page: neither a yes nor a no, it takes `on_refused` as an expiry does.
- `choose` can stand in place of `options`: the owner picks one item of a list of at most 20.
- It goes to Telegram only when the workflow has `ask_on_telegram`, and shows its context as text, not JSON.
  `telegram-state.json` keeps the questions sent under `asked`.
- Telegram answers permission requests too.
