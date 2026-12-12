import type { SessionView } from "@withnav/chat"
import type { EngineCard, EngineTask } from "./api"

/**
 * What one conversation created in the engine, read from its own finished tool calls: `task_create` answers
 * `{result: {created, task}}` and `workflow_propose` answers `{result: {card_id, version, sentence}}`
 * (crates/assistant/src/engine_tools.rs). Nothing else links a task or a card to a conversation: a task merely read
 * there, or one with a similar title, is not this conversation's work and is never shown as linked.
 */
export type Created =
  | { kind: "task"; id: string; title: string }
  | { kind: "card"; id: string; sentence: string | null; version: number | null }

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

function resultOf(output: string | undefined): Record<string, unknown> | null {
  if (!output) return null
  try {
    const parsed: unknown = JSON.parse(output)
    return isObject(parsed) && isObject(parsed.result) ? parsed.result : null
  } catch { return null }
}

/** The tasks and cards this conversation's tool calls created, oldest first, each once. */
export function createdIn(view: SessionView): Created[] {
  const out: Created[] = []
  const seen = new Set<string>()
  for (const call of Object.values(view.tools)) {
    if (call.status !== "ok") continue
    const result = resultOf(call.output)
    if (!result) continue
    if (call.name === "task_create" && result.created === true && isObject(result.task) && typeof result.task.id === "string") {
      const key = `task:${result.task.id}`
      if (seen.has(key)) continue
      seen.add(key)
      out.push({ kind: "task", id: result.task.id, title: typeof result.task.title === "string" ? result.task.title : result.task.id })
    } else if (call.name === "workflow_propose" && typeof result.card_id === "string") {
      const key = `card:${result.card_id}`
      if (seen.has(key)) continue
      seen.add(key)
      out.push({
        kind: "card", id: result.card_id,
        sentence: typeof result.sentence === "string" ? result.sentence : null,
        version: typeof result.version === "number" ? result.version : null,
      })
    }
  }
  return out
}

/** One created item with what the last engine read says of it now; `now` is absent when that read does not list it. */
export type Linked =
  | { kind: "task"; id: string; title: string; now: EngineTask | null }
  | { kind: "card"; id: string; title: string; now: EngineCard | null; gone?: boolean }

/**
 * A card read again by its id when the pending list no longer holds it: the card as it is now, or `null` when the
 * engine has no such card. Absent when it was not read (yet, or the read failed): its state is then unknown.
 */
export type CardsById = Record<string, EngineCard | null>

export function linkedWork(created: Created[], tasks: EngineTask[] | null, cards: EngineCard[] | null, byId: CardsById = {}): Linked[] {
  return created.map((c) => c.kind === "task"
    ? { kind: "task", id: c.id, title: tasks?.find((t) => t.id === c.id)?.title ?? c.title, now: tasks?.find((t) => t.id === c.id) ?? null }
    : { kind: "card", id: c.id, title: c.sentence ?? `Proposition de workflow${c.version !== null ? ` (version ${c.version})` : ""}`, now: cards?.find((k) => k.id === c.id) ?? byId[c.id] ?? null, gone: byId[c.id] === null })
}
