/**
 * Development-only fake servers for the Coordinator chat, loaded by main.tsx on the dev server with ?mock=<scene>. It
 * replaces fetch in the page (connect, pairing, session routes), so screenshots never reach a real prototype or WithNav server.
 * Scenes: empty, streaming, tool, permission, proposal, live (each message plays the scripted turn; its permission waits
 * for a click), long (a long conversation, and long lists on every other screen; add &coord=0 for the older chat).
 */
import { MockStream, SESSION, afterPermission, longScenario, envelope, ownerMessage, scenario, sessionStart, textDelta, turnEnd } from "./mock"
import type { Envelope } from "./types"

const STATE = {
  workflows: [{ id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [], enabled: true, last_run_at: null, run_count: 0 }],
  outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["task_actions", "workflow_toggle", "conversation", "ask", "busy_state", "coordinator"],
  busy: { read_mail: false, ask: false, digest: false, propose: false },
}
/** Long synthetic lists for the other screens (scene "long"), so every screen overflows its panel in screenshots. */
function longState(coordinator: boolean) {
  const vendors = ["Acme", "Bureau Plus", "Électricité de Lyon", "Imprimerie Martin", "Cloud Hébergement", "Assurance Mutuelle"]
  const day = (i: number) => new Date(Date.UTC(2026, 11, 10, 9, 0) - i * 7.3e6).toISOString()
  const mails = Array.from({ length: 40 }, (_, i) => ({
    id: `m-${i}`, account_id: i % 2 ? "travail" : "perso", sender: `factures@${vendors[i % 6].toLowerCase().replace(/[^a-z]/g, "")}.example`,
    subject: `${i % 3 ? "Votre facture" : "Reçu de paiement"} n° 2026-${1200 + i} — ${vendors[i % 6]}`, date: day(i),
    classification: { is_invoice: i % 3 !== 0, is_payment_receipt: i % 3 === 0, amount: 40 + i * 7.5, currency: "EUR", vendor: vendors[i % 6], due_date: null },
    sent_to_model: "x", error: null, first_read_at: day(i), last_read_at: day(i), read_count: 1,
  }))
  const tasks = Array.from({ length: 30 }, (_, i) => ({ id: `task-${i}`, title: `Payer ${vendors[i % 6]} — ${(40 + i * 7.5).toFixed(2)} €`, status: i % 4 ? "open" : "done", amount: 40 + i * 7.5, vendor: vendors[i % 6], subject: mails[i].subject, sender: mails[i].sender, source_mail_id: `m-${i}`, created_at: day(i) }))
  const workflows = Array.from({ length: 8 }, (_, i) => ({ id: `wf-${i}`, name: `Règle ${i + 1} : ${vendors[i % 6]}`, kind: i % 2 ? "invoice" : "receipt", schema: null, steps: [{ id: "t", when: null, tool: "create_task", args: { title: { n0: "fields.vendor" } } }], enabled: i % 3 !== 0, last_run_at: day(i), run_count: i * 3 }))
  return { ...STATE, mails, tasks, workflows, capabilities: coordinator ? STATE.capabilities : STATE.capabilities.filter((c) => c !== "coordinator") }
}
const LONG_TRANSCRIPT = { messages: Array.from({ length: 24 }, (_, i) => ({ role: i % 2 ? "assistant" : "owner", text: i % 2 ? "Voici la règle proposée : quand un mail est une facture, créer une tâche avec le fournisseur et le montant lus dans le mail. Rien ne s’active sans votre approbation." : `Demande n° ${i / 2 + 1} : quand un mail est une facture, crée une tâche.`, at: new Date(Date.UTC(2026, 11, 10, 8, i)).toISOString(), proposal_id: i % 2 ? i : null })) }

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } })

export function installMock(scene: string) {
  // ?coord=0: a prototype without the coordinator capability, which keeps the older proposal chat.
  const coordinator = new URLSearchParams(location.search).get("coord") !== "0"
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
    if (url.pathname === "/api/state") return json(scene === "long" ? longState(coordinator) : STATE)
    if (url.pathname === "/api/conversation") return json(scene === "long" ? LONG_TRANSCRIPT : { messages: [] })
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
