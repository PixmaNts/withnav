/**
 * A workflow or source definition, read to be shown. The server read it into its own types before offering it, so
 * nothing is checked again here; what this page has no words for is listed by [undescribed], never dropped.
 */
import type { ProposedChange } from "./api"
import { armsOf, type ObjectValue } from "./workflow-graph"
import { textCall } from "./workflow-tool-text"
import { objectValue } from "../json"

export type Expressions = Record<string, string>
/** The JSON Schema subset of a declared result. */
export type Schema = { type: string; items?: Schema; properties?: Record<string, Schema>; required?: string[] }

export type Step = {
  id: string
  /** A `decide` step names its model beside it. */
  model?: string
  if?: string
  decide?: { question: string; arguments?: Expressions; answers: Record<string, unknown> }
  loop?: { over: string; max: number; as: string; do: Step[] }
  ask?: { context: string; options?: string[]; choose?: { from: string }; on_refused: unknown[] }
  tool?: {
    native?: string; server?: string; name?: string; access?: "read" | "write"; arguments: Expressions
    takes?: Record<string, string | string[]>; result?: Record<string, Schema>; text?: { max_bytes: number; too_long: string }
  }
  agent?: { goal: string; arguments: Expressions; tools: string[]; max_turns: number; max_output_tokens: number; timeout_s: number; result?: Schema }
  transform?: { program: string; arguments: Expressions; result: Record<string, Schema>; limits?: Partial<TransformAsk["limits"]> }
  task?: { create?: Creation; find?: ObjectValue; update?: string }
  find_tasks?: ObjectValue
  seen?: { set: string; key: string; mode: "check" | "add" }
  output?: Expressions
  call?: { workflow: string; arguments: Expressions }
  schedule?: { in_minutes?: number; at?: string }
}
type Creation = ObjectValue & { assignee: string; waiting_for?: Expressions; start?: "auto"; send_result?: "telegram" }
type Subscription = { event: string; at?: string; task_id?: string; revision?: number; expression?: string; timezone?: string; catch_up?: string }
type Root = ObjectValue & {
  kind?: string; persona?: string; steps?: Step[]; subscribe?: Subscription[]
  callable?: { description: string; input: Schema; allow: string[]; pin?: string[] }
}
export type Definition = {
  root: Root
  /** Every step of `root.steps`, at any depth. */
  steps: Step[]
}

export function parseDefinition(text: string): Definition {
  const root = JSON.parse(text) as Root
  return { root, steps: allSteps(root.steps) }
}

/** Every step of a definition's blocks, at any depth, each before the steps its branches hold. */
export function allSteps(steps: unknown, found: Step[] = []): Step[] {
  for (const step of (steps ?? []) as Step[]) {
    found.push(step)
    for (const [, block] of armsOf(step)) allSteps(block, found)
  }
  return found
}

/** A workflow or source to accept, under its proposal's id. */
export type Offered = { id: string; change?: ProposedChange }

/** What is offered with its definition and the one it replaces, each parsed. */
export type Reading = { change: ProposedChange; proposed: Definition; base: Definition | null }

export const readDefinitions = ({ change }: Pick<Offered, "change">): Reading => ({
  change: change!, proposed: parseDefinition(change!.definition),
  base: change!.base_definition ? parseDefinition(change!.base_definition) : null,
})

/** The parts of a definition this page puts into words, by where they stand. */
const DESCRIBED: Record<string, string> = {
  workflow: "lang kind id persona mode sensitivity ask_on_telegram inputs callable subscribe limits outputs steps",
  source: "lang kind id description schedule fetch program event", fetch: "url",
  subscribe: "event at task_id revision expression timezone catch_up", callable: "description input allow pin",
  step: "id model if then else decide loop ask tool agent transform task find_tasks seen output call schedule",
  decide: "question arguments answers", loop: "over max as do", ask: "context options choose on_answer on_refused",
  tool: "native server name access takes arguments result text", agent: "goal arguments tools max_turns max_output_tokens timeout_s result",
  transform: "program arguments result limits", task: "create find update state revision result",
  create: "assignee title category data waiting_for after start send_result", find_tasks: "state assignee category waiting_for none one several",
  seen: "set key mode", call: "workflow arguments", schedule: "in_minutes at",
}

/** What a definition holds that this page has no words for: where it stands, and as it is written. */
export function undescribed({ root, steps }: Definition): [string, string][] {
  const found: [string, string][] = []
  const look = (where: string, value: unknown, part: string) => {
    const known = DESCRIBED[part].split(" ")
    for (const [key, inner] of Object.entries(objectValue(value) ?? {})) if (!known.includes(key)) found.push([where + key, JSON.stringify(inner)])
  }
  look("", root, root.kind === "source" ? "source" : "workflow")
  look("fetch.", root.fetch, "fetch")
  look("callable.", root.callable, "callable")
  for (const subscription of root.subscribe ?? []) look("subscribe.", subscription, "subscribe")
  for (const step of steps) {
    look(`${step.id}.`, step, "step")
    for (const [kind, inner] of Object.entries(step)) if (Object.hasOwn(DESCRIBED, kind)) look(`${step.id}.${kind}.`, inner, kind)
    look(`${step.id}.task.create.`, step.task?.create, "create")
  }
  return found
}

