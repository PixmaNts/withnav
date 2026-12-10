// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { App } from "./app"

/**
 * The page against a fake server, for both the older contract (no task, workflow, conversation or ask routes) and the
 * newer one. Every request is recorded with its method, path and exact body, so a test can prove which requests a
 * screen sends, and that opening the page sends no POST.
 */
type Call = { method: string; path: string; body: string | null }
type Reply = { status: number; body?: unknown; allow?: string; raw?: string }
type Handler = (c: Call) => Reply | undefined

let calls: Call[] = []

function serve(handler: Handler) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const r = handler(c) ?? { status: 404, raw: "" }
    const headers = new Headers(r.allow ? { allow: r.allow } : {})
    return new Response(r.raw ?? (r.body === undefined ? "" : JSON.stringify(r.body)), { status: r.status, headers })
  }))
}

const posts = () => calls.filter((c) => c.method === "POST")

const MAIL_ID = "m-0001"
const OLD_STATE = {
  workflows: [{ id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [] }],
  outbox: [],
  tasks: [{ id: "task-1", title: "Payer Acme", status: "open", amount: 125, vendor: "Acme", subject: "Facture", sender: "acme@example.com" }],
  trace: [],
  model_configured: true,
  mails: [{ account_id: "a", sender: "acme@example.com", subject: "Facture", date: "2026-12-09T10:00:00Z", classification: null, sent_to_model: "x", error: null }],
}
const NEW_STATE = {
  ...OLD_STATE,
  workflows: [
    { id: "invoice", name: "Factures", kind: "invoice", schema: null, steps: [], enabled: true, last_run_at: "2026-12-09T10:05:00Z", run_count: 3 },
    { id: "receipt", name: "Reçus", kind: "receipt", schema: null, steps: [], enabled: false, last_run_at: null, run_count: 0 },
  ],
  tasks: [
    { ...OLD_STATE.tasks[0], source_mail_id: MAIL_ID, created_at: "2026-12-09T10:05:00Z" },
    { id: "task-2", title: "Relancer Beta", status: "open", subject: "Relance", sender: "b@example.com", source_mail_id: "m-unknown" },
  ],
  mails: [{ ...OLD_STATE.mails[0], id: MAIL_ID }],
}

/** The older server: the routes of the 2026-12 router, which answers OPTIONS with 405 + Allow or with 404. */
const oldServer: Handler = (c) => {
  if (c.method === "OPTIONS") return ["/api/replay", "/api/propose", "/api/approve", "/api/refuse"].includes(c.path) ? { status: 405, allow: "POST" } : { status: 404 }
  if (c.path === "/api/state" && c.method === "GET") return { status: 200, body: OLD_STATE }
  return undefined
}

const NEW_POST = /^\/api\/(tasks\/[^/]+\/(done|reopen)|workflows\/[^/]+\/(enable|disable)|ask|replay|propose|approve|refuse)$/
function newServer(extra?: Handler): Handler {
  return (c) => {
    const e = extra?.(c)
    if (e) return e
    if (c.method === "OPTIONS") return NEW_POST.test(c.path) ? { status: 405, allow: "POST" } : c.path === "/api/conversation" ? { status: 405, allow: "GET,HEAD" } : { status: 404 }
    if (c.path === "/api/state") return { status: 200, body: NEW_STATE }
    if (c.path === "/api/conversation") return {
      status: 200,
      body: { messages: [
        { role: "owner", text: "Quand un mail est une facture, crée une tâche", at: "2026-12-09T09:00:00Z" },
        { role: "assistant", text: "Voici la règle proposée.", at: "2026-12-09T09:00:05Z", proposal_id: 4 },
      ] },
    }
    return undefined
  }
}

