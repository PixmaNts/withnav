import type { SessionView } from "@withnav/chat"
import type { EngineTask } from "./api"

/**
 * The tasks one conversation created in the engine, read from its own finished tool calls: `task_create` answers
 * `{result: {created, task}}`. A task merely read there, or one with a similar title, is not this conversation's work and
 * is never shown as linked.
 */
export type Created = { id: string; title: string }

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

function resultOf(output: string | undefined): Record<string, unknown> | null {
  if (!output) return null
  try {
    const parsed: unknown = JSON.parse(output)
    return isObject(parsed) && isObject(parsed.result) ? parsed.result : null
  } catch { return null }
}

/** The tasks this conversation's tool calls created, oldest first, each once. */
export function createdIn(view: SessionView): Created[] {
  const out = new Map<string, Created>()
  for (const call of Object.values(view.tools)) {
    if (call.status !== "ok" || call.name !== "task_create") continue
    const result = resultOf(call.output)
    if (result?.created !== true || !isObject(result.task) || typeof result.task.id !== "string" || out.has(result.task.id)) continue
    out.set(result.task.id, { id: result.task.id, title: typeof result.task.title === "string" ? result.task.title : result.task.id })
  }
  return [...out.values()]
}

/** One created task with what the last engine read says of it now; `now` is null when that read does not list it. */
export type Linked = { id: string; title: string; now: EngineTask | null }

export function linkedWork(created: Created[], tasks: EngineTask[] | null): Linked[] {
  return created.map(({ id, title }) => {
    const now = tasks?.find((t) => t.id === id) ?? null
    return { id, title: now?.title ?? title, now }
  })
}

/**
 * One goal the Coordinator delegated from this conversation with `persona_delegate`
 * (crates/assistant/src/delegation.rs), read from that call's own result: the task it created on the board, the
 * persona whose new conversation ran the turn, that conversation, its model, and how the turn ended. A done turn
 * carries the persona's answer, a blocked, failed or cancelled one its reason. The answer is the persona's text: shown
 * as such, never as an instruction. A call refused before anything started (unknown persona, itself) has no task and
 * is not listed.
 */
export type Delegation = {
  call: string
  taskId: string
  persona: string
  conversation: string
  model: string | null
  /** Whether the persona that delegated keeps to its own model. */
  callerOnlyModel: boolean
  /** The task's state when the call ended: done, blocked, failure, cancelled, or unrecorded. */
  state: string
  answer: string | null
  reason: string | null
  toolsUsed: string[]
}

export function delegationsIn(view: SessionView): Delegation[] {
  const out: Delegation[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "persona_delegate" || call.status === "running" || !call.output) continue
    let r: unknown
    try { r = JSON.parse(call.output) } catch { continue }
    if (!isObject(r) || typeof r.task_id !== "string" || !r.task_id || typeof r.persona !== "string" || typeof r.conversation_id !== "string") continue
    out.push({
      call: call.id, taskId: r.task_id, persona: r.persona, conversation: r.conversation_id,
      model: typeof r.model === "string" ? r.model : null,
      callerOnlyModel: r.caller_only_model === true,
      state: typeof r.state === "string" ? r.state : call.status === "ok" ? "done" : "failure",
      answer: typeof r.answer === "string" ? r.answer : null,
      reason: typeof r.reason === "string" ? r.reason : null,
      toolsUsed: Array.isArray(r.tools_used) ? r.tools_used.filter((t): t is string => typeof t === "string") : [],
    })
  }
  return out
}

/** A task's evidence entry in words: its delegated conversation, a tool used, or the entry as written. */
export type Evidence = { kind: "conversation"; persona: string; conversation: string } | { kind: "tool"; name: string } | { kind: "other"; text: string }
export function evidenceOf(entry: string): Evidence {
  const conv = entry.match(/^conversation:([a-z0-9_-]+)\/([A-Za-z0-9]+)$/)
  if (conv) return { kind: "conversation", persona: conv[1], conversation: conv[2] }
  const tool = entry.match(/^tool:(.+)$/)
  if (tool) return { kind: "tool", name: tool[1] }
  return { kind: "other", text: entry }
}

/** Whether a task is a delegation: the Coordinator's task with the conversation that ran it in its evidence. */
export const isDelegated = (t: { category: string; creator: { kind: string; id?: string }; evidence?: string[] }) =>
  t.creator.kind === "persona" && t.creator.id === "coordinator" && (t.evidence ?? []).some((e) => evidenceOf(e).kind === "conversation")
