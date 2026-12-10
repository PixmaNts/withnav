import type { Json } from "../api"

/**
 * The Coordinator chat: the owner talks to one agent that answers in text and can also act (tool calls, permission
 * requests, workflow proposals). Everything here comes from the server's event stream and history, both untrusted:
 * values are read field by field, and anything malformed is dropped rather than guessed.
 *
 * Event shapes are the ones fixed by the pilot (2026-12 contract): turn.start, text.delta, tool.start, tool.end,
 * permission.request, permission.resolved, proposal, turn.end. The stream carries no replay cursor, so a gap in the
 * connection can lose events: a turn seen across a gap is marked "partial" and re-read from the history at its end.
 */

export const PERMISSION_OPTIONS = ["allow_once", "allow_always", "deny"] as const
export type PermissionOption = (typeof PERMISSION_OPTIONS)[number]

export type CoordinatorEvent =
  | { type: "turn.start"; turn_id: string }
  | { type: "text.delta"; turn_id: string; message_id: string; delta: string }
  | { type: "tool.start"; turn_id: string; call_id: string; name: string; summary: string; args: Json }
  | { type: "tool.end"; turn_id: string; call_id: string; ok: boolean; summary: string; output_excerpt: string }
  | { type: "permission.request"; turn_id: string; request_id: string; tool: string; summary: string; detail: string; options: PermissionOption[] }
  | { type: "permission.resolved"; request_id: string; decision: string }
  | { type: "proposal"; turn_id: string; proposal_id: string }
  | { type: "turn.end"; turn_id: string; ok: boolean; error: string | null }

export type TextBlock = { kind: "text"; message_id: string; text: string }
export type ToolBlock = {
  kind: "tool"; call_id: string; name: string; summary: string; args: Json | undefined
  /** "unfinished": the turn ended (or history was saved) without a tool.end for it. */
  state: "running" | "ok" | "error" | "unfinished"
  result: string; excerpt: string
}
/**
 * One permission request. "pending" is the only state with live buttons. "sending": this tab's click is on its way.
 * "submitted": the server answered 204, which only says it took the choice; the card says resolved only after
 * permission.resolved. "unknown": no complete answer came back, so the choice may or may not have been taken; it is
 * never sent again on its own. "closed": the turn ended, or history holds it without a decision.
 */
export type PermissionBlock = {
  kind: "permission"; request_id: string; tool: string; summary: string; detail: string; options: PermissionOption[]
  state: "pending" | "sending" | "submitted" | "unknown" | "resolved" | "closed"
  chosen: PermissionOption | null
  decision: string | null
  error: string | null
}
export type ProposalBlock = { kind: "proposal"; proposal_id: string }
export type Block = TextBlock | ToolBlock | PermissionBlock | ProposalBlock

export type OwnerItem = {
  kind: "owner"; key: string; text: string; at: string | null; turn_id: string | null
  /** "unknown": the POST got no complete answer; the server may or may not have the message. */
  status: "sending" | "sent" | "unknown"
  note: string | null
}
export type TurnItem = {
  kind: "assistant"; key: string; turn_id: string | null; at: string | null; blocks: Block[]
  status: "running" | "done" | "failed"
  error: string | null
  /** Events may be missing: the stream dropped during this turn, or it started before this page connected. */
  partial: boolean
  /** The owner asked to stop it; the turn is shown stopped only when turn.end arrives. */
  stopping: boolean
}
export type Item = OwnerItem | TurnItem

export type Chat = {
  items: Item[]
  /** The turn the server runs, as far as this page knows; certain false after a gap or a busy 409. */
  running: { turn_id: string | null; certain: boolean } | null
  /** Ids of events already applied, only when the server sends SSE ids; without them duplicates can't be told apart. */
  seen: string[]
}

export const emptyChat: Chat = { items: [], running: null, seen: [] }

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
/** An id as a non-empty string; numbers are accepted and written in base 10. */
const id = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : typeof v === "number" && Number.isFinite(v) ? String(v) : null)
const str = (v: unknown) => (typeof v === "string" ? v : "")

