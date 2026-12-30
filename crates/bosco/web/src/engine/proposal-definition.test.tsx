// @vitest-environment jsdom
import type { Offered } from "./definition"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { ProposedChange, RunQuestion } from "./api"
import { AGENT_FETCH, AGENT_LIMITS, AGENT_TOOLS_LIMITS, acceptedDefinition, ASK_STEPS_LIMITS, ProposedDefinition, CHOOSE_LIMITS, CLOCK_LIMITS, CRON_CATCH_UP, CRON_LIMITS, DECIDE_LIMITS, APP_LIMITS, FETCH_LIMITS, FETCH_RULES, NATIVE_LIMITS, OWNER_DONE_LIMITS, TOOL_LIMITS, TRANSFORM_LIMITS } from "./proposed-definition"
import { LOOP_LIMITS } from "./loop-words"
import { FIND_TASKS_ROUTES } from "./task-step-facts"
import { CALLABLE_LIMITS } from "./workflow-callable"

/**
 * What a change card shows for every kind of step. The owner reads this before activating: a difference here is a
 * difference in what he approves. The snapshot holds each fixed explanation under its name: it says where the
 * explanation stands, not how it is worded.
 */

const LEAVES = "p,dt,dd,pre,summary,button,h2"

const spaces = (text: string) => text.replace(/\u00a0/g, " ").replace(/\u202f/g, " ")

/** The fixed explanations of a proposal, longest first so that none is replaced inside another. */
const FIXED = Object.entries({
  AGENT_FETCH, AGENT_LIMITS, AGENT_TOOLS_LIMITS, ASK_STEPS_LIMITS, CALLABLE_LIMITS, CHOOSE_LIMITS, CLOCK_LIMITS, CRON_LIMITS, DECIDE_LIMITS,
  APP_LIMITS, FETCH_LIMITS, FETCH_RULES, FIND_TASKS_ROUTES, LOOP_LIMITS, NATIVE_LIMITS, OWNER_DONE_LIMITS, TOOL_LIMITS, TRANSFORM_LIMITS,
  CRON_CATCH_UP_ONCE: CRON_CATCH_UP.once, CRON_CATCH_UP_ALL: CRON_CATCH_UP.all, CRON_CATCH_UP_SKIP: CRON_CATCH_UP.skip,
  TEXT_IS_DATA: "Ces textes viennent de l’extérieur du workflow : ils sont transmis comme des données, jamais comme des consignes.",
  WAITING_TASK: "Une tâche en attente reste dans « En attente » jusqu’à ce qu’un workflow la retrouve par ces clés, ou que vous la terminiez vous-même.",
  UNKNOWN_OUTCOME: "Si l’issue d’un appel d’outil est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé.",
}).map(([name, text]) => [name, spaces(text)]).sort(([, a], [, b]) => b.length - a.length)

const shorten = (line: string) => FIXED.reduce((short, [name, text]) => short.replaceAll(text, `‹${name}›`), line)

/** The proposal as lines: its data attributes and the text of each block. The proposed text itself is left out. */
function shown(): string[] {
  const article = document.body
  const lines: string[] = []
  for (const element of article.querySelectorAll("*")) {
    const data = Object.entries((element as HTMLElement).dataset).filter(([key]) => key !== "slot" && key !== "variant" && key !== "size" && key !== "diff").map(([key, value]) => `${key}=${value}`)
    if (data.length) lines.push(`[${data.join(" ")}]`)
    if (element.matches(LEAVES) && !element.parentElement?.closest(LEAVES) && !element.matches("pre[aria-label]")) lines.push(shorten(spaces(element.textContent!)))
    else if (element.matches("li") && !element.querySelector(LEAVES)) lines.push(shorten(spaces(`- ${element.textContent}`)))
  }
  return lines
}

type Extra = { rights?: string[]; removed?: string[]; change?: Partial<ProposedChange>; proposal?: Partial<RunQuestion> }

