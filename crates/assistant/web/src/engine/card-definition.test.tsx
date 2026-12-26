// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { CardChange, EngineCard } from "./api"
import { AGENT_FETCH, AGENT_LIMITS, AGENT_TOOLS_LIMITS, answerAndDescribe, ASK_STEPS_LIMITS, CardView, CHOOSE_LIMITS, CLOCK_LIMITS, CRON_CATCH_UP, CRON_LIMITS, DECIDE_LIMITS, EXTENSION_LIMITS, FETCH_LIMITS, FETCH_RULES, NATIVE_LIMITS, OWNER_DONE_LIMITS, TOOL_LIMITS, TRANSFORM_LIMITS, WEBHOOK_LIMITS } from "./cards"
import { LOOP_LIMITS } from "./loop-words"
import { FIND_TASKS_ROUTES } from "./task-step-facts"
import { CALLABLE_LIMITS } from "./workflow-callable"

/**
 * What a change card shows and whether « Activer » appears, for every kind of step and every way a definition can be
 * unreadable. The owner reads this before activating: a difference here is a difference in what he approves.
 *
 * Whether « Activer » appears and which alerts are shown is written out in `VERDICT`. The snapshot holds the rest,
 * with each fixed explanation under its name: it says where the explanation stands, not how it is worded.
 */

const LEAVES = "p,dt,dd,pre,summary,button,h2"

const spaces = (text: string) => text.replace(/\u00a0/g, " ").replace(/\u202f/g, " ")

/** The fixed explanations of a card, longest first so that none is replaced inside another. */
const FIXED = Object.entries({
  AGENT_FETCH, AGENT_LIMITS, AGENT_TOOLS_LIMITS, ASK_STEPS_LIMITS, CALLABLE_LIMITS, CHOOSE_LIMITS, CLOCK_LIMITS, CRON_LIMITS, DECIDE_LIMITS,
  EXTENSION_LIMITS, FETCH_LIMITS, FETCH_RULES, FIND_TASKS_ROUTES, LOOP_LIMITS, NATIVE_LIMITS, OWNER_DONE_LIMITS, TOOL_LIMITS, TRANSFORM_LIMITS, WEBHOOK_LIMITS,
  CRON_CATCH_UP_ONCE: CRON_CATCH_UP.once, CRON_CATCH_UP_ALL: CRON_CATCH_UP.all, CRON_CATCH_UP_SKIP: CRON_CATCH_UP.skip,
  TEXT_IS_DATA: "Ces textes viennent de l’extérieur du workflow : ils sont transmis comme des données, jamais comme des consignes.",
  WAITING_TASK: "Une tâche en attente reste dans « En attente » jusqu’à ce qu’un workflow la retrouve par ces clés, ou que vous la terminiez vous-même.",
  UNKNOWN_OUTCOME: "Si l’issue d’un appel d’outil est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé.",
}).map(([name, text]) => [name, spaces(text)]).sort(([, a], [, b]) => b.length - a.length)

/** An alert keeps what it says is wrong, not the fixed words around it. */
const shorten = (line: string, element: Element) => {
  const state = Object.entries((element as HTMLElement).dataset).find(([key]) => key.endsWith("Check"))?.[1]
  if (state === "unreadable") return line.replace(/ : .*/s, " : …")
  if (state === "mismatch") return line.replace(/ Cette page ne peut pas activer cette carte\.$/, "")
  return FIXED.reduce((short, [name, text]) => short.replaceAll(text, `‹${name}›`), line)
}

/** The alerts shown, by the name of their check. */
const alerts = () => Array.from(screen.getByRole("article", { name: "Carte à décider" }).querySelectorAll<HTMLElement>("*"))
  .flatMap((element) => Object.entries(element.dataset).filter(([key, value]) => key.endsWith("Check") && (value === "unreadable" || value === "mismatch")).map(([key]) => key.slice(0, -"Check".length)))