/** One event of the stream, or null when it isn't valid JSON or misses a field the contract requires. */
export function parseEvent(raw: string): CoordinatorEvent | null {
  let v: unknown
  try { v = JSON.parse(raw) } catch { return null }
  if (!isObj(v)) return null
  const turn_id = id(v.turn_id)
  switch (v.type) {
    case "turn.start": return turn_id ? { type: "turn.start", turn_id } : null
    case "text.delta": {
      const message_id = id(v.message_id)
      return turn_id && message_id && typeof v.delta === "string" ? { type: "text.delta", turn_id, message_id, delta: v.delta } : null
    }
    case "tool.start": {
      const call_id = id(v.call_id)
      return turn_id && call_id && typeof v.name === "string"
        ? { type: "tool.start", turn_id, call_id, name: v.name, summary: str(v.summary), args: (v.args ?? null) as Json }
        : null
    }
    case "tool.end": {
      const call_id = id(v.call_id)
      return turn_id && call_id && typeof v.ok === "boolean"
        ? { type: "tool.end", turn_id, call_id, ok: v.ok, summary: str(v.summary), output_excerpt: str(v.output_excerpt) }
        : null
    }
    case "permission.request": {
      const request_id = id(v.request_id)
      // Only the options this page knows are offered, in the contract's order; an unknown one is never guessed at.
      const offered = Array.isArray(v.options) ? v.options : []
      const options = PERMISSION_OPTIONS.filter((o) => offered.includes(o))
      return turn_id && request_id
        ? { type: "permission.request", turn_id, request_id, tool: str(v.tool), summary: str(v.summary), detail: str(v.detail), options }
        : null
    }
    case "permission.resolved": {
      const request_id = id(v.request_id)
      return request_id && typeof v.decision === "string" ? { type: "permission.resolved", request_id, decision: v.decision } : null
    }
    case "proposal": {
      const proposal_id = id(v.proposal_id)
      return turn_id && proposal_id ? { type: "proposal", turn_id, proposal_id } : null
    }
    case "turn.end":
      return turn_id && typeof v.ok === "boolean" ? { type: "turn.end", turn_id, ok: v.ok, error: typeof v.error === "string" && v.error ? v.error : null } : null
    default: return null
  }
}

const turnKey = (turn_id: string) => `turn:${turn_id}`

function withTurn(chat: Chat, turn_id: string, f: (t: TurnItem) => TurnItem, fromStart = false): Chat {
  const i = chat.items.findIndex((x) => x.kind === "assistant" && x.turn_id === turn_id)
  if (i >= 0) {
    const items = chat.items.slice()
    items[i] = f(items[i] as TurnItem)
    return { ...chat, items }
  }
  // A turn first seen mid-way (another tab started it, or this page connected late): earlier events are missing.
  const fresh: TurnItem = { kind: "assistant", key: turnKey(turn_id), turn_id, at: null, blocks: [], status: "running", error: null, partial: !fromStart, stopping: false }
  return { ...chat, items: [...chat.items, f(fresh)] }
}

const patchBlocks = <B extends Block>(t: TurnItem, match: (b: Block) => b is B, f: (b: B) => Block): TurnItem =>
  ({ ...t, blocks: t.blocks.map((b) => (match(b) ? f(b) : b)) })

const isTool = (call_id: string) => (b: Block): b is ToolBlock => b.kind === "tool" && b.call_id === call_id
const isPerm = (request_id: string) => (b: Block): b is PermissionBlock => b.kind === "permission" && b.request_id === request_id

/**
 * Applies one event. Every event but text.delta is idempotent: a repeated tool.start, permission.request, proposal or
 * turn.start changes nothing, so a duplicate never adds a second card. A delta is appended each time it arrives: with no
 * event id, two identical deltas can't be told from one repeated, so only the history read after a gap corrects text.
 */
