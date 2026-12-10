import type { Json, Workflow } from "../api"

/**
 * The Coordinator chat: the owner talks to one agent that answers in text and can also act (tool calls, permission
 * requests, workflow proposals). Everything here comes from the server's event stream and history, both untrusted:
 * values are read field by field, and anything malformed is dropped rather than guessed.
 *
 * Contract as confirmed by the pilot (2026-12-10):
 * - events: turn.start, text.delta, tool.start, tool.end, permission.request, permission.resolved, proposal, turn.end,
 *   and resync. Each carries a monotonically increasing integer SSE id within one server process; the server keeps
 *   the last 500 and replays after Last-Event-ID; an id it can't replay (too old, or from another process) gets one
 *   resync event, and the page then reloads the history.
 * - GET history: messages, active_turn (the running turn as a snapshot) and last_event_id, the id the stream resumes
 *   after. Snapshot first, then the stream from that id: nothing is lost or shown twice at the boundary.
 * - a proposal carries the whole proposal (explanation, workflow, errors, status), live and in history.
 */

export const PERMISSION_OPTIONS = ["allow_once", "allow_always", "deny"] as const
export type PermissionOption = (typeof PERMISSION_OPTIONS)[number]

/** What a permission is about. file.access sends {path, mode}; other tools send text, or JSON shown as is. */
export type PermissionDetail =
  | { kind: "none" }
  | { kind: "text"; text: string }
  | { kind: "file"; path: string; mode: "read" | "write" }
  | { kind: "json"; value: Json }

export const PROPOSAL_STATUSES = ["pending", "approved", "refused", "superseded"] as const
/** "unknown": a status this page doesn't know; nothing can be done on it from here. */
export type ProposalStatus = (typeof PROPOSAL_STATUSES)[number] | "unknown"

export type ProposalData = {
  proposal_id: string
  /** The id exactly as the server sent it (number or string), sent back as is to /api/approve and /api/refuse. */
  raw_id: number | string
  explanation: string
  /** null when the server sent no readable workflow: the card then can't be approved. */
  workflow: Workflow | null
  errors: string[]
  status: ProposalStatus
}

type PermissionRequest = { request_id: string; tool: string; summary: string; detail: PermissionDetail; options: PermissionOption[] }

export type CoordinatorEvent =
  | { type: "turn.start"; turn_id: string }
  | { type: "text.delta"; turn_id: string; message_id: string; delta: string }
  | { type: "tool.start"; turn_id: string; call_id: string; name: string; summary: string; args: Json }
  | { type: "tool.end"; turn_id: string; call_id: string; ok: boolean; summary: string; output_excerpt: string }
  | ({ type: "permission.request"; turn_id: string } & PermissionRequest)
  | { type: "permission.resolved"; request_id: string; decision: string }
  | ({ type: "proposal"; turn_id: string } & ProposalData)
  | { type: "turn.end"; turn_id: string; ok: boolean; error: string | null }
  | { type: "resync" }

export type TextBlock = { kind: "text"; message_id: string; text: string }
export type ToolBlock = {
  kind: "tool"; call_id: string; name: string; summary: string; args: Json | undefined
  /** "unfinished": the turn ended (or history was saved) without a tool.end for it. */
  state: "running" | "ok" | "error" | "unfinished"
  result: string; excerpt: string
}
/**
 * One permission request. "pending" is the only state with live buttons. "sending": this tab's click is on its way.
 * "submitted": the server answered 204, which only says it took the choice; the card says decided only after
 * permission.resolved. "unknown": no complete answer came back, so the choice may or may not have been taken; it is
 * never sent again on its own. "closed": no longer awaited (turn ended, server said inactive) with no decision seen.
 */
export type PermissionBlock = {
  kind: "permission"; request_id: string; tool: string; summary: string; detail: PermissionDetail; options: PermissionOption[]
  state: "pending" | "sending" | "submitted" | "unknown" | "resolved" | "closed"
  chosen: PermissionOption | null
  decision: string | null
  error: string | null
}
export type ProposalBlock = { kind: "proposal" } & ProposalData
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
  /** Events may be missing: the turn was first seen mid-way (the history could not be read). */
  partial: boolean
  /** The owner asked to stop it; the turn is shown stopped only when turn.end arrives. */
  stopping: boolean
}
export type Item = OwnerItem | TurnItem

export type Chat = {
  items: Item[]
  /** The turn the server runs, as far as this page knows; certain false while the stream is down or after a busy 409. */
  running: { turn_id: string | null; certain: boolean } | null
}

export const emptyChat: Chat = { items: [], running: null }

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
/** An id as a non-empty string; numbers are accepted and written in base 10. */
const id = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : typeof v === "number" && Number.isFinite(v) ? String(v) : null)
const str = (v: unknown) => (typeof v === "string" ? v : "")

