// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { CardChange, EngineCard } from "./api"
import { answerAndDescribe, CardView } from "./cards"

/**
 * What a change card shows and whether « Activer » appears, for every kind of step and every way a definition can be
 * unreadable. The owner reads this before activating: a difference here is a difference in what he approves.
 */

const LEAVES = "p,dt,dd,pre,summary,button,h2"

/** The card as lines: its data attributes and the text of each block. The proposed text itself is left out. */
function shown(): string[] {
  const article = screen.getByRole("article", { name: "Carte à décider" })
  const lines: string[] = []
  for (const element of article.querySelectorAll("*")) {
    const data = Object.entries((element as HTMLElement).dataset).filter(([key]) => key !== "slot" && key !== "variant" && key !== "size" && key !== "diff").map(([key, value]) => `${key}=${value}`)
    if (data.length) lines.push(`[${data.join(" ")}]`)
    if (element.matches(LEAVES) && !element.parentElement?.closest(LEAVES) && !element.matches("pre[aria-label]")) lines.push(element.textContent!)
    else if (element.matches("li") && !element.querySelector(LEAVES)) lines.push(`- ${element.textContent}`)
  }
  return lines.map((line) => line.replace(/\u00a0/g, " ").replace(/\u202f/g, " "))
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

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a change card, for every kind of definition", () => {
  it.each(CARDS)("%s", (_, card) => {
    render(<CardView card={card} onAnswer={async () => {}} />)
    const activate = screen.queryByRole("button", { name: /^Activer / }) !== null
    expect({ activate, shown: shown() }).toMatchSnapshot()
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