beforeEach(() => {
  location.hash = ""
  Element.prototype.scrollIntoView = () => {}
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  render(<App />)
  await screen.findByRole("main")
  await waitFor(() => expect(calls.some((c) => c.path === "/api/state")).toBe(true))
  await settle()
  await settle()
}

describe("older server", () => {
  it("hides the new controls and sends no POST on load", async () => {
    serve(oldServer)
    await open("taches")
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(posts()).toEqual([])
    // Without a capabilities field the checks are OPTIONS only; the conversation is not read once its check says no.
    expect(calls.filter((c) => c.method === "OPTIONS").map((c) => c.path).sort()).toEqual(
      ["/api/ask", "/api/conversation", "/api/tasks/_/done", "/api/tasks/_/reopen", "/api/workflows/_/disable", "/api/workflows/_/enable"])
    expect(calls.filter((c) => c.method !== "OPTIONS").map((c) => `${c.method} ${c.path}`)).toEqual(["GET /api/state"])
    expect(screen.getByText(/Lien vers le mail indisponible/)).toBeTruthy()
  })

  it("has no on/off switch, no ask box, and replays all with {}", async () => {
    serve(oldServer)
    await open("workflows")
    expect(screen.queryByRole("switch")).toBeNull()
    expect(screen.queryByText(/Dernière exécution le/)).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: /Rejouer tous les actifs/ }))
    await settle()
    expect(posts()).toEqual([{ method: "POST", path: "/api/replay", body: "{}" }])
    cleanup()
    serve(oldServer)
    await open("mails")
    expect(screen.queryByText("Question sur mes mails")).toBeNull()
  })

  it("keeps the conversation in this tab when the server has none", async () => {
    serve(oldServer)
    await open("conversation")
    expect(screen.getByText(/La conversation n’est gardée que dans cet onglet/)).toBeTruthy()
    expect((screen.getByRole("button", { name: "Envoyer la demande" }) as HTMLButtonElement).disabled).toBe(false)
  })
})