export function detailOf(v: unknown): PermissionDetail {
  if (v === undefined || v === null || v === "") return { kind: "none" }
  if (typeof v === "string") return { kind: "text", text: v }
  if (isObj(v) && typeof v.path === "string" && (v.mode === "read" || v.mode === "write")) return { kind: "file", path: v.path, mode: v.mode }
  return { kind: "json", value: v as Json }
}

function permissionOf(v: Record<string, unknown>): PermissionRequest | null {
  const request_id = id(v.request_id)
  if (!request_id) return null
  // Only the options this page knows are offered, in the contract's order; an unknown one is never guessed at.
  const offered = Array.isArray(v.options) ? v.options : []
  return { request_id, tool: str(v.tool), summary: str(v.summary), detail: detailOf(v.detail), options: PERMISSION_OPTIONS.filter((o) => offered.includes(o)) }
}

function proposalOf(v: Record<string, unknown>): ProposalData | null {
  const raw = v.proposal_id
  const proposal_id = id(raw)
  if (!proposal_id) return null
  return {
    proposal_id,
    raw_id: typeof raw === "number" ? raw : proposal_id,
    explanation: str(v.explanation),
    workflow: isObj(v.workflow) && Array.isArray(v.workflow.steps) ? (v.workflow as unknown as Workflow) : null,
    errors: Array.isArray(v.errors) ? v.errors.map((e) => (typeof e === "string" ? e : JSON.stringify(e))) : [],
    status: (PROPOSAL_STATUSES as readonly unknown[]).includes(v.status) ? (v.status as ProposalStatus) : "unknown",
  }
}

/** One event of the stream, or null when it isn't valid JSON or misses a field the contract requires. */
export function parseEvent(raw: string): CoordinatorEvent | null {
  let v: unknown
  try { v = JSON.parse(raw) } catch { return null }
  if (!isObj(v)) return null
  const turn_id = id(v.turn_id)
  switch (v.type) {
    case "resync": return { type: "resync" }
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
      const p = permissionOf(v)
      return turn_id && p ? { type: "permission.request", turn_id, ...p } : null
    }
    case "permission.resolved": {
      const request_id = id(v.request_id)
      return request_id && typeof v.decision === "string" ? { type: "permission.resolved", request_id, decision: v.decision } : null
    }
    case "proposal": {
      const p = proposalOf(v)
      return turn_id && p ? { type: "proposal", turn_id, ...p } : null
    }
    case "turn.end":
      return turn_id && typeof v.ok === "boolean" ? { type: "turn.end", turn_id, ok: v.ok, error: typeof v.error === "string" && v.error ? v.error : null } : null
    default: return null
  }
}

/** An SSE id as the integer the contract promises, or null for a missing or malformed one. */
export function eventIdOf(raw: string | null): number | null {
  return raw !== null && /^\d{1,15}$/.test(raw) ? Number(raw) : null
}

const turnKey = (turn_id: string) => `turn:${turn_id}`

function withTurn(chat: Chat, turn_id: string, f: (t: TurnItem) => TurnItem, fromStart = false): Chat {
  const i = chat.items.findIndex((x) => x.kind === "assistant" && x.turn_id === turn_id)
  if (i >= 0) {
    const items = chat.items.slice()
    items[i] = f(items[i] as TurnItem)
    return { ...chat, items }
  }
  // A turn first seen mid-way (without its turn.start nor a snapshot): earlier events are missing.
  const fresh: TurnItem = { kind: "assistant", key: turnKey(turn_id), turn_id, at: null, blocks: [], status: "running", error: null, partial: !fromStart, stopping: false }
  return { ...chat, items: [...chat.items, f(fresh)] }
}

const patchBlocks = <B extends Block>(t: TurnItem, match: (b: Block) => b is B, f: (b: B) => Block): TurnItem =>
  ({ ...t, blocks: t.blocks.map((b) => (match(b) ? f(b) : b)) })

const isTool = (call_id: string) => (b: Block): b is ToolBlock => b.kind === "tool" && b.call_id === call_id
const isPerm = (request_id: string) => (b: Block): b is PermissionBlock => b.kind === "permission" && b.request_id === request_id
const isProp = (proposal_id: string) => (b: Block): b is ProposalBlock => b.kind === "proposal" && b.proposal_id === proposal_id

const pendingPermission = (p: PermissionRequest): PermissionBlock => ({ kind: "permission", ...p, state: "pending", chosen: null, decision: null, error: null })

/**
 * Applies one event. Ids make the stream exactly-once (the store drops an id it already applied), and every event but
 * text.delta is idempotent anyway: a repeated tool.start, permission.request or turn.start never adds a second card,
 * and a repeated proposal updates the card in place (its status may have changed).
 */