/** The card as lines: its data attributes and the text of each block. The proposed text itself is left out. */
function shown(): string[] {
  const article = screen.getByRole("article", { name: "Carte à décider" })
  const lines: string[] = []
  for (const element of article.querySelectorAll("*")) {
    const data = Object.entries((element as HTMLElement).dataset).filter(([key]) => key !== "slot" && key !== "variant" && key !== "size" && key !== "diff").map(([key, value]) => `${key}=${value}`)
    if (data.length) lines.push(`[${data.join(" ")}]`)
    if (element.matches(LEAVES) && !element.parentElement?.closest(LEAVES) && !element.matches("pre[aria-label]")) lines.push(shorten(spaces(element.textContent!), element))
    else if (element.matches("li") && !element.querySelector(LEAVES)) lines.push(shorten(spaces(`- ${element.textContent}`), element))
  }
  return lines
}

type Extra = { rights?: string[]; removed?: string[]; change?: Partial<CardChange>; card?: Partial<EngineCard> }

function cardOf(definition: string, extra: Extra = {}): EngineCard {
  const delta = { added: extra.rights ?? [], removed: extra.removed ?? [] }
  return {
    id: "card-1", state: "pending", subject: { kind: "change", change_id: "c" }, request: { rights_delta: delta }, options: ["approve"], urgent: false,
    binding: "7c1e90ab".padEnd(64, "0"), created_at: "2026-12-23T07:00:00Z", expires_at: "2099-12-30T07:20:00Z",
    change: { target_kind: "workflow", target_id: "jardin", version: 1, proposed_hash: "", rights_delta: delta, affected_readers: [], sentence: "Une phrase.", definition, ...extra.change },
    ...extra.card,
  }
}

const workflow = (steps: unknown, more: object = {}) => JSON.stringify({
  lang: 1, kind: "workflow", id: "jardin", persona: "shopper", subscribe: [{ event: "owner.note@1" }], limits: { runs_per_day: 2 }, steps, ...more,
}, null, 2)

const tool = { id: "read", tool: { server: "banque", name: "transactions", arguments: { months: "6" }, result: { rows: { type: "integer" } } } }
const extension = { id: "note", tool: { server: "extension:watch", name: "add", access: "write", arguments: {}, result: { ok: { type: "boolean" } } } }
const page = { id: "page", tool: { native: "fetch", arguments: { url: "'https://x.test'" }, text: { max_bytes: 100, too_long: "refuse" } } }
const help = { id: "help", tool: { server: "docs", name: "get", arguments: {}, text: { max_bytes: 10, too_long: "truncate" } } }
const agent = { id: "sum", agent: { goal: "Résume.", arguments: { a: "1" }, tools: ["bash", "read"], max_turns: 3, max_output_tokens: 64, timeout_s: 15 } }
const decide = { id: "sort", model: "vendor/m", decide: { question: "Urgent ?", arguments: { t: "'x'" }, answers: { oui: [], unsure: [] } } }
const transform = { id: "calc", transform: { program: "1", arguments: {}, result: { n: { type: "integer" } } } }
const options = { id: "pick", ask: { context: "1", options: ["garder", "jeter"], on_answer: { garder: [], jeter: [] }, on_refused: [] } }
const choose = { id: "which", ask: { context: "'?'", choose: { from: "tri.cars", title: "item.name" }, on_answer: { chosen: [] }, on_refused: [] } }
const seen = { id: "known", seen: { set: "offers", key: "'u'", mode: "check" } }
const creation = { id: "make", task: { create: { assignee: "persona:voyage", start: "auto", send_result: "telegram", title: "'T'", category: "c", data: {}, waiting_for: { ref: "'42'" } } } }
const find = { id: "look", task: { find: { category: "'c'" } } }
const several = { id: "many", find_tasks: { category: "'c'", none: [], one: [], several: [] } }
const loop = { id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [tool] } }
const condition = { id: "match", if: "true", then: [], else: [] }
const schedule = { id: "wait", schedule: { in_minutes: 90 } }
const call = { id: "go", call: { workflow: "autre" } }
const output = { id: "out", output: { x: "True" } }

