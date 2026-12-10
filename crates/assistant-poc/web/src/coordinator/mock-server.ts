/**
 * Development-only fake server for the Coordinator chat, loaded by main.tsx when the dev page is opened with
 * ?mock=<scene>. It replaces fetch and EventSource in the page, so screenshots never reach a real server or account.
 * Scenes: empty, streaming, tool, permission, proposal, live (a full scripted turn on each message sent).
 */
import {
  END_OK, FINAL, FULL_TURN, HISTORY, M, OPENING, PERMISSION, PROPOSAL, RESOLVED, T, TOOL_READ, TOOL_READ_END, TOOL_SEARCH, TOOL_SEARCH_END,
  TOOL_TASK, TOOL_TASK_END, MockEventSource, deltas,
} from "./mock"

const STATE = {
  workflows: [{ id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [], enabled: true, last_run_at: null, run_count: 0 }],
  outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["task_actions", "workflow_toggle", "conversation", "ask", "busy_state", "coordinator"],
  busy: { read_mail: false, ask: false, digest: false, propose: false },
}

const ASK = { id: "h3", role: "owner", text: "Lis mes mails des 7 derniers jours et crée une tâche pour chaque facture à payer.", at: "2026-12-10T09:12:00Z", turn_id: T, blocks: [] }
const START = { type: "turn.start", turn_id: T }

const SCENES: Record<string, { history: object; events: object[] }> = {
  empty: { history: { messages: [] }, events: [] },
  streaming: { history: { messages: [...HISTORY.messages, ASK] }, events: [START, ...deltas(T, M, OPENING), TOOL_SEARCH, TOOL_SEARCH_END, ...deltas(T, M, FINAL.slice(0, 120), 12)] },
  tool: { history: { messages: [ASK] }, events: [START, ...deltas(T, M, OPENING), TOOL_SEARCH, TOOL_SEARCH_END, TOOL_READ, TOOL_READ_END, { ...TOOL_TASK, call_id: "call-x", name: "mail.classify", summary: "Classement de 12 mails" }] },
  permission: { history: { messages: [ASK] }, events: [START, ...deltas(T, M, OPENING), TOOL_SEARCH, TOOL_SEARCH_END, TOOL_READ, TOOL_READ_END, PERMISSION] },
  proposal: {
    history: { messages: [ASK] },
    events: [START, ...deltas(T, M, OPENING), TOOL_SEARCH, TOOL_SEARCH_END, PERMISSION, RESOLVED, TOOL_TASK, TOOL_TASK_END, ...deltas(T, M, FINAL, 40), PROPOSAL, END_OK],
  },
  live: { history: HISTORY, events: [] },
}

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } })

export function installMock(scene: string) {
  const s = SCENES[scene] ?? SCENES.empty
  let turn = 0
  ;(window as unknown as { EventSource: unknown }).EventSource = MockEventSource
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), location.href)
    const method = init?.method ?? "GET"
    if (url.pathname === "/api/state") return json(STATE)
    if (url.pathname === "/api/coordinator/history") return json(s.history)
    if (url.pathname === "/api/coordinator/messages" && method === "POST") {
      const id = `live-${++turn}`
      // A scripted turn, played a few events per frame, so the composer, stop button and cards can be tried by hand.
      const evs = FULL_TURN.map((e) => JSON.parse(JSON.stringify(e).replaceAll(`"${T}"`, `"${id}"`)) as { type: string; request_id?: string })
      const at = evs.findIndex((e) => e.type === "permission.resolved")
      const before = evs.slice(0, at)
      const after = evs.slice(at + 1)
      play(before, () => { pendingRest = after })
      return json({ turn_id: id })
    }
    if (url.pathname.startsWith("/api/coordinator/permissions/") && method === "POST") {
      const request_id = decodeURIComponent(url.pathname.split("/").pop() ?? "")
      const decision = (JSON.parse(String(init?.body ?? "{}")) as { decision?: string }).decision ?? "deny"
      setTimeout(() => { MockEventSource.latest?.emit({ type: "permission.resolved", request_id, decision }); if (pendingRest) { play(pendingRest); pendingRest = null } }, 600)
      return new Response(null, { status: 204 })
    }
    if (url.pathname === "/api/coordinator/cancel" && method === "POST") {
      timers.forEach(clearTimeout)
      setTimeout(() => MockEventSource.latest?.emit({ type: "turn.end", turn_id: `live-${turn}`, ok: false, error: "Arrêté à votre demande." }), 400)
      return new Response(null, { status: 204 })
    }
    return new Response("", { status: 404 })
  }
  let pendingRest: object[] | null = null
  const timers: number[] = []
  const play = (evs: object[], then?: () => void) => {
    evs.forEach((e, i) => timers.push(window.setTimeout(() => MockEventSource.latest?.emit(e), 40 * (i + 1))))
    if (then) timers.push(window.setTimeout(then, 40 * (evs.length + 1)))
  }
  // The scene's events arrive once the page has opened the stream and read the history.
  const wait = window.setInterval(() => {
    const es = MockEventSource.latest
    if (!es) return
    window.clearInterval(wait)
    es.open()
    window.setTimeout(() => s.events.forEach((e) => es.emit(e)), 250)
  }, 20)
}