export function apply(chat: Chat, ev: CoordinatorEvent): Chat {
  switch (ev.type) {
    case "resync": return chat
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
        // Its tool.start was missed: the call is shown with what the end says, the name unknown.
        : { ...t, partial: true, blocks: [...t.blocks, done({ kind: "tool", call_id: ev.call_id, name: "", summary: "", args: undefined, state: "running", result: "", excerpt: "" })] })
    }
    case "permission.request": {
      const { type: _t, turn_id: _id, ...req } = ev
      const next = withTurn(chat, ev.turn_id, (t) => t.blocks.some(isPerm(ev.request_id))
        ? t // already shown: a repeat never resets a choice on its way
        : { ...t, blocks: [...t.blocks, pendingPermission(req)] })
      return running(next, chat, ev.turn_id)
    }
    case "permission.resolved":
      // A decision for a request this page never showed changes nothing.
      return patchPermission(chat, ev.request_id, (b) => ({ ...b, state: "resolved", decision: ev.decision, error: null }))
    case "proposal": {
      const { type: _t, turn_id: _id, ...data } = ev
      const next = withTurn(chat, ev.turn_id, (t) => t.blocks.some(isProp(ev.proposal_id))
        ? patchBlocks(t, isProp(ev.proposal_id), (b) => ({ ...b, ...data }))
        : { ...t, blocks: [...t.blocks, { kind: "proposal", ...data }] })
      return running(next, chat, ev.turn_id)
    }
    case "turn.end": {
      const next = withTurn(chat, ev.turn_id, (t) => ({
        ...t,
        status: ev.ok ? "done" : "failed",
        error: ev.error,
        stopping: false,
        blocks: t.blocks.map((b): Block => b.kind === "tool" && b.state === "running" ? { ...b, state: "unfinished" }
          // A choice already sent stays as it is (its outcome may still be confirmed); an unanswered one closes.
          : b.kind === "permission" && b.state === "pending" ? { ...b, state: "closed" } : b),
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

/** While the stream is down, the running turn may have ended unseen: sending is offered (the server 409s if not). */
export function markDisconnected(chat: Chat): Chat {
  return { ...chat, running: chat.running ? { ...chat.running, certain: false } : null }
}

// ── History and snapshot ──────────────────────────────────────────────────────────────────────────────────────────

/** One saved block, in the shape of its event payload with type (or kind): text, tool / tool_call, permission, proposal. */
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
      const p = permissionOf(v)
      if (!p) return null
      const decision = typeof v.decision === "string" && v.decision ? v.decision : null
      // A saved request is never live: only the snapshot's pending_permission gets buttons.
      return { kind: "permission", ...p, options: [], state: decision ? "resolved" : "closed", chosen: null, decision, error: null }
    }
    case "proposal": { const p = proposalOf(v); return p ? { kind: "proposal", ...p } : null }
    default: return null
  }
}

export type Snapshot = {
  items: Item[]
  /** The running turn, rebuilt from active_turn; null when none runs. */
  active: TurnItem | null
  /** The SSE id the stream resumes after; null when the server sent none (the stream then starts from now). */
  lastEventId: number | null
  unreadable: number
}

/**
 * GET /api/coordinator/history. A malformed message or block is counted, never shown as something else.
 * active_turn: blocks_so_far in order; text_so_far is the text of message_id so far, placed last (where the next delta
 * continues it) unless blocks_so_far already carries text blocks. pending_permission is the one live permission card.
 */
export function parseSnapshot(body: Record<string, unknown>): Snapshot | null {
  if (!Array.isArray(body.messages)) return null
  let unreadable = 0
  const items: Item[] = []
  const at = (v: unknown) => (typeof v === "string" ? v : null)
  const blocksOf = (raw: unknown) => {
    const parsed = (Array.isArray(raw) ? raw : []).map(savedBlock)
    unreadable += parsed.filter((b) => b === null).length
    return parsed.filter((b): b is Block => b !== null)
  }
  body.messages.forEach((m, i) => {
    if (!isObj(m) || (m.role !== "owner" && m.role !== "assistant") || typeof m.text !== "string") { unreadable++; return }
    const key = `h:${id(m.id) ?? i}`
    const turn_id = id(m.turn_id)
    if (m.role === "owner") { items.push({ kind: "owner", key, text: m.text, at: at(m.at), turn_id, status: "sent", note: null }); return }
    const blocks = blocksOf(m.blocks)
    // Saved text not carried by a text block goes after the actions, where a final answer sits.
    if (!blocks.some((b) => b.kind === "text") && m.text) blocks.push({ kind: "text", message_id: id(m.id) ?? "", text: m.text })
    items.push({ kind: "assistant", key, turn_id, at: at(m.at), blocks, status: "done", error: null, partial: false, stopping: false })
  })

  let active: TurnItem | null = null
  const a = body.active_turn
  if (isObj(a)) {
    const turn_id = id(a.turn_id)
    if (!turn_id) unreadable++
    else {
      const message_id = id(a.message_id) ?? ""
      const blocks = blocksOf(a.blocks_so_far).map((b) => (b.kind === "text" && !b.message_id ? { ...b, message_id } : b))
      if (!blocks.some((b) => b.kind === "text") && typeof a.text_so_far === "string" && a.text_so_far) blocks.push({ kind: "text", message_id, text: a.text_so_far })
      if (isObj(a.pending_permission)) {
        const p = permissionOf(a.pending_permission)
        if (!p) unreadable++
        else {
          const i = blocks.findIndex(isPerm(p.request_id))
          if (i >= 0) blocks[i] = pendingPermission(p)
          else blocks.push(pendingPermission(p))
        }
      }
      active = { kind: "assistant", key: turnKey(turn_id), turn_id, at: null, blocks, status: "running", error: null, partial: false, stopping: false }
    }
  }
  const last = body.last_event_id
  const lastEventId = typeof last === "number" && Number.isInteger(last) && last >= 0 ? last : typeof last === "string" ? eventIdOf(last) : null
  return { items, active, lastEventId, unreadable }
}

/**
 * The page as the snapshot says, at its last_event_id. Kept from this page: only owner messages the server has not
 * confirmed (still sending, or lost and not the latest saved owner text). A choice this tab already sent on the
 * pending permission stays shown as sent: the snapshot can't say it was received, and the click is never repeated.
 */
export function fromSnapshot(chat: Chat, snap: Snapshot): Chat {
  const savedTurns = new Set(snap.items.map((x) => x.turn_id).filter((t): t is string => t !== null))
  const lastOwner = [...snap.items].reverse().find((x) => x.kind === "owner")
  const kept = chat.items.filter((x): x is OwnerItem => x.kind === "owner" && x.status !== "sent" && !(x.turn_id !== null && savedTurns.has(x.turn_id))
    && !(x.status === "unknown" && lastOwner?.text === x.text))
  const saved = snap.items.filter((x) => !(snap.active && x.kind === "assistant" && x.turn_id === snap.active.turn_id))
  let active = snap.active
  if (active) {
    const before = chat.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === active!.turn_id)
    active = {
      ...active,
      stopping: before?.stopping ?? false,
      blocks: active.blocks.map((b) => {
        if (b.kind !== "permission" || b.state !== "pending") return b
        const mine = before?.blocks.find(isPerm(b.request_id))
        return mine && (mine.state === "sending" || mine.state === "submitted" || mine.state === "unknown") ? { ...mine, options: b.options } : b
      }),
    }
  }
  return {
    items: [...saved, ...(active ? [active] : []), ...kept],
    running: active ? { turn_id: active.turn_id, certain: true } : null,
  }
}