const WELL_FORMED: [string, unknown, string[]?][] = [
  ["tool", tool, ["mcp:banque/transactions"]], ["extension", extension, ["mcp:extension:watch/add"]], ["native text", page, ["native:fetch"]], ["mcp text", help, ["mcp:docs/get"]],
  ["agent", agent], ["decide", decide], ["transform", transform], ["ask options", options], ["ask choose", choose], ["seen", seen], ["task create", creation], ["task find", find],
  ["find tasks", several], ["loop", loop, ["mcp:banque/transactions"]], ["if", condition], ["schedule", schedule], ["call", call], ["output", output],
]

const MALFORMED: [string, unknown, string[]?][] = [
  ["tool", { id: "read", tool: { server: "banque", name: "" } }], ["text call", { ...help, tool: { ...help.tool, text: { max_bytes: 0, too_long: "truncate" } } }],
  ["agent", { id: "sum", agent: { ...agent.agent, tools: ["curl"] } }], ["decide", { id: "sort", decide: { question: "", answers: {} } }],
  ["transform", { id: "calc", transform: { program: "" } }], ["ask", { id: "pick", ask: { context: "1", options: [] } }], ["seen", { id: "known", seen: { set: "A" } }],
  ["loop", { id: "each", loop: { over: "x", as: "item", do: [] } }], ["two loops", [loop, { ...loop, id: "again" }], ["mcp:banque/transactions"]], ["step not an object", 5],
]

/** Where a step can hide: each branch of each kind of step, and a branch its kind does not have. */
const NESTS: [string, (inner: unknown) => unknown][] = [
  ["then", (s) => ({ id: "n", if: "true", then: [s], else: [] })], ["else", (s) => ({ id: "n", if: "true", then: [], else: [s] })],
  ["decide answer", (s) => ({ ...decide, decide: { ...decide.decide, answers: { oui: [s], unsure: [] } } })],
  ["ask answer", (s) => ({ ...options, ask: { ...options.ask, on_answer: { garder: [s], jeter: [] } } })],
  ["ask refused", (s) => ({ ...options, ask: { ...options.ask, on_refused: [s] } })], ["loop body", (s) => ({ ...loop, loop: { ...loop.loop, do: [s] } })],
  ["find none", (s) => ({ ...several, find_tasks: { ...several.find_tasks, none: [s] } })], ["find one", (s) => ({ ...several, find_tasks: { ...several.find_tasks, one: [s] } })],
  ["find several", (s) => ({ ...several, find_tasks: { ...several.find_tasks, several: [s] } })], ["then without if", (s) => ({ id: "n", output: { y: "1" }, then: [s] })],
]

const STARTS: [string, object][] = [
  ["clock", { event: "clock.once@1", at: "2027-01-02T08:00:00Z" }], ["clock unreadable", { event: "clock.once@1" }],
  ["cron", { event: "clock.cron@1", expression: "0 7 * * *", timezone: "Europe/Paris" }], ["cron unreadable", { event: "clock.cron@1" }],
  ["owner done", { event: "kanban.owner_done@1", task_id: "t-1", revision: 2 }], ["owner done unreadable", { event: "kanban.owner_done@1" }],
  ["webhook", { event: "webhook.wake@1", source: "s", generation: 1 }], ["webhook unreadable", { event: "webhook.wake@1" }],
  ["invoices", { event: "demo.invoice@1" }], ["note", { event: "owner.note@1" }],
]

const callable = { description: "Range.", input: { type: "object", properties: { a: { type: "string" } }, required: ["a"] }, allow: ["shopper"], pin: ["shopper"] }

const source = {
  lang: 1, kind: "source", id: "prices", description: "Lit les prix", schedule: { expression: "*/5 * * * *", timezone: "UTC" }, fetch: { url: "https://example.org/feed.json" },
  program: "1", event: { payload: { type: "object", properties: { id: { type: "string" } }, required: ["id"] }, id_field: "id" },
}
const sourceCard = (definition: string, change: Partial<CardChange> = {}) => cardOf(definition, { rights: ["net:https://example.org"], change: { target_kind: "source", ...change } })