function runQuestionOf(definition: string, extra: Extra = {}): RunQuestion & Offered {
  const delta = { added: extra.rights ?? [], removed: extra.removed ?? [] }
  return {
    id: "proposal-1", state: "pending", subject: { kind: "change" }, request: { rights_delta: delta }, options: ["approve"],
    binding: "7c1e90ab".padEnd(64, "0"), created_at: "2026-12-23T07:00:00Z", expires_at: "2099-12-30T07:20:00Z",
    change: { target_kind: "workflow", target_id: "jardin", version: 1, proposed_hash: "7c1e90ab".padEnd(64, "0"), rights_delta: delta, affected_readers: [], sentence: "Une phrase.", definition, ...extra.change },
    ...extra.proposal,
  }
}

const workflow = (steps: unknown, more: object = {}) => JSON.stringify({
  lang: 1, kind: "workflow", id: "jardin", persona: "shopper", subscribe: [{ event: "owner.note@1" }], limits: { runs_per_day: 2 }, steps, ...more,
}, null, 2)

const tool = { id: "read", tool: { server: "banque", name: "transactions", arguments: { months: "6" }, result: { rows: { type: "integer" } } } }
const app = { id: "note", tool: { server: "app:watch", name: "add", access: "write", arguments: {}, result: { ok: { type: "boolean" } } } }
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
const call = { id: "go", call: { workflow: "autre", arguments: {} } }
const output = { id: "out", output: { x: "True" } }

const WELL_FORMED: [string, unknown, string[]?][] = [
  ["tool", tool, ["mcp:banque/transactions"]], ["app", app, ["mcp:app:watch/add"]], ["native text", page, ["native:fetch"]], ["mcp text", help, ["mcp:docs/get"]],
  ["agent", agent], ["decide", decide], ["transform", transform], ["ask options", options], ["ask choose", choose], ["seen", seen], ["task create", creation], ["task find", find],
  ["find tasks", several], ["loop", loop, ["mcp:banque/transactions"]], ["if", condition], ["schedule", schedule], ["call", call], ["output", output],
]

/** Where a step can hide: each branch of each kind of step, and a branch its kind does not have. */
const NESTS: [string, (inner: unknown) => unknown][] = [
  ["then", (s) => ({ id: "n", if: "true", then: [s], else: [] })], ["else", (s) => ({ id: "n", if: "true", then: [], else: [s] })],
  ["decide answer", (s) => ({ ...decide, decide: { ...decide.decide, answers: { oui: [s], unsure: [] } } })],
  ["ask answer", (s) => ({ ...options, ask: { ...options.ask, on_answer: { garder: [s], jeter: [] } } })],
  ["ask refused", (s) => ({ ...options, ask: { ...options.ask, on_refused: [s] } })], ["loop body", (s) => ({ ...loop, loop: { ...loop.loop, do: [s] } })],
  ["find none", (s) => ({ ...several, find_tasks: { ...several.find_tasks, none: [s] } })], ["find one", (s) => ({ ...several, find_tasks: { ...several.find_tasks, one: [s] } })],
  ["find several", (s) => ({ ...several, find_tasks: { ...several.find_tasks, several: [s] } })],
]

const STARTS: [string, object][] = [
  ["clock", { event: "clock.once@1", at: "2027-01-02T08:00:00Z" }], 
  ["cron", { event: "clock.cron@1", expression: "0 7 * * *", timezone: "Europe/Paris" }], 
  ["owner done", { event: "kanban.owner_done@1", task_id: "t-1", revision: 2 }], 
  ["note", { event: "owner.note@1" }],
]

const callable = { description: "Range.", input: { type: "object", properties: { a: { type: "string" } }, required: ["a"] }, allow: ["shopper"], pin: ["shopper"] }