/** A turn this page knows from its own POST, before or after its turn.start: shown as running from the start. */
export function startTurn(chat: Chat, turn_id: string): Chat {
  const known = chat.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === turn_id)
  if (known) return known.status === "running" ? { ...chat, running: { turn_id, certain: true } } : chat
  return { ...withTurn(chat, turn_id, (t) => t, true), running: { turn_id, certain: true } }
}

export function patchPermission(chat: Chat, request_id: string, f: (b: PermissionBlock) => PermissionBlock): Chat {
  return { ...chat, items: chat.items.map((x) => (x.kind === "assistant" && x.blocks.some(isPerm(request_id)) ? patchBlocks(x, isPerm(request_id), f) : x)) }
}

export function patchProposal(chat: Chat, proposal_id: string, f: (b: ProposalBlock) => ProposalBlock): Chat {
  return { ...chat, items: chat.items.map((x) => (x.kind === "assistant" && x.blocks.some(isProp(proposal_id)) ? patchBlocks(x, isProp(proposal_id), f) : x)) }
}

export function findPermission(chat: Chat, request_id: string): PermissionBlock | null {
  for (const x of chat.items) if (x.kind === "assistant") for (const b of x.blocks) if (b.kind === "permission" && b.request_id === request_id) return b
  return null
}

export function findProposal(chat: Chat, proposal_id: string): ProposalBlock | null {
  for (const x of chat.items) if (x.kind === "assistant") for (const b of x.blocks) if (b.kind === "proposal" && b.proposal_id === proposal_id) return b
  return null
}

/** Whether a turn has visible output yet (text, a tool, a card); used for the "thinking" line. */
export const hasOutput = (t: TurnItem) => t.blocks.some((b) => b.kind !== "text" || b.text.length > 0)

/** A proposal can be approved only when pending, with a readable workflow and no error: never on partial data. */
export const approvable = (p: ProposalData) => p.status === "pending" && p.workflow !== null && p.errors.length === 0