const UNREADABLE: [string, string][] = [["not JSON", "{"], ["null", "null"], ["a list", "[]"], ["a string", "\"x\""], ["no steps", "{}"], ["steps not a list", workflow("x")]]

const modified = (definition: string, base: string | undefined, extra: Extra = {}) =>
  cardOf(definition, { ...extra, change: { base_version: 1, version: 2, base_definition: base, base_sentence: "Avant." } })

const CARDS: [string, EngineCard][] = [
  ...WELL_FORMED.map(([name, step, rights]): [string, EngineCard] => [`step ${name}`, cardOf(workflow([step]), { rights })]),
  ...MALFORMED.map(([name, step, rights]): [string, EngineCard] => [`malformed ${name}`, cardOf(workflow([step].flat()), { rights })]),
  ...NESTS.flatMap(([name, nest]): [string, EngineCard][] => [
    [`tool in ${name}`, cardOf(workflow([nest(tool)]), { rights: ["mcp:banque/transactions"] })],
    [`bad agent in ${name}`, cardOf(workflow([nest({ id: "bad", agent: {} })]))],
  ]),
  ["branch not a list", cardOf(workflow([{ id: "n", if: "true", then: 5 }]))],
  ["decide answers not an object", cardOf(workflow([{ id: "n", decide: { answers: ["x"] } }]))],
  ...STARTS.map(([name, start]): [string, EngineCard] => [`start ${name}`, cardOf(workflow([output], { subscribe: [start] }))]),
  ["callable", cardOf(workflow([output], { callable }), { rights: ["execute:shopper"] })],
  ["callable unreadable", cardOf(workflow([output], { callable: 5 }))],
  ["callable removed", modified(workflow([output]), workflow([output], { callable }), { removed: ["execute:shopper"] })],
  ...UNREADABLE.flatMap(([name, text]): [string, EngineCard][] => [[`definition ${name}`, cardOf(text)], [`base ${name}`, modified(workflow([output]), text)]]),
  ["base missing", modified(workflow([output]), undefined)],
  ["modification", modified(workflow([tool]), workflow([output]), { rights: ["mcp:banque/transactions"] })],
  ["modification new trigger", modified(workflow([output], { subscribe: [{ event: "clock.once@1", at: "2027-01-02T08:00:00Z" }] }), workflow([output]))],
  ["rights the definition does not ask", cardOf(workflow([tool]))],
  ["hidden character in a tool", cardOf(workflow([{ ...tool, tool: { ...tool.tool, name: "a\u202eb" } }]), { rights: ["mcp:banque/a\u202eb"] })],
  ["source", sourceCard(JSON.stringify(source))],
  ["source unreadable", sourceCard("{")],
  ["source without program", sourceCard(JSON.stringify({ ...source, program: "" }))],
  ["source base unreadable", sourceCard(JSON.stringify(source), { base_version: 1, base_definition: "{" })],
]

/**
 * For each card: « Activer » when the button appears, then the alerts shown. Some record known defects: a source card
 * alerts as if it were a workflow, and an unreadable loop or webhook alerts without withholding the button.
 */