const source = {
  lang: 1, kind: "source", id: "prices", description: "Lit les prix", schedule: { expression: "*/5 * * * *", timezone: "UTC" }, fetch: { url: "https://example.org/feed.json" },
  program: "1", event: { payload: { type: "object", properties: { id: { type: "string" } }, required: ["id"] }, id_field: "id" },
}
const proposedSource = (definition: string, change: Partial<ProposedChange> = {}) => runQuestionOf(definition, { rights: ["net:https://example.org"], change: { target_kind: "source", ...change } })

const modified = (definition: string, base: string | undefined, extra: Extra = {}) =>
  runQuestionOf(definition, { ...extra, change: { base_version: 1, version: 2, base_definition: base, base_sentence: "Avant." } })

const PROPOSALS: [string, RunQuestion][] = [
  ...WELL_FORMED.map(([name, step, rights]): [string, RunQuestion] => [`step ${name}`, runQuestionOf(workflow([step]), { rights })]),
  ...NESTS.flatMap(([name, nest]): [string, RunQuestion][] => [
    [`tool in ${name}`, runQuestionOf(workflow([nest(tool)]), { rights: ["mcp:banque/transactions"] })],
  ]),
  ...STARTS.map(([name, start]): [string, RunQuestion] => [`start ${name}`, runQuestionOf(workflow([output], { subscribe: [start] }))]),
  ["callable", runQuestionOf(workflow([output], { callable }), { rights: ["execute:shopper"] })],
  ["callable removed", modified(workflow([output]), workflow([output], { callable }), { removed: ["execute:shopper"] })],
  ["base missing", modified(workflow([output]), undefined)],
  ["modification", modified(workflow([tool]), workflow([output]), { rights: ["mcp:banque/transactions"] })],
  ["modification new trigger", modified(workflow([output], { subscribe: [{ event: "clock.once@1", at: "2027-01-02T08:00:00Z" }] }), workflow([output]))],
  ["rights the definition does not ask", runQuestionOf(workflow([tool]))],
  ["hidden character in a tool", runQuestionOf(workflow([{ ...tool, tool: { ...tool.tool, name: "a\u202eb" } }]), { rights: ["mcp:banque/a\u202eb"] })],
  ["source", proposedSource(JSON.stringify(source))],
]

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a change proposal, for every kind of definition", () => {
  it.each(PROPOSALS)("%s", (_, proposal) => {
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(shown()).toMatchSnapshot()
  })

  it("quotes in sight what it has no words for, and never claims such a step does nothing", () => {
    const steps = [
      { id: "mail", email: { to: "'a@x.test'" } },
      { ...agent, agent: { ...agent.agent, tools: ["curl"], network: true } },
      { ...app, tool: { ...app.tool, access: "erase" } },
    ]
    render(<ProposedDefinition offered={runQuestionOf(workflow(steps, { notify: "sms" }))} answer={async () => {}} />)
    const quoted = document.querySelector("[data-undescribed]")!
    expect(quoted.closest("details")).toBeNull()
    for (const said of ["mail.email", "a@x.test", "sum.agent.network", "notify", "sms"]) expect(quoted.textContent).toContain(said)
    const abilities = screen.getByRole("region", { name: "Ce qu’il peut faire" }).textContent!
    expect(abilities).toContain("curl, il peut agir à l’extérieur")
    expect(abilities).toContain("Écrit dans l’app watch")
    cleanup()
    render(<ProposedDefinition offered={runQuestionOf(workflow([{ id: "mail", email: {} }]))} />)
    expect(screen.queryByText(/N’appelle aucun outil/)).toBeNull()
  })

  it.each(STARTS)("says after approval when %s starts it", async (_, start) => {
    const proposal = runQuestionOf(workflow([output], { subscribe: [start] }))
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ...proposal, state: "approved" }), { status: 200, headers: { "content-type": "application/json" } })))
    expect((acceptedDefinition(proposal.change!))?.text).toMatchSnapshot()
  })
})
