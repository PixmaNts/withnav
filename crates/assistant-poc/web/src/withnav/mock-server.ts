/**
 * Development-only fake servers for the Coordinator chat, loaded by main.tsx on the dev server with ?mock=<scene>. It
 * replaces fetch in the page (connect, pairing, session routes), so screenshots never reach a real prototype or WithNav server.
 * Scenes: empty, streaming, tool, permission, proposal, live (each message plays the scripted turn; its permission waits
 * for a click).
 */
import { MockStream, SESSION, afterPermission, longScenario, envelope, ownerMessage, scenario, sessionStart, textDelta, turnEnd } from "./mock"
import type { Envelope } from "./types"

const STATE = {
  workflows: [{ id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [], enabled: true, last_run_at: null, run_count: 0 }],
  outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["task_actions", "workflow_toggle", "conversation", "ask", "busy_state", "coordinator"],
  busy: { read_mail: false, ask: false, digest: false, propose: false },
}
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } })

export function installMock(scene: string) {
  const all = scenario()
  const upTo = (kind: string, nth = 1) => { let n = 0; return all.slice(0, all.findIndex((e) => e.kind === kind && ++n === nth) + 1) }
  const scenes: Record<string, Envelope[]> = {
    empty: [envelope(0, "session.start", sessionStart())],
    streaming: [...upTo("tool.post_call", 1), ...[" Deux factures", " semblent à payer"].map((t, i) => envelope(100 + i, "llm.delta", textDelta(t)))],
    tool: upTo("tool.post_call", 2),
    permission: all,
    proposal: [...all, ...afterPermission(all.length)],
    live: [envelope(0, "session.start", sessionStart())],
    long: longScenario(),
  }
  // The shipped entry path, faked: connect names the session, the code is exchanged, the session is read, and
  // "Nouvelle conversation" creates another one with its own stream.
  const sessions = new Map<string, { initial: Envelope[]; stream: MockStream }>()
  sessions.set(SESSION, { initial: scenes[scene] ?? scenes.empty, stream: new MockStream() })
  let latest = SESSION
  let created = 0
  const initial = sessions.get(SESSION)!.initial
  let seq = initial[initial.length - 1].seq + 1
  let held: Envelope[] = []
  const streamOf = (id: string) => sessions.get(id)!.stream
  const later = (id: string, es: Envelope[], step = 60) => es.forEach((e, i) => setTimeout(() => streamOf(id).send(e), step * (i + 1)))
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), location.href)
    const method = init?.method ?? "GET"
    if (url.pathname === "/api/state") return json(STATE)
    if (url.pathname === "/api/coordinator/connect") return json({ pairing_code: "mock-code", session_id: latest })
    if (url.pathname === "/v1/pair/exchange" && method === "POST") return json({ credential: "mock-credential", expires_at: new Date(Date.now() + 12 * 3600_000).toISOString() })
    if (url.pathname === "/v1/sessions" && method === "POST") {
      const id = `01MOCKSESS10N${String(++created).padStart(13, "0")}`
      sessions.set(id, { initial: [envelope(0, "session.start", sessionStart())], stream: new MockStream() })
      latest = id
      return json({ session_id: id, root_actor_id: "agent:main", actor_state: "idle" })
    }
    const m = /^\/v1\/sessions\/([0-9A-Z]+)(\/.*)?$/.exec(url.pathname)
    if ((url.pathname === "/api/approve" || url.pathname === "/api/refuse") && method === "POST") return json(STATE)
    if (!m || !sessions.has(m[1])) return new Response("", { status: 404 })
    const [, id, rest = ""] = m
    if (rest === "" && method === "GET") return json({ session_id: id, actor_state: "idle", workspace: "/home/owner/.assistant", current_seq: 0 })
    if (rest === "/events") {
      const res = streamOf(id).respond(init)
      setTimeout(() => streamOf(id).send(...sessions.get(id)!.initial), 50)
      return res
    }
    if (rest === "/messages" && method === "POST") {
      const text = (JSON.parse(String(init?.body ?? "{}")) as { content?: { text?: string }[] }).content?.[0]?.text ?? ""
      const turn = scenario().slice(2).map((e) => ({ ...e, seq: 0 }))
      const script = [envelope(seq, "message.received", ownerMessage(text)), ...turn.map((e, i) => ({ ...e, seq: seq + 1 + i }))]
      seq += script.length
      held = afterPermission(seq)
      seq += held.length
      later(id, script)
      return json({ command_id: "01MOCKCMD", accepted: true, actor_state: "running" })
    }
    if (rest.startsWith("/permissions/") && method === "POST") {
      const decision = (JSON.parse(String(init?.body ?? "{}")) as { decision?: string }).decision
      const after = decision === "reject"
        ? [{ ...held[0], payload: { ...held[0].payload, resolution: "reject" } }, envelope(held[0].seq + 1, "turn.end", turnEnd("done"))]
        : held.map((e, i) => (i === 0 ? { ...e, payload: { ...e.payload, resolution: decision } } : e))
      later(id, after, 80)
      return json({ accepted: true })
    }
    if (rest === "/stop" && method === "POST") {
      setTimeout(() => streamOf(id).send(envelope(seq++, "turn.end", turnEnd("interrupted"))), 300)
      return json({ accepted: true, actor_state: "idle" })
    }
    return new Response("", { status: 404 })
  }
}