const VERDICT: Record<string, string> = {
  "bad agent in ask answer": "agent",
  "bad agent in ask refused": "agent",
  "bad agent in decide answer": "agent",
  "bad agent in else": "agent",
  "bad agent in find none": "agent",
  "bad agent in find one": "agent",
  "bad agent in find several": "agent",
  "bad agent in loop body": "agent",
  "bad agent in then": "agent",
  "bad agent in then without if": "agent",
  "base a list": "rights callable",
  "base a string": "rights callable",
  "base missing": "rights",
  "base no steps": "Activer",
  "base not JSON": "rights callable",
  "base null": "rights callable",
  "base steps not a list": "rights",
  "branch not a list": "rights",
  "callable": "Activer",
  "callable removed": "Activer",
  "callable unreadable": "rights callable",
  "decide answers not an object": "decision",
  "definition a list": "rights callable agent transform seen waits askSteps",
  "definition a string": "rights callable agent transform seen waits askSteps",
  "definition no steps": "transform seen waits askSteps",
  "definition not JSON": "rights callable agent transform seen waits askSteps",
  "definition null": "rights callable agent transform seen waits askSteps",
  "definition steps not a list": "rights transform seen waits askSteps",
  "hidden character in a tool": "Activer",
  "malformed agent": "agent",
  "malformed ask": "askSteps",
  "malformed decide": "decision",
  "malformed loop": "Activer loop",
  "malformed seen": "seen",
  "malformed step not an object": "rights",
  "malformed text call": "rights",
  "malformed tool": "rights",
  "malformed transform": "transform",
  "malformed two loops": "Activer loop",
  "modification": "Activer",
  "modification new trigger": "Activer",
  "rights the definition does not ask": "rights",
  "source": "Activer transform seen waits askSteps",
  "source base unreadable": "sourceRights transform seen waits askSteps",
  "source unreadable": "source agent transform seen waits askSteps",
  "source without program": "source transform seen waits askSteps",
  "start clock": "Activer",
  "start clock unreadable": "clock",
  "start cron": "Activer",
  "start cron unreadable": "cron",
  "start invoices": "Activer",
  "start note": "Activer",
  "start owner done": "Activer",
  "start owner done unreadable": "ownerDone",
  "start webhook": "Activer",
  "start webhook unreadable": "Activer webhook",
  "step agent": "Activer",
  "step ask choose": "Activer",
  "step ask options": "Activer",
  "step call": "Activer",
  "step decide": "Activer",
  "step extension": "Activer",
  "step find tasks": "Activer",
  "step if": "Activer",
  "step loop": "Activer",
  "step mcp text": "Activer",
  "step native text": "Activer",
  "step output": "Activer",
  "step schedule": "Activer",
  "step seen": "Activer",
  "step task create": "Activer",
  "step task find": "Activer",
  "step tool": "Activer",
  "step transform": "Activer",
  "tool in ask answer": "Activer",
  "tool in ask refused": "Activer",
  "tool in decide answer": "Activer",
  "tool in else": "Activer",
  "tool in find none": "Activer",
  "tool in find one": "Activer",
  "tool in find several": "Activer",
  "tool in loop body": "Activer",
  "tool in then": "Activer",
  "tool in then without if": "Activer",
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a change card, for every kind of definition", () => {
  it.each(CARDS)("%s", (name, card) => {
    render(<CardView card={card} onAnswer={async () => {}} />)
    const activate = screen.queryByRole("button", { name: /^Activer / }) !== null
    expect([...(activate ? ["Activer"] : []), ...alerts()].join(" ")).toBe(VERDICT[name])
    expect(shown()).toMatchSnapshot()
  })

  it.each(STARTS)("says after approval when %s starts it", async (_, start) => {
    const card = cardOf(workflow([output], { subscribe: [start] }))
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ...card, state: "approved" }), { status: 200, headers: { "content-type": "application/json" } })))
    expect((await answerAndDescribe(card, "approve", () => {}))?.text).toMatchSnapshot()
  })

  it.each([
    ["a new trigger", workflow([output], { subscribe: [{ event: "other@1" }] }), workflow([output]), true],
    ["a clock", workflow([output], { subscribe: [{ event: "clock.once@1" }] }), workflow([output], { subscribe: [{ event: "clock.once@1" }] }), true],
    ["the same trigger", workflow([tool]), workflow([output]), false],
    ["an unreadable base", workflow([output]), "{", true],
    ["no list of triggers", "{}", workflow([output]), false],
  ])("says the preview replays actions only for %s", async (_, definition, base, only) => {
    const preview = { card_id: "card-1", binding: "b", workflow: "jardin", base_hash: "a", proposed_hash: "b", partial: false, base_version: 1, proposed_version: 2, snapshot_at: "2026-12-23T07:00:00Z", events: [], truncated: false, history_truncated: false }
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(preview), { status: 200, headers: { "content-type": "application/json" } })))
    render(<CardView card={modified(definition as string, base as string)} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.querySelector("[data-preview-panel]")).not.toBeNull())
    expect(document.querySelector("[data-preview-actions-only]") !== null).toBe(only)
  })
})
