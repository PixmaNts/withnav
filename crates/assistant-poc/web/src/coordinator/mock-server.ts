/**
 * Development-only fake server for the Coordinator chat, loaded by main.tsx when the dev page is opened with
 * ?mock=<scene>. It replaces fetch in the page, so screenshots never reach a real server or account.
 * Scenes: empty, streaming (opened mid-turn: snapshot, then the stream), tool, permission (file.access in write
 * mode), proposal, live (a full scripted turn on each message sent; its permission waits for a click).
 */
import {
  ASK, END_OK, FILE_PERMISSION, FINAL, FULL_TURN, HISTORY, M, MockStream, OPENING, PERMISSION, PROPOSAL, RESOLVED, T, TOOL_READ, TOOL_READ_END,
  TOOL_SEARCH, TOOL_SEARCH_END, TOOL_TASK, TOOL_TASK_END, deltas,
} from "./mock"

const STATE = {
  workflows: [{ id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [], enabled: true, last_run_at: null, run_count: 0 }],
  outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["task_actions", "workflow_toggle", "conversation", "ask", "busy_state", "coordinator"],
  busy: { read_mail: false, ask: false, digest: false, propose: false },
}

const strip = ({ type: _t, turn_id: _id, ...rest }: Record<string, unknown>) => rest
const SEARCH_DONE = { type: "tool", ...strip(TOOL_SEARCH), ok: true, result_summary: TOOL_SEARCH_END.summary, output_excerpt: TOOL_SEARCH_END.output_excerpt }
const midTurn = (blocks: object[], extra: object = {}) => ({ turn_id: T, message_id: M, text_so_far: OPENING, blocks_so_far: [{ type: "text", message_id: M, text: OPENING }, ...blocks], ...extra })

const SCENES: Record<string, { history: object; events: object[] }> = {
  empty: { history: { messages: [], active_turn: null, last_event_id: 0 }, events: [] },
  streaming: {
    history: { messages: [...HISTORY.messages, ASK], active_turn: midTurn([SEARCH_DONE]), last_event_id: 52 },
    events: deltas(T, M, FINAL.slice(0, 120), 12),
  },
  tool: {
    history: { messages: [ASK], active_turn: midTurn([SEARCH_DONE]), last_event_id: 52 },
    events: [TOOL_READ, TOOL_READ_END, { ...TOOL_TASK, call_id: "call-x", name: "mail.classify", summary: "Classement de 12 mails" }],
  },
  permission: {
    history: { messages: [ASK], active_turn: midTurn([SEARCH_DONE]), last_event_id: 52 },
    events: [TOOL_READ, TOOL_READ_END, FILE_PERMISSION],
  },
  proposal: {
    history: { messages: [ASK], active_turn: null, last_event_id: 20 },
    events: [{ type: "turn.start", turn_id: T }, ...deltas(T, M, OPENING), TOOL_SEARCH, TOOL_SEARCH_END, PERMISSION, RESOLVED, TOOL_TASK, TOOL_TASK_END, ...deltas(T, M, FINAL, 40), PROPOSAL, END_OK],
  },
  live: { history: HISTORY, events: [] },
}

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } })

export function installMock(scene: string) {
  const s = SCENES[scene] ?? SCENES.empty
  const stream = new MockStream()
  const last = (s.history as { last_event_id: number }).last_event_id
  stream.setNextId(last + 1)
  let turn = 0
  let rest: object[] | null = null
  const timers: number[] = []
  const play = (evs: object[], then?: () => void) => {
    evs.forEach((e, i) => timers.push(window.setTimeout(() => stream.send(e), 40 * (i + 1))))
    if (then) timers.push(window.setTimeout(then, 40 * (evs.length + 1)))
  }
  let first = true
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), location.href)
    const method = init?.method ?? "GET"
    if (url.pathname === "/api/state") return json(STATE)
    if (url.pathname === "/api/coordinator/history") return json(s.history)
    if (url.pathname === "/api/coordinator/events") {
      const res = stream.respond(init)
      if (first) { first = false; window.setTimeout(() => s.events.forEach((e) => stream.send(e)), 200) }
      return res
    }
    if (url.pathname === "/api/coordinator/messages" && method === "POST") {
      const id = `live-${++turn}`
      const evs = FULL_TURN.map((e) => JSON.parse(JSON.stringify(e).replaceAll(`"${T}"`, `"${id}"`)) as { type: string })
      const at = evs.findIndex((e) => e.type === "permission.resolved")
      play(evs.slice(0, at), () => { rest = evs.slice(at + 1) })
      return json({ turn_id: id })
    }
    if (url.pathname.startsWith("/api/coordinator/permissions/") && method === "POST") {
      const request_id = decodeURIComponent(url.pathname.split("/").pop() ?? "")
      const decision = (JSON.parse(String(init?.body ?? "{}")) as { decision?: string }).decision ?? "deny"
      window.setTimeout(() => { stream.send({ type: "permission.resolved", request_id, decision }); if (rest) { play(rest); rest = null } }, 600)
      return new Response(null, { status: 204 })
    }
    if (url.pathname === "/api/coordinator/cancel" && method === "POST") {
      timers.forEach(clearTimeout)
      window.setTimeout(() => stream.send({ type: "turn.end", turn_id: `live-${turn}`, ok: false, error: "Arrêté à votre demande." }), 400)
      return new Response(null, { status: 204 })
    }
    if ((url.pathname === "/api/approve" || url.pathname === "/api/refuse") && method === "POST") return json(STATE)
    return new Response("", { status: 404 })
  }
}