describe("newer server", () => {
  it("closes a task with exactly one POST and shows the server's answer", async () => {
    serve(newServer((c) => c.method === "POST" && c.path === "/api/tasks/task-1/done"
      ? { status: 200, body: { ...NEW_STATE, tasks: [{ ...NEW_STATE.tasks[0], status: "done", closed_at: "2026-12-10T08:00:00Z" }, NEW_STATE.tasks[1]] } }
      : undefined))
    await open("taches")
    expect(posts()).toEqual([])
    const card = screen.getByRole("article", { name: "Payer Acme" })
    fireEvent.click(within(card).getByRole("button", { name: /Marquer terminée/ }))
    await settle()
    expect(posts()).toEqual([{ method: "POST", path: "/api/tasks/task-1/done", body: null }])
    expect(screen.getByText("Marquée terminée.")).toBeTruthy()
    expect(within(screen.getByRole("article", { name: "Payer Acme" })).getByText("Clôturée le")).toBeTruthy()
  })

  it("links a task to its source mail only by exact id, and reports an unknown id", async () => {
    serve(newServer())
    await open("taches")
    const link = within(screen.getByRole("article", { name: "Payer Acme" })).getByRole("link", { name: /Voir le mail source/ })
    expect(link.getAttribute("href")).toBe(`#mails/${MAIL_ID}`)
    const other = screen.getByRole("article", { name: "Relancer Beta" })
    expect(within(other).queryByRole("link", { name: /Voir le mail source/ })).toBeNull()
    expect(within(other).getByText(/Mail source introuvable/)).toBeTruthy()
  })

  it("selects the exact mail from #mails/<id> and reports an unknown one", async () => {
    serve(newServer())
    await open(`mails/${MAIL_ID}`)
    expect(screen.getByText("(mail sélectionné)")).toBeTruthy()
    cleanup()
    serve(newServer())
    await open("mails/nope")
    expect(screen.getByRole("alert").textContent).toMatch(/aucun mail enregistré ne porte l’identifiant nope/)
  })

  it("pauses a workflow, replays one with its id, and shows the last run only as sent", async () => {
    serve(newServer((c) => c.method === "POST" && c.path === "/api/workflows/invoice/disable"
      ? { status: 200, body: { ...NEW_STATE, workflows: [{ ...NEW_STATE.workflows[0], enabled: false }, NEW_STATE.workflows[1]] } }
      : c.method === "POST" && c.path === "/api/replay"
        ? { status: 200, body: { app: NEW_STATE, runs: 2, errors: 0, workflows: [{ id: "invoice", kind: "invoice", runs: 2, errors: 0 }] } }
        : undefined))
    await open("workflows")
    const inv = screen.getByRole("article", { name: "Factures" })
    expect(within(inv).getByText(/Dernière exécution le/)).toBeTruthy()
    expect(within(inv).getByText(/3 exécutions au total/)).toBeTruthy()
    const rec = screen.getByRole("article", { name: "Reçus" })
    expect(within(rec).getByText("En pause")).toBeTruthy()
    expect(within(rec).getByText("Jamais exécuté")).toBeTruthy()
    expect((within(rec).getByRole("button", { name: /Rejouer sur les mails déjà lus/ }) as HTMLButtonElement).disabled).toBe(true)

    fireEvent.click(within(inv).getByRole("button", { name: /Rejouer sur les mails déjà lus/ }))
    await settle()
    expect(posts()).toEqual([{ method: "POST", path: "/api/replay", body: JSON.stringify({ workflow_id: "invoice" }) }])

    fireEvent.click(within(screen.getByRole("article", { name: "Factures" })).getByRole("switch", { name: /Activé/ }))
    await settle()
    expect(posts()[1]).toEqual({ method: "POST", path: "/api/workflows/invoice/disable", body: null })
    expect(within(screen.getByRole("article", { name: "Factures" })).getByText(/En pause : lectures et rejeux l’ignorent/)).toBeTruthy()
  })

  it("shows a saved proposal as history, never as something to approve", async () => {
    serve(newServer())
    await open("conversation")
    expect(screen.getByText("Voici la règle proposée.")).toBeTruthy()
    expect(screen.getByText("Proposition")).toBeTruthy()
    expect(screen.queryByText(/#4/)).toBeNull()
    expect(screen.queryByRole("button", { name: /Approuver/ })).toBeNull()
    expect(posts()).toEqual([])
  })

  it("asks once per click, with the exact body, and links only resolvable sources", async () => {
    serve(newServer((c) => c.method === "POST" && c.path === "/api/ask"
      ? { status: 200, body: { answer: "Une facture Acme reste ouverte.", sources: [MAIL_ID, "m-ghost"], sent_to_model: { model: "m", messages: [{ role: "user", content: "q" }] } } }
      : undefined))
    await open("aujourdhui")
    expect(posts()).toEqual([])
    const box = screen.getByRole("region", { name: "Question sur mes mails" })
    fireEvent.change(within(box).getByLabelText(/Votre question/), { target: { value: "Quoi payer ?" } })
    const send = within(box).getByRole("button", { name: "Demander" })
    fireEvent.click(send)
    fireEvent.click(send)
    await settle()
    expect(posts()).toEqual([{ method: "POST", path: "/api/ask", body: JSON.stringify({ question: "Quoi payer ?" }) }])
    expect(within(box).getByRole("link", { name: "Facture" }).getAttribute("href")).toBe(`#mails/${MAIL_ID}`)
    expect(within(box).getByText(/1 source introuvable/).textContent).toContain("m-ghost")
    expect(within(box).getByText("Ce qui a été envoyé au modèle")).toBeTruthy()
  })
})

describe("route check not conclusive", () => {
  /** OPTIONS answered by something that says nothing (500, no Allow). */
  let conclusive = false
  const vague: Handler = (c) => (c.method !== "OPTIONS" ? undefined
    : conclusive && NEW_POST.test(c.path) ? { status: 405, allow: "POST" } : { status: 500, raw: "" })

  it("keeps the control hidden, says so, and re-checks with OPTIONS only", async () => {
    conclusive = false
    serve((c) => vague(c) ?? oldServer(c))
    await open("taches")
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(screen.getByText(/Clôture manuelle : impossible de vérifier que ce serveur la propose/)).toBeTruthy()
    conclusive = true
    fireEvent.click(screen.getByRole("button", { name: "Vérifier de nouveau" }))
    await settle()
    expect(posts()).toEqual([])
    expect(screen.getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
  })

  it("says the question box could not be checked, and sends no POST", async () => {
    conclusive = false
    serve((c) => vague(c) ?? oldServer(c))
    await open("mails")
    expect(screen.getByText(/Question sur mes mails : impossible de vérifier/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Demander" })).toBeNull()
    expect(posts()).toEqual([])
  })
})

describe("answers to the owner's click", () => {
  const yes: Handler = (c) => (c.method === "OPTIONS" && NEW_POST.test(c.path) ? { status: 405, allow: "POST" } : undefined)
  const withPost = (r: Reply | "throw"): Handler => (c) => {
    if (c.method === "POST" && c.path.startsWith("/api/tasks/")) {
      if (r === "throw") throw new TypeError("network")
      return r
    }
    return yes(c) ?? oldServer(c)
  }
  const click = async () => {
    await open("taches")
    fireEvent.click(screen.getByRole("button", { name: /Marquer terminée/ }))
    await settle()
    await settle()
  }

  it("hides the control after a 404 without a handler body, without claiming success", async () => {
    serve(withPost({ status: 404, raw: "" }))
    await click()
    expect(posts()).toHaveLength(1)
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(screen.getByText(/Clôture manuelle indisponible sur ce serveur/)).toBeTruthy()
    expect(screen.queryByText("Marquée terminée.")).toBeNull()
  })

  it("hides the control after a 405", async () => {
    serve(withPost({ status: 405, raw: "" }))
    await click()
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
  })

  it("keeps the control, shows the error and re-reads the state when the handler answers 404 for a missing task", async () => {
    serve(withPost({ status: 404, body: { error: "Tâche inconnue." } }))
    await click()
    expect(screen.getByText(/Clôture de la tâche impossible : Tâche inconnue\. \(HTTP 404\) État relu\./)).toBeTruthy()
    expect(calls.filter((c) => c.path === "/api/state").length).toBe(2)
    expect(screen.getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
  })

  it("keeps the control and shows a 5xx", async () => {
    serve(withPost({ status: 500, body: { error: "Enregistrement impossible." } }))
    await click()
    expect(screen.getByText(/Clôture de la tâche impossible : Enregistrement impossible\. \(HTTP 500\)/)).toBeTruthy()
    expect(screen.getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
  })

  it("reports a lost answer as unknown, re-reads the state, and keeps the control", async () => {
    serve(withPost("throw"))
    await click()
    expect(screen.getByText(/Clôture de la tâche : résultat inconnu/)).toBeTruthy()
    expect(calls.filter((c) => c.path === "/api/state").length).toBe(2)
    expect(posts()).toHaveLength(1)
    expect(screen.getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
  })
})

describe("state.capabilities", () => {
  const ALL = ["task_actions", "workflow_toggle", "conversation", "ask"]
  /** The newer server whose state lists these capabilities; its OPTIONS answers must never be asked. */
  const listing = (caps: unknown): Handler => (c) => (c.path === "/api/state" ? { status: 200, body: { ...NEW_STATE, capabilities: caps } } : newServer()(c))
  const options = () => calls.filter((c) => c.method === "OPTIONS")

  it("decides alone when present: every listed control shows, with no OPTIONS request", async () => {
    serve(listing(ALL))
    await open("taches")
    expect(within(screen.getByRole("article", { name: "Payer Acme" })).getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
    cleanup(); serve(listing(ALL)); await open("workflows")
    expect(within(screen.getByRole("article", { name: "Factures" })).getByRole("switch", { name: /Activé/ })).toBeTruthy()
    cleanup(); serve(listing(ALL)); await open("conversation")
    expect(screen.getByText("Voici la règle proposée.")).toBeTruthy()
    cleanup(); serve(listing(ALL)); await open("mails")
    expect(screen.getByRole("region", { name: "Question sur mes mails" })).toBeTruthy()
    expect(options()).toEqual([])
    expect(posts()).toEqual([])
  })

  it("treats an empty list as none, even when the routes exist, and sends no OPTIONS nor conversation read", async () => {
    serve(listing([]))
    await open("taches")
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(screen.queryByText(/impossible de vérifier/)).toBeNull()
    cleanup(); serve(listing([])); await open("conversation")
    expect(screen.getByText(/La conversation n’est gardée que dans cet onglet/)).toBeTruthy()
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["GET /api/state"])
  })

  it("shows only what is listed and ignores unknown names", async () => {
    serve(listing(["ask", "something_new"]))
    await open("mails")
    expect(screen.getByRole("region", { name: "Question sur mes mails" })).toBeTruthy()
    cleanup(); serve(listing(["ask", "something_new"])); await open("taches")
    expect(screen.queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(options()).toEqual([])
    expect(calls.some((c) => c.path === "/api/conversation")).toBe(false)
  })

  it("still hides a listed control whose route answers 405", async () => {
    serve((c) => (c.method === "POST" && c.path.startsWith("/api/tasks/") ? { status: 405, raw: "" } : listing(["task_actions"])(c)))
    await open("taches")
    fireEvent.click(within(screen.getByRole("article", { name: "Payer Acme" })).getByRole("button", { name: /Marquer terminée/ }))
    await settle(); await settle()
    expect(within(screen.getByRole("article", { name: "Payer Acme" })).queryByRole("button", { name: /Marquer terminée/ })).toBeNull()
    expect(options()).toEqual([])
  })
})

describe("OPTIONS fallback without a capabilities field", () => {
  it("reads the conversation after OPTIONS lists GET, and checks each endpoint on its own", async () => {
    // done and the conversation exist; reopen, the workflow routes and ask don't.
    serve((c) => {
      if (c.method === "OPTIONS") return c.path === "/api/tasks/_/done" ? { status: 405, allow: "POST" } : c.path === "/api/conversation" ? { status: 405, allow: "GET,HEAD" } : { status: 404 }
      if (c.path === "/api/conversation" && c.method === "GET") return { status: 200, body: { messages: [{ role: "owner", text: "Gardé par le serveur", at: null }] } }
      return oldServer(c)
    })
    await open("conversation")
    expect(screen.getByText("Gardé par le serveur")).toBeTruthy()
    cleanup()
    serve((c) => (c.method === "OPTIONS" && c.path === "/api/tasks/_/done" ? { status: 405, allow: "POST" } : c.method === "OPTIONS" && c.path === "/api/tasks/_/reopen" ? { status: 405, allow: "GET" } : oldServer(c)))
    await open("taches")
    expect(screen.getByRole("button", { name: /Marquer terminée/ })).toBeTruthy()
    expect(posts()).toEqual([])
  })

  it("never takes a lost check as absent: the conversation says it could not be checked", async () => {
    serve((c) => {
      if (c.method === "OPTIONS") throw new TypeError("network")
      return oldServer(c)
    })
    await open("conversation")
    expect(screen.getByText(/Conversation enregistrée : impossible de vérifier/)).toBeTruthy()
    expect(screen.queryByText(/La conversation n’est gardée que dans cet onglet/)).toBeNull()
    expect(calls.some((c) => c.method === "GET" && c.path === "/api/conversation")).toBe(false)
  })
})

describe("plain reading of workflows, tasks and proposals", () => {
  const BANK = {
    id: "releves", name: "Relevés bancaires", kind: "mail", enabled: true, last_run_at: null, run_count: 0,
    schema: { type: "object", properties: { subject: { type: "string" }, amount: { type: "number" } } },
    steps: [
      { id: "verifier", when: "'Relevé de compte disponible' in fields.subject", tool: "create_task", args: { title: "Vérifier le relevé" } },
      { id: "prevenir", when: null, tool: "notify", args: { owner: "moi", text: "Relevé reçu" } },
      { id: "etrange", when: "len(fields.subject) > 3", tool: "create_task", args: { title: "Autre" } },
    ],
  }
  const closedDetails = (el: HTMLElement) => { const d = el.closest("details"); return d !== null && !d.open }

  it("reads each step with its own condition, flags what it can't read, and keeps raw text and ids behind Détails", async () => {
    serve(newServer((c) => (c.path === "/api/state" ? { status: 200, body: { ...NEW_STATE, workflows: [BANK] } } : undefined)))
    await open("workflows")
    const card = screen.getByRole("article", { name: "Relevés bancaires" })
    expect(within(card).getByText("si l’objet contient « Relevé de compte disponible »")).toBeTruthy()
    expect(within(card).getByText("dans tous les cas")).toBeTruthy()
    expect(within(card).getByText("créer la tâche « Vérifier le relevé »")).toBeTruthy()
    expect(within(card).getByText("notifier « moi » : « Relevé reçu »")).toBeTruthy()
    expect(within(card).getByText("Condition à vérifier")).toBeTruthy()
    // The exact expressions and the step and workflow ids exist, but only inside closed disclosures.
    for (const raw of [/^'Relevé de compte disponible' in fields\.subject$/, /^len\(fields\.subject\) > 3$/]) {
      const found = within(card).getAllByText(raw)
      expect(found.length).toBeGreaterThan(0)
      expect(found.every(closedDetails)).toBe(true)
    }
    for (const id of ["verifier", "releves"]) {
      for (const el of within(card).queryAllByText(id)) expect(closedDetails(el)).toBe(true)
    }
  })

  it("hides the task id and the per-card 'simulée', keeping the id as a tooltip", async () => {
    serve(newServer())
    await open("taches")
    const card = screen.getByRole("article", { name: "Payer Acme" })
    expect(within(card).queryByText(/simulée/)).toBeNull()
    expect(within(card).queryByText(/task-1/)).toBeNull()
    expect(within(card).getByRole("heading", { name: "Payer Acme" }).getAttribute("title")).toBe("Identifiant technique : task-1")
  })
})

describe("busy and 409 answers", () => {
  const readButton = () => screen.getByRole("button", { name: /Lire les mails des 7 derniers jours|Lecture en cours/ }) as HTMLButtonElement
  const PROPOSAL = { explanation: "Je propose ceci.", errors: [], proposal_id: 7,
    workflow: { id: "releves", name: "Relevés bancaires", kind: "mail", schema: null, steps: [{ id: "v", when: "fields.amount > 100", tool: "create_task", args: { title: "T" } }] } }

  it("ignores a busy field in the state: its shape is not settled, so it never disables a control", async () => {
    for (const busy of [{ read_mail: true }, true, "yes", [true], { read_mail: "true" }, null]) {
      serve(newServer((c) => (c.path === "/api/state" ? { status: 200, body: { ...NEW_STATE, busy } } : undefined)))
      await open("aujourdhui")
      expect(readButton().disabled).toBe(false)
      expect((screen.getByRole("button", { name: /Envoyer et résumer/ }) as HTMLButtonElement).disabled).toBe(false)
      cleanup()
    }
  })

  it("shows the local spinner and disables the read while its own request runs", async () => {
    let release: (r: Reply) => void = () => {}
    serve((c) => (c.method === "POST" && c.path === "/api/read-mail" ? undefined : newServer()(c)))
    // Hold the read open until the test lets it finish.
    const base = (globalThis.fetch as unknown as (i: RequestInfo, n?: RequestInit) => Promise<Response>)
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).endsWith("/api/read-mail")) return new Promise<Response>((res) => { release = (r) => res(new Response(JSON.stringify(r.body), { status: r.status })) })
      return base(input as RequestInfo, init)
    }))
    await open("aujourdhui")
    fireEvent.click(readButton())
    await settle()
    expect(readButton().disabled).toBe(true)
    expect(readButton().textContent).toContain("Lecture en cours")
    expect(readButton().querySelector("svg.animate-spin")).toBeTruthy()
    await act(async () => { release({ status: 200, body: NEW_STATE }) })
    await settle()
    expect(readButton().disabled).toBe(false)
  })

  it("shows a 409 on a mail read with its French message, never as done", async () => {
    const msg = "Une lecture des mails est déjà en cours ; attendez qu'elle se termine."
    serve(newServer((c) => (c.method === "POST" && c.path === "/api/read-mail" ? { status: 409, body: { error: msg } } : undefined)))
    await open("aujourdhui")
    fireEvent.click(readButton())
    await settle(); await settle()
    expect(screen.getByText(`Lecture impossible : ${msg} (HTTP 409)`)).toBeTruthy()
    expect(screen.queryByText(/Lecture terminée/)).toBeNull()
    expect(readButton().disabled).toBe(false)
  })

  it("shows a 409 on a question and on a digest with their French messages", async () => {
    serve(newServer((c) => (c.method === "POST" && c.path === "/api/ask" ? { status: 409, body: { error: "Une question est déjà en cours ; attendez sa réponse." } }
      : c.method === "POST" && c.path === "/api/digest" ? { status: 409, body: { error: "Un résumé est déjà en cours de rédaction." } } : undefined)))
    await open("aujourdhui")
    const box = screen.getByRole("region", { name: "Question sur mes mails" })
    fireEvent.change(within(box).getByLabelText(/Votre question/), { target: { value: "Q" } })
    fireEvent.click(within(box).getByRole("button", { name: "Demander" }))
    fireEvent.click(screen.getByRole("button", { name: /Envoyer et résumer/ }))
    await settle(); await settle()
    expect(within(box).getByText(/Une question est déjà en cours ; attendez sa réponse\. \(HTTP 409\)/)).toBeTruthy()
    expect(screen.getByText(/Pas de résumé : Un résumé est déjà en cours de rédaction\. \(HTTP 409\)/)).toBeTruthy()
  })

  it("shows a superseded proposal's 409 in the conversation", async () => {
    serve(newServer((c) => (c.method === "POST" && c.path === "/api/propose" ? { status: 409, body: { error: "Cette proposition a été remplacée par une demande plus récente." } } : undefined)))
    await open("conversation")
    fireEvent.change(screen.getByLabelText(/Votre demande/), { target: { value: "Relevés" } })
    fireEvent.click(screen.getByRole("button", { name: "Envoyer la demande" }))
    await settle()
    expect(screen.getByText(/Échec de la demande : Cette proposition a été remplacée par une demande plus récente\. \(HTTP 409\)/)).toBeTruthy()
  })

  it("shows a stale proposal's 409 on its card, with the condition read in French and no number", async () => {
    serve(newServer((c) => (c.method === "POST" && c.path === "/api/propose" ? { status: 200, body: PROPOSAL }
      : c.method === "POST" && c.path === "/api/approve" ? { status: 409, body: { error: "Cette proposition n'est plus disponible." } } : undefined)))
    await open("conversation")
    fireEvent.change(screen.getByLabelText(/Votre demande/), { target: { value: "Relevés" } })
    fireEvent.click(screen.getByRole("button", { name: "Envoyer la demande" }))
    await settle()
    expect(screen.getByText("si le montant est supérieur à 100")).toBeTruthy()
    expect(screen.queryByText(/#7/)).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Approuver : Relevés bancaires" }))
    await settle()
    expect(screen.getByText("Le serveur ne connaît plus cette proposition : Cette proposition n'est plus disponible. (HTTP 409)")).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Approuver/ })).toBeNull()
  })

  it("shows a disabled workflow's 409 on its card when replayed", async () => {
    serve(newServer((c) => (c.method === "POST" && c.path === "/api/replay" ? { status: 409, body: { error: "Ce workflow est désactivé ; activez-le pour l'exécuter." } } : undefined)))
    await open("workflows")
    const inv = screen.getByRole("article", { name: "Factures" })
    fireEvent.click(within(inv).getByRole("button", { name: /Rejouer sur les mails déjà lus/ }))
    await settle()
    expect(within(screen.getByRole("article", { name: "Factures" })).getByText(/Rejeu impossible : Ce workflow est désactivé ; activez-le pour l'exécuter\. \(HTTP 409\)/)).toBeTruthy()
  })
})