const schemaFields = (schema: Schema): [string, string][] => Object.entries(schema.properties ?? {})
  .map(([name, field]) => [name, `${schemaText(field)}${schema.required?.includes(name) ? "" : ", facultatif"}`])
const fieldList = (schema: Schema) => schemaFields(schema).map(([name, type]) => `${name} (${type})`).join(", ")

/** A declared result in French. */
function schemaText(schema: Schema): string {
  if (schema.type === "object") return `objet : ${fieldList(schema)}`
  if (schema.type !== "array") return schema.type
  const items = schema.items!
  return items.type === "object" ? `liste de : ${fieldList(items)}` : `liste de ${schemaText(items)}`
}

const resultTexts = (result: Record<string, Schema>): [string, string][] => Object.entries(result).map(([name, field]) => [name, schemaText(field)])

/** What `read` says of every step it speaks about. */
const each = <T>(definition: Definition, read: (step: Step) => T | null) => definition.steps.map(read).filter((found) => found !== null)

const subscription = (definition: Definition, event: string) => definition.root.subscribe?.find((one) => one.event === event)

/** The instant of a definition subscribed to `clock.once@1`, as written. */
export const clockAt = (definition: Definition) => subscription(definition, "clock.once@1")?.at

/** The recurring schedule of a definition subscribed to `clock.cron@1`; `catch_up` is `once` when it names none. */
export function cronSchedule(definition: Definition) {
  const found = subscription(definition, "clock.cron@1")
  return found && { expression: found.expression!, timezone: found.timezone!, catch_up: found.catch_up ?? "once" }
}

/** The task and revision of a definition subscribed to `kanban.owner_done@1`. */
export function ownerDoneBinding(definition: Definition) {
  const found = subscription(definition, "kanban.owner_done@1")
  return found && { task_id: found.task_id!, revision: found.revision! }
}

/** One MCP or app call a workflow's `tool` step makes: what it sends and the fields it keeps. */
export type McpCall = { step: string; server: string; name: string; arguments: [string, string][]; takes: Record<string, string>; result: [string, string][]; access?: string }

/** The app a step's `server` names, when it names one rather than an MCP server. */
export const appInServer = (server: string) => /^app:([a-z0-9_-]+)$/.exec(server)?.[1]

/** What an app declares of a value given to it: its type, or the choices it may be. */
const takenWords = (taken: string | string[]) => Array.isArray(taken) ? taken.join(", ") : taken.replace(/\?$/, ", facultatif")

/** A `tool` step that keeps fields of the answer; null for any other, one that keeps a text included. */
export function toolCall(step: Step | undefined): McpCall | null {
  const tool = step?.tool
  if (!tool?.result) return null
  return { step: step!.id, server: tool.server!, name: tool.name!, access: tool.access,
    arguments: Object.entries(tool.arguments),
    takes: Object.fromEntries(Object.entries(tool.takes ?? {}).map(([name, taken]) => [name, takenWords(taken)])), result: resultTexts(tool.result) }
}

export const mcpCalls = (definition: Definition) => each(definition, toolCall)
export const textCalls = (definition: Definition) => each(definition, textCall)

/** The right one MCP call asks for, as `rights_delta` writes it. */
export const mcpRight = (call: Pick<McpCall, "server" | "name">) => `mcp:${call.server}/${call.name}`

/** A workflow's callable contract: what a persona reads, the typed input, who may run it and who has it pinned. */
export type CallableContract = { description: string; input: string; allow: string[]; pin: string[] }

export function callableContract(definition: Definition | null): CallableContract | undefined {
  const contract = definition?.root.callable
  if (!contract) return undefined
  return { description: contract.description, input: fieldList(contract.input), allow: contract.allow, pin: contract.pin ?? [] }
}

/**
 * One `agent` step: the workflow's persona is run for at most `maxTurns` model requests, with exactly the listed
 * tools. `arguments` are the only data sent beside the fixed goal; the limits are ceilings, not a total cost.
 */
export type AgentAsk = { step: string; goal: string; arguments: [string, string][]; tools: string[]; maxTurns: number; result: [string, string][] | null; maxOutputTokens: number; timeoutS: number }