export function apply(chat: Chat, ev: CoordinatorEvent): Chat {
  switch (ev.type) {
    case "turn.start":
      // A turn that starts is the one the server runs now.
      return { ...withTurn(chat, ev.turn_id, (t) => t, true), running: { turn_id: ev.turn_id, certain: true } }
    case "text.delta": {
      const next = withTurn(chat, ev.turn_id, (t) => {
        const last = t.blocks[t.blocks.length - 1]
        if (last?.kind === "text" && last.message_id === ev.message_id) {
          return { ...t, blocks: [...t.blocks.slice(0, -1), { ...last, text: last.text + ev.delta }] }
        }
        // Text after a tool call or a card starts a new paragraph of the same message, so the order stays as it happened.
        return { ...t, blocks: [...t.blocks, { kind: "text", message_id: ev.message_id, text: ev.delta }] }
      })
      return running(next, chat, ev.turn_id)
    }
    case "tool.start": {
      const next = withTurn(chat, ev.turn_id, (t) => t.blocks.some(isTool(ev.call_id))
        ? patchBlocks(t, isTool(ev.call_id), (b) => ({ ...b, name: ev.name, summary: ev.summary || b.summary, args: ev.args }))
        : { ...t, blocks: [...t.blocks, { kind: "tool", call_id: ev.call_id, name: ev.name, summary: ev.summary, args: ev.args, state: "running", result: "", excerpt: "" }] })
      return running(next, chat, ev.turn_id)
    }
    case "tool.end": {
      const done = (b: ToolBlock): ToolBlock => ({ ...b, state: ev.ok ? "ok" : "error", result: ev.summary, excerpt: ev.output_excerpt })
      return withTurn(chat, ev.turn_id, (t) => t.blocks.some(isTool(ev.call_id))
        ? patchBlocks(t, isTool(ev.call_id), done)
        // Its tool.start was missed (a gap): the call is shown with what the end says, the name unknown.
        : { ...t, partial: true, blocks: [...t.blocks, done({ kind: "tool", call_id: ev.call_id, name: "", summary: "", args: undefined, state: "running", result: "", excerpt: "" })] })
    }
    case "permission.request": {
      const next = withTurn(chat, ev.turn_id, (t) => t.blocks.some(isPerm(ev.request_id))
        ? t // already shown: a repeat never resets a choice on its way
        : { ...t, blocks: [...t.blocks, { kind: "permission", request_id: ev.request_id, tool: ev.tool, summary: ev.summary, detail: ev.detail, options: ev.options, state: "pending", chosen: null, decision: null, error: null }] })
      return running(next, chat, ev.turn_id)
    }
    case "permission.resolved":
      return {
        ...chat,
        items: chat.items.map((x) => x.kind === "assistant" && x.blocks.some(isPerm(ev.request_id))
          ? patchBlocks(x, isPerm(ev.request_id), (b) => ({ ...b, state: "resolved", decision: ev.decision, error: null }))
          : x),
      }
    case "proposal": {
      const next = withTurn(chat, ev.turn_id, (t) => t.blocks.some((b) => b.kind === "proposal" && b.proposal_id === ev.proposal_id)
        ? t : { ...t, blocks: [...t.blocks, { kind: "proposal", proposal_id: ev.proposal_id }] })
      return running(next, chat, ev.turn_id)
    }
    case "turn.end": {
      const next = withTurn(chat, ev.turn_id, (t) => ({
        ...t,
        status: ev.ok ? "done" : "failed",
        error: ev.error,
        stopping: false,
        blocks: t.blocks.map((b): Block => b.kind === "tool" && b.state === "running" ? { ...b, state: "unfinished" }
          : b.kind === "permission" && b.state !== "resolved" ? { ...b, state: "closed" } : b),
      }))
      const stillRunning = chat.running && (chat.running.turn_id === ev.turn_id || chat.running.turn_id === null) ? null : chat.running
      return { ...next, running: stillRunning }
    }
  }
}

/** Any event of a turn says that turn runs; it becomes the running one unless another is known for sure. */
function running(next: Chat, before: Chat, turn_id: string): Chat {
  const t = next.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === turn_id)
  if (!t || t.status !== "running") return next
  if (before.running?.certain && before.running.turn_id !== turn_id) return next
  return { ...next, running: { turn_id, certain: true } }
}

/** Applies an event once per SSE id when the server sends ids; without an id it is always applied. */
export function applyOnce(chat: Chat, ev: CoordinatorEvent, eventId: string): Chat {
  if (eventId) {
    if (chat.seen.includes(eventId)) return chat
    return { ...apply(chat, ev), seen: [...chat.seen.slice(-499), eventId] }
  }
  return apply(chat, ev)
}

/** Marks what may be incomplete after the stream dropped: the running turn, and the certainty that it still runs. */
export function markGap(chat: Chat): Chat {
  return {
    ...chat,
    running: chat.running ? { ...chat.running, certain: false } : null,
    items: chat.items.map((x) => (x.kind === "assistant" && x.status === "running" ? { ...x, partial: true } : x)),
  }
}

// ── History ───────────────────────────────────────────────────────────────────────────────────────────────────────

/**
 * One saved block. The contract names the field "blocks" without fixing its shape yet, so a block is read when it
 * looks like one of the event payloads (type or kind: text, tool / tool_call, permission, proposal); anything else is
 * counted as unreadable rather than guessed.
 */
function savedBlock(v: unknown): Block | null {
  if (!isObj(v)) return null
  const kind = str(v.type) || str(v.kind)
  switch (kind) {
    case "text": return typeof v.text === "string" ? { kind: "text", message_id: id(v.message_id) ?? "", text: v.text } : null
    case "tool": case "tool_call": {
      const call_id = id(v.call_id)
      if (!call_id) return null
      const ok = v.ok === true ? "ok" : v.ok === false ? "error" : "unfinished"
      return { kind: "tool", call_id, name: str(v.name), summary: str(v.summary), args: v.args === undefined ? undefined : (v.args as Json), state: ok, result: str(v.result_summary) || str(v.result), excerpt: str(v.output_excerpt) }
    }
    case "permission": {
      const request_id = id(v.request_id)
      if (!request_id) return null
      const decision = typeof v.decision === "string" && v.decision ? v.decision : null
      return { kind: "permission", request_id, tool: str(v.tool), summary: str(v.summary), detail: str(v.detail), options: [], state: decision ? "resolved" : "closed", chosen: null, decision, error: null }
    }
    case "proposal": { const p = id(v.proposal_id); return p ? { kind: "proposal", proposal_id: p } : null }
    default: return null
  }
}