export function agentAsk(step: Step | undefined): AgentAsk | null {
  const agent = step?.agent
  if (!agent) return null
  return { step: step!.id, goal: agent.goal, arguments: Object.entries(agent.arguments), tools: agent.tools, maxTurns: agent.max_turns,
    result: agent.result ? schemaFields(agent.result) : null, maxOutputTokens: agent.max_output_tokens, timeoutS: agent.timeout_s }
}

export const agentAsks = (definition: Definition) => each(definition, agentAsk)

const AGENT_READING_TOOLS = new Set(["read", "grep", "glob"])

/** Whether a listed agent tool can act outside the run: every tool but the native ones that only read files. */
export const agentToolActsOutside = (tool: string) => !AGENT_READING_TOOLS.has(tool)

/** A tool a step lists as the owner reads it: « tool (server) » for one of an MCP server. */
export const agentToolWords = (tool: string) => {
  const mcp = /^mcp:([a-z0-9_-]+)\/(.+)$/s.exec(tool)
  return mcp ? `${mcp[2]} (${mcp[1]})` : tool
}

export type TransformAsk = { step: string; program: string; arguments: [string, string][]; result: [string, string][]; limits: { cpu_ms: number; memory_bytes: number; output_bytes: number } }

export function transformAsk(step: Step | undefined): TransformAsk | null {
  const transform = step?.transform
  if (!transform) return null
  return { step: step!.id, program: transform.program, arguments: Object.entries(transform.arguments), result: resultTexts(transform.result),
    // A limit written `null` takes the engine's default, as an absent one.
    limits: { cpu_ms: transform.limits?.cpu_ms ?? 1000, memory_bytes: transform.limits?.memory_bytes ?? 67_108_864, output_bytes: transform.limits?.output_bytes ?? 1_048_576 } }
}

export const transformAsks = (definition: Definition) => each(definition, transformAsk)

export function seenStep(step: Step | undefined) {
  return step?.seen ? { step: step.id, ...step.seen } : null
}

export const seenSteps = (definition: Definition) => each(definition, seenStep)

/** One workflow `ask` step: the context shown to the owner, and its options or the list he picks one item of. */
export const askSteps = (definition: Definition) => each(definition, ({ id, ask }) =>
  ask ? { step: id, context: ask.context, options: ask.options ?? [], from: ask.choose?.from } : null)

const DEFAULT_DECISION_MODEL = "omniroute/openrouter/typesafe/jev-1.14"

export const decisions = (definition: Definition) => each(definition, ({ id, model = DEFAULT_DECISION_MODEL, decide }) => decide
  ? { step: id, model, defaultModel: model === DEFAULT_DECISION_MODEL, question: decide.question,
    arguments: Object.entries(decide.arguments ?? {}), branches: Object.keys(decide.answers) }
  : null)

const TASK_FIND_CRITERIA = ["category", "assignee", "state", "waiting_for"] as const
const hasFindCriteria = (find: ObjectValue) => TASK_FIND_CRITERIA.some((key) => key in find)

/**
 * What a definition's task steps wait for or ask: creations that wait, automatic starts, Telegram result requests,
 * and the task searches, each with its step id.
 */
export function taskWaits(definition: Definition) {
  const creations: { step: string; creation: Creation }[] = []
  const finds: { step: string; find: ObjectValue; findTasks: boolean }[] = []
  const autoStarts: { step: string; persona: string }[] = []
  const resultRequests: { step: string }[] = []
  for (const { id: step, task, find_tasks } of definition.steps) {
    const creation = task?.create
    if (creation && Object.keys(creation.waiting_for ?? {}).length > 0) creations.push({ step, creation })
    if (creation?.start === "auto" && creation.assignee.startsWith("persona:")) autoStarts.push({ step, persona: creation.assignee.slice("persona:".length) })
    if (creation?.send_result === "telegram") resultRequests.push({ step })
    if (task?.find && hasFindCriteria(task.find)) finds.push({ step, find: task.find, findTasks: false })
    if (find_tasks && hasFindCriteria(find_tasks)) finds.push({ step, find: find_tasks, findTasks: true })
  }
  return { creations, finds, autoStarts, resultRequests }
}

/** The source a change would install, or null for a workflow. */
export function proposedSource({ change, proposed }: Reading) {
  if (change.target_kind !== "source") return null
  const source = proposed.root as unknown as {
    id: string; description: string; fetch: { url: string }; schedule: { expression: string; timezone: string }; program: string
    event: { payload: Schema; id_field: string }
  }
  const { payload, id_field } = source.event
  return {
    id: source.id, description: source.description, url: source.fetch.url,
    schedule: change.schedule ?? `${source.schedule.expression} (${source.schedule.timezone})`,
    program: source.program, eventKind: `source.${source.id}@1`, idField: id_field,
    fields: Object.entries(payload.properties ?? {}).map(([name, field]) => ({ name, text: schemaText(field), optional: !payload.required?.includes(name) })),
  }
}