export type History = { items: Item[]; unreadable: number }

/** GET /api/coordinator/history, item by item; a malformed message or block is counted, never shown as something else. */
export function parseHistory(body: Record<string, unknown>): History | null {
  if (!Array.isArray(body.messages)) return null
  let unreadable = 0
  const items: Item[] = []
  body.messages.forEach((m, i) => {
    if (!isObj(m) || (m.role !== "owner" && m.role !== "assistant") || typeof m.text !== "string") { unreadable++; return }
    const key = `h:${id(m.id) ?? i}`
    const at = typeof m.at === "string" ? m.at : null
    const turn_id = id(m.turn_id)
    if (m.role === "owner") { items.push({ kind: "owner", key, text: m.text, at, turn_id, status: "sent", note: null }); return }
    const raw = Array.isArray(m.blocks) ? m.blocks : []
    const parsed = raw.map(savedBlock)
    unreadable += parsed.filter((b) => b === null).length
    const blocks = parsed.filter((b): b is Block => b !== null)
    // Saved text not carried by a text block goes after the actions, where a final answer sits.
    if (!blocks.some((b) => b.kind === "text") && m.text) blocks.push({ kind: "text", message_id: id(m.id) ?? "", text: m.text })
    items.push({ kind: "assistant", key, turn_id, at, blocks, status: "done", error: null, partial: false, stopping: false })
  })
  return { items, unreadable }
}

/**
 * The history replaces what it covers. Kept from this page: a turn still running (the history may hold only its start),
 * its owner message, and owner messages the server has not confirmed. A turn the history holds whole replaces the live one.
 */
export function mergeHistory(chat: Chat, h: History): Chat {
  const runningTurns = new Set(chat.items.filter((x): x is TurnItem => x.kind === "assistant" && x.status === "running" && x.turn_id !== null).map((x) => x.turn_id!))
  const saved = h.items.filter((x) => !(x.kind === "assistant" && x.turn_id !== null && runningTurns.has(x.turn_id)))
  const savedTurns = new Set(saved.map((x) => x.turn_id).filter((t): t is string => t !== null))
  const savedOwnerTurns = new Set(h.items.filter((x) => x.kind === "owner" && x.turn_id !== null).map((x) => x.turn_id!))
  // A message whose POST got no answer is taken as received only when the latest saved owner message is the same text.
  const lastOwner = [...h.items].reverse().find((x) => x.kind === "owner")
  const kept = chat.items.filter((x) => {
    if (x.kind === "assistant") return x.turn_id !== null && runningTurns.has(x.turn_id)
    if (x.turn_id !== null) return !savedOwnerTurns.has(x.turn_id) && !savedTurns.has(x.turn_id)
    return !(x.status === "unknown" && lastOwner?.text === x.text)
  })
  return { ...chat, items: [...saved, ...kept] }
}

/** Whether a turn has visible output yet (text, a tool, a card); used for the "thinking" line. */
export const hasOutput = (t: TurnItem) => t.blocks.some((b) => b.kind !== "text" || b.text.length > 0)

/** A turn this page knows from its own POST, before or after its turn.start: shown as running from the start. */
export function startTurn(chat: Chat, turn_id: string): Chat {
  const known = chat.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === turn_id)
  if (known) return known.status === "running" ? { ...chat, running: { turn_id, certain: true } } : chat
  return { ...withTurn(chat, turn_id, (t) => t, true), running: { turn_id, certain: true } }
}

/** This page's own change to a permission card (a click on its way, its answer). */
export function patchPermission(chat: Chat, request_id: string, f: (b: PermissionBlock) => PermissionBlock): Chat {
  return { ...chat, items: chat.items.map((x) => (x.kind === "assistant" && x.blocks.some(isPerm(request_id)) ? patchBlocks(x, isPerm(request_id), f) : x)) }
}

export function findPermission(chat: Chat, request_id: string): PermissionBlock | null {
  for (const x of chat.items) if (x.kind === "assistant") for (const b of x.blocks) if (b.kind === "permission" && b.request_id === request_id) return b
  return null
}
