// @vitest-environment jsdom
import { createPortal } from "react-dom"
import { useLayoutEffect, useMemo, useRef, useState } from "react"
import { act, cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { ChatLabelsContext, NAV_LABELS, Transcript, emptyView, reduce, type Envelope, type SessionView } from "@withnav/chat"
import { Drawings, placed } from "./drawn"
import { DEFINITION_SAVED, PROPOSAL_ANSWERED, Proposal } from "./proposal"

// jsdom has no top layer and no layout.
configure({ defaultHidden: true })

const VIEW = {
  id: "proposal-1", kind: "persona", target: "budget", state: "open", summary: "Modifier le persona « budget »", persona: "bosco", conversation: "c1",
  lines: [{ label: "Description", value: "Household budget" }], text: { title: "Nouveau rôle", markdown: "Tenez le budget." },
  warnings: [] as string[], choices: [{ id: "accept", label: "Enregistrer" }], link: "#personas/budget", edit: null as unknown, blocked: null as string | null, shown: "v1",
}
let view: typeof VIEW
let answer: { status: number; body?: unknown }
let posted: unknown[]
beforeEach(() => {
  view = VIEW
  answer = { status: 204 }
  posted = []
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} })
  vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
    if (path === "/api/v1/proposals/proposal-1/answer") {
      const sent = JSON.parse(String(init.body)) as { choice: string }
      posted.push(sent)
      if (answer.status === 204) view = { ...view, state: sent.choice === "refuse" ? "refused" : "accepted" }
      return new Response(answer.status === 204 ? null : JSON.stringify(answer.body), { status: answer.status, headers: { "content-type": answer.status < 400 ? "application/json" : "application/problem+json" } })
    }
    if (path === "/api/v1/proposals/proposal-1") return new Response(JSON.stringify(view), { status: 200 })
    const body = answers(path.split("?")[0])
    if (typeof body === "string") return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } })
    return new Response(JSON.stringify(body ?? {}), { status: body ? 200 : 404 })
  })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); location.hash = "" })

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-11T08:00:00Z", payload })}\n\n`
/** The rest of the host, for the whole app: one proposal waiting, made in Bosco's conversation. */
function answers(path: string): unknown {
  const open = view.state === "open" ? [view] : []
  return ({
    "/api/v1/session": { via: "cookie" },
    "/api/v1/tasks": { items: [], watermark: 0 },
    "/api/v1/questions": { items: [] },
    "/api/v1/reminders": { reminders: [] },
    "/api/v1/reminder-firings": { notices: [] },
    "/api/v1/proposals": { proposals: open },
    "/api/v1/personas": { personas: [{ id: "bosco" }, { id: "budget" }] },
    "/api/v1/personas/bosco/conversations": { sessions: [{ id: "c1", title: "Personas", live: false }] },
    "/api/v1/personas/bosco/conversations/c1": { session_id: "c1", actor_state: "stopped", agent: "bosco", model: "mock/a", current_seq: 4, read_only: false },
    "/api/v1/personas/bosco/conversations/c1/events": frame(0, "session.start", { agent: "bosco", model: "mock/a" })
      + frame(1, "turn.start", { turn_id: "t" })
      + frame(2, "tool.pre_call", { turn_id: "t", tool_call_id: "p", name: "persona_propose", args: {} })
      + frame(3, "tool.post_call", { turn_id: "t", tool_call_id: "p", name: "persona_propose", status: "ok", output: "{}", metadata: { proposal: "proposal-1" } })
      + frame(4, "turn.end", { turn_id: "t", outcome: "done" }),
  } as Record<string, unknown>)[path]
}

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0)) })
async function app(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}

const proposal = () => screen.findByRole("article", { name: VIEW.summary })

describe("a proposal", () => {
  it("shows what is proposed and accepts the version shown, once", async () => {
    const saved: unknown[] = [], answered = vi.fn()
    const listen = (e: Event) => saved.push((e as CustomEvent).detail)
    window.addEventListener(DEFINITION_SAVED, listen)
    const onAnswered = vi.fn()
    window.addEventListener(PROPOSAL_ANSWERED, answered)
    render(<Proposal id="proposal-1" away onAnswered={onAnswered} />)
    const shown = within(await proposal())
    expect(shown.getByText("Household budget")).toBeTruthy()
    expect(shown.getByText("Tenez le budget.")).toBeTruthy()
    expect(shown.getByRole("link", { name: /Sa conversation/ }).getAttribute("href")).toBe("#conversation/bosco/c1")
    expect(posted).toEqual([])
    fireEvent.click(shown.getByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(shown.getByRole("status").textContent).toBe("Acceptée."))
    expect(posted).toEqual([{ shown: "v1", choice: "accept" }])
    expect(shown.queryByRole("button")).toBeNull()
    expect(shown.getByRole("link", { name: /Ouvrir/ }).getAttribute("href")).toBe("#personas/budget")
    expect(saved).toEqual(["budget"])
    expect(answered).toHaveBeenCalledOnce()
    expect(onAnswered).toHaveBeenCalledWith({ text: "Modifier le persona « budget » : acceptée.", bad: false })
    window.removeEventListener(DEFINITION_SAVED, listen)
    window.removeEventListener(PROPOSAL_ANSWERED, answered)
  })

  const workflow = (more: object = {}) => ({
    ...VIEW, kind: "workflow", target: "matin", summary: VIEW.summary, lines: [], text: null as never, link: "#workflows/matin", choices: [{ id: "accept", label: "Activer" }],
    definition: {
      target_kind: "workflow", target_id: "matin", version: 1, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Chaque matin.",
      definition: JSON.stringify({ lang: 1, kind: "workflow", id: "matin", persona: "budget", mode: "parallel", sensitivity: "private",
        subscribe: [{ event: "clock.cron@1", expression: "0 9 * * *", timezone: "Europe/Paris", catch_up: "once" }], limits: { allowance_s: 60 }, outputs: {}, steps: [] }),
      ...more,
    },
  })

  it("reads an open proposal again on each read of the page, so the try run since shows, and a settled one no more", async () => {
    view = workflow()
    const { rerender } = render(<Proposal id="proposal-1" pending="1" />)
    await screen.findByRole("button", { name: "Activer matin version 1" })
    expect(screen.queryByRole("region", { name: "Cas de test" })).toBeNull()
    view = workflow({ test_report: { workflow: "matin", proposed_hash: "b".repeat(64), ran_at: "2026-12-12T19:01:00Z", passed: 1, failed: 0, partial: 0, cases: [] } })
    rerender(<Proposal id="proposal-1" pending="2" />)
    await screen.findByRole("region", { name: "Cas de test" })
    view = { ...workflow(), state: "withdrawn" }
    rerender(<Proposal id="proposal-1" pending="3" />)
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Retirée."))
    view = workflow()
    rerender(<Proposal id="proposal-1" pending="4" />)
    await settle()
    expect(screen.getByRole("status").textContent).toBe("Retirée.")
  })

  it("says when an accepted workflow will run, and links it", async () => {
    view = workflow()
    render(<Proposal id="proposal-1" />)
    fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 1" }))
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("« matin » version 1 est activé : il tournera à chaque occurrence de « 0 9 * * * » (Europe/Paris)."))
    expect(screen.getByRole("link", { name: /Ouvrir/ }).getAttribute("href")).toBe("#workflows/matin")
  })

  it("is refused without a write elsewhere", async () => {
    render(<Proposal id="proposal-1" />)
    fireEvent.click(await screen.findByRole("button", { name: "Écarter" }))
    await waitFor(() => expect(within(screen.getByRole("article")).getByRole("status").textContent).toBe("Écartée : rien n’a été écrit."))
    expect(posted).toEqual([{ shown: "v1", choice: "refuse" }])
  })

  it("says why it can no longer be accepted", async () => {
    view = { ...VIEW, blocked: "Ce persona a changé depuis cette proposition." }
    render(<Proposal id="proposal-1" />)
    const shown = within(await proposal())
    expect(shown.getByRole("alert").textContent).toBe("Ne peut plus être acceptée : Ce persona a changé depuis cette proposition.")
    expect((shown.getByRole("button", { name: "Enregistrer" }) as HTMLButtonElement).disabled).toBe(true)
    expect((shown.getByRole("button", { name: "Écarter" }) as HTMLButtonElement).disabled).toBe(false)
  })

  it.each([
    [{ status: 409, body: { code: "proposal_changed", errors: [] } }, /a changé depuis son affichage/],
    [{ status: 422, body: { code: "proposal_invalid", errors: [{ code: "proposal_invalid", path: "", message: "the disk is full" }] } }, /^Refusé\s: the disk is full$/],
    [{ status: 502 }, /c’est peut-être déjà fait.*Voici son état\.$/],
    [{ status: 500, body: { code: "internal", errors: [] } }, /^Réponse non confirmée \(internal\)/],
  ])("reads what Bosco says after %o, and sends the answer once", async (refusal, text) => {
    answer = refusal
    render(<Proposal id="proposal-1" />)
    fireEvent.click(await screen.findByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(screen.getByRole("status").textContent).toMatch(text))
    expect(posted).toHaveLength(1)
    expect(screen.getByRole("button", { name: "Enregistrer" })).toBeTruthy()
  })
})

describe("a proposed scheduled task", () => {
  const TASK = { ...VIEW, kind: "scheduled_task", summary: "Tâche programmée « Prix »", choices: [{ id: "accept", label: "Programmer" }], link: "#taches",
    warnings: ["Il peut consommer des jetons."], edit: { persona: "budget", goal: "Relève les prix", title: "Prix", every_minutes: 60 },
    blocked: "at: in the past" }

  it("is corrected in the owner's own form, and the correction is what he accepts", async () => {
    view = TASK
    render(<Proposal id="proposal-1" />)
    const shown = within(await screen.findByRole("article", { name: TASK.summary }))
    expect(shown.getByText("Il peut consommer des jetons.")).toBeTruthy()
    // Blocked as it is: only a correction can be accepted.
    expect((shown.getByRole("button", { name: "Programmer" }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(shown.getByRole("button", { name: "Corriger" }))
    expect((shown.getByLabelText("But") as HTMLTextAreaElement).value).toBe("Relève les prix")
    expect((shown.getByLabelText("Durée") as HTMLInputElement).value).toBe("1")
    fireEvent.change(shown.getByLabelText("Durée"), { target: { value: "2" } })
    fireEvent.click(shown.getByRole("button", { name: "Programmer" }))
    await waitFor(() => expect(shown.getByRole("status").textContent).toBe("Acceptée."))
    expect(posted).toEqual([{ shown: "v1", choice: "accept", edited: { persona: "budget", goal: "Relève les prix", title: "Prix", every_minutes: 120 } }])
  })
})

describe("a proposed outside agent", () => {
  const AGENT = { ...VIEW, kind: "outside_agent", summary: "Agent extérieur « nav »", choices: [{ id: "replace", label: "Remplacer l’agent déclaré" }], link: "#administration/acp",
    edit: { id: "nav", name: "nav", command: ["nav", "acp"], folder: "/srv", env: {}, mode: "bypass" } }

  it("says what such an agent can do, and is corrected in Administration's own form", async () => {
    view = AGENT
    answer = { status: 422, body: { code: "proposal_invalid", errors: [{ code: "proposal_invalid", path: "", message: "folder_missing" }] } }
    render(<Proposal id="proposal-1" />)
    const shown = within(await screen.findByRole("article", { name: AGENT.summary }))
    expect(shown.getByText(/suit ses propres règles/)).toBeTruthy()
    fireEvent.click(shown.getByRole("button", { name: "Corriger" }))
    expect(shown.getByRole("button", { name: "Essayer" })).toBeTruthy()
    fireEvent.change(shown.getByLabelText("Nom"), { target: { value: "Nav" } })
    fireEvent.click(shown.getByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(shown.getByText(/Ce dossier n’existe pas/)).toBeTruthy())
    expect(posted).toEqual([{ shown: "v1", choice: "replace", edited: { ...AGENT.edit, name: "Nav" } }])
  })
})

describe("a proposed MCP server", () => {
  const tool = (name: string) => ({ name, description: `does ${name}`, read_only: name === "browse" })
  const SERVER = { ...VIEW, kind: "mcp_server", target: "camofox", summary: "Serveur MCP « camofox »", link: "#administration/mcp",
    edit: { url: "https://camofox.example/mcp", headers: {} as Record<string, string>, token_header: "Authorization", persona: "bosco", tools: ["browse"] } }
  const HELD = { Authorization: "Bearer {secret:mcp_camofox}" }
  let sent: { path: string; body: unknown }[]
  let tested: unknown
  beforeEach(() => {
    sent = []
    tested = { ok: true, tools: [tool("browse"), tool("click")] }
    view = SERVER
    const page = globalThis.fetch
    vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
      if (path !== "/api/v1/proposals/proposal-1/secret" && path !== "/api/v1/admin/mcp-test") return page(path, init)
      sent.push({ path, body: JSON.parse(String(init.body)) })
      if (path.endsWith("/secret")) view = { ...SERVER, shown: "v2", edit: { ...SERVER.edit, headers: HELD } }
      return path.endsWith("/secret") ? new Response(null, { status: 204 }) : new Response(JSON.stringify(tested), { status: 200 })
    })
  })
  const button = (shown: ReturnType<typeof within>, name: string) => shown.getByRole("button", { name }) as HTMLButtonElement

  it("takes the token to the vault, tries the server by its name and accepts what is ticked", async () => {
    render(<Proposal id="proposal-1" />)
    const shown = within(await screen.findByRole("article", { name: SERVER.summary }))
    expect(button(shown, "Tester").disabled).toBe(true)
    expect(button(shown, "Enregistrer").disabled).toBe(true)
    expect(shown.queryByRole("button", { name: "Corriger" })).toBeNull()
    const field = shown.getByLabelText("Jeton (en-tête Authorization)") as HTMLInputElement
    fireEvent.change(field, { target: { value: "typed-token" } })
    fireEvent.click(button(shown, "Enregistrer dans le coffre"))
    await waitFor(() => expect(button(shown, "Tester").disabled).toBe(false))
    expect((shown.getByLabelText("Remplacer le jeton enregistré (en-tête Authorization)") as HTMLInputElement).value).toBe("")
    fireEvent.click(button(shown, "Tester"))
    await waitFor(() => expect((shown.getByRole("checkbox", { name: /browse/ }) as HTMLInputElement).checked).toBe(true))
    expect((shown.getByRole("checkbox", { name: /click/ }) as HTMLInputElement).checked).toBe(false)
    fireEvent.click(shown.getByRole("checkbox", { name: /click/ }))
    fireEvent.click(button(shown, "Enregistrer"))
    await waitFor(() => expect(shown.getByRole("status").textContent).toBe("Acceptée."))
    expect(sent).toEqual([
      { path: "/api/v1/proposals/proposal-1/secret", body: { value: "typed-token" } },
      { path: "/api/v1/admin/mcp-test", body: { url: SERVER.edit.url, headers: HELD } },
    ])
    expect(posted).toEqual([{ shown: "v2", choice: "accept", edited: { persona: "bosco", tools: ["browse", "click"] } }])
  })

  it("says a token whose reply is lost may be stored, reads the proposal again, and a lost try only that no answer came", async () => {
    const page = globalThis.fetch
    vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
      if (path.endsWith("/secret")) { view = { ...SERVER, shown: "v2", edit: { ...SERVER.edit, headers: HELD } }; throw new TypeError("network") }
      if (path.endsWith("/mcp-test")) throw new TypeError("network")
      return page(path, init)
    })
    render(<Proposal id="proposal-1" />)
    const shown = within(await screen.findByRole("article", { name: SERVER.summary }))
    fireEvent.change(shown.getByLabelText("Jeton (en-tête Authorization)"), { target: { value: "typed-token" } })
    fireEvent.click(button(shown, "Enregistrer dans le coffre"))
    await waitFor(() => expect(shown.getByText(/c’est peut-être déjà fait/)).toBeTruthy())
    await waitFor(() => expect(shown.getByLabelText("Remplacer le jeton enregistré (en-tête Authorization)")).toBeTruthy())
    fireEvent.click(button(shown, "Tester"))
    await waitFor(() => expect(shown.getByText("Pas de réponse de Bosco : réessayez.")).toBeTruthy())
    expect(shown.queryByText(/Refusé/)).toBeNull()
  })

  it("says why the server cannot be reached, and cannot be accepted untried", async () => {
    view = { ...SERVER, edit: { ...SERVER.edit, headers: HELD } }
    tested = { ok: false, problem: "token_refused" }
    render(<Proposal id="proposal-1" />)
    const shown = within(await screen.findByRole("article", { name: SERVER.summary }))
    fireEvent.click(button(shown, "Tester"))
    await waitFor(() => expect(shown.getByText(/Jeton refusé par le serveur/)).toBeTruthy())
    expect(button(shown, "Enregistrer").disabled).toBe(true)
  })
})

describe("a secret a persona asks for", () => {
  function asking(...more: [string, object][]): SessionView {
    let seq = 0
    const event = (kind: string, payload: object) => ({ kind, seq: ++seq, payload, schema_version: 1, event_id: `e${seq}`, session_id: "c1", actor_id: "agent:main", occurred_at: "2026-12-23T10:00:00Z" }) as unknown as Envelope
    return [event("message.received", { source: "user:http", content: "la météo", message_id: "m" }), event("turn.start", { turn_id: "t" }),
      event("agent.yield", { turn_id: "t", question_call_id: "s1", kind: "secret", question: "secret", details: { name: "WEATHER_KEY", label: "Clé météo", reason: "lire les prévisions" } }),
      ...more.map(([kind, payload]) => event(kind, payload))].reduce(reduce, emptyView())
  }
  let sent: unknown[]
  let status: number
  beforeEach(() => {
    sent = []
    status = 200
    const page = globalThis.fetch
    vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
      if (path === "/api/v1/admin/secrets") return new Response(JSON.stringify({ items: [{ name: "weather_key" }] }), { status: 200 })
      if (path !== "/api/v1/personas/bosco/conversations/c1/questions/s1") return page(path, init)
      sent.push(JSON.parse(String(init.body)))
      return new Response(JSON.stringify(status === 200 ? { accepted: true } : { code: "secret_not_saved" }), { status })
    })
  })

  it("stands in the thread with its own field, which sends the value to the vault", async () => {
    render(<Thread view={asking()} />)
    const shown = within(await screen.findByRole("article", { name: "Secret demandé : Clé météo" }))
    const shadow = screen.getByTestId("host").shadowRoot!
    await waitFor(() => expect(shadow.querySelector("slot")?.name).toBe("drawn-s1"))
    expect(shadow.querySelector(".secret-proposal")).toBeNull()
    await waitFor(() => expect(shown.getByText(/existe déjà/)).toBeTruthy())
    const field = shown.getByLabelText("Valeur du secret « weather_key »") as HTMLInputElement
    expect(field.type).toBe("password")
    status = 409
    fireEvent.change(field, { target: { value: "typed-value" } })
    fireEvent.click(shown.getByRole("button", { name: "Enregistrer dans le coffre" }))
    await waitFor(() => expect(shown.getByText(/le coffre est ouvert/)).toBeTruthy())
    expect(field.value).toBe("typed-value")
    status = 200
    fireEvent.click(shown.getByRole("button", { name: "Enregistrer dans le coffre" }))
    await waitFor(() => expect(field.value).toBe(""))
    fireEvent.click(shown.getByRole("button", { name: "Ignorer" }))
    await waitFor(() => expect(sent).toEqual([{ kind: "secret", value: "typed-value" }, { kind: "secret", value: "typed-value" }, { kind: "ignore" }]))
  })

  it("says what became of it, with no field left", async () => {
    const stored = asking(["message.received", { source: "user:http", content: "stored", message_id: "n", secret: { request_id: "s1", name: "WEATHER_KEY", outcome: "stored" } }])
    render(<Thread view={stored} />)
    const shown = within(await screen.findByRole("article", { name: "Secret demandé : Clé météo" }))
    expect(shown.getByRole("status").textContent?.replace(/\u00a0/g, " ")).toBe("Enregistré sous « weather_key ».")
    expect(shown.queryByRole("button")).toBeNull()
    expect(shown.queryByLabelText(/Valeur du secret/)).toBeNull()
  })
})

function conversation(metadata: object, status = "ok"): SessionView {
  let seq = 0
  const event = (kind: string, payload: object) => ({ kind, seq: ++seq, payload, schema_version: 1, event_id: `e${seq}`, session_id: "c1", actor_id: "agent:main", occurred_at: "2026-12-23T10:00:00Z" }) as unknown as Envelope
  return [event("message.received", { source: "user:http", content: "un budget", message_id: "m" }), event("turn.start", { turn_id: "t" }),
    event("tool.pre_call", { tool_call_id: "p", name: "persona_propose", args: { persona: "budget" }, turn_id: "t" }),
    event("tool.post_call", { tool_call_id: "p", status, output: "{}", metadata, turn_id: "t" })].reduce(reduce, emptyView())
}

function Thread({ view }: { view: SessionView }) {
  const host = useRef<HTMLDivElement>(null)
  const [root, setRoot] = useState<ShadowRoot | null>(null)
  useLayoutEffect(() => setRoot(host.current!.shadowRoot ?? host.current!.attachShadow({ mode: "open" })), [])
  const shown = useMemo(() => placed(view), [view])
  return (
    <div ref={host} data-testid="host">
      <Drawings view={view} host={host} persona="bosco" conversation="c1" />
      {root && createPortal(<ChatLabelsContext.Provider value={NAV_LABELS}><Transcript view={shown} onAnswer={async () => {}} /></ChatLabelsContext.Provider>, root)}
    </div>
  )
}

describe("a proposal in its conversation", () => {
  it("stands in the place of the call that prepared it", async () => {
    render(<Thread view={conversation({ proposal: "proposal-1" })} />)
    const article = await proposal()
    const slot = screen.getByTestId("host").shadowRoot!.querySelector("slot")!
    expect(slot.name).toBe(article.closest("[slot]")!.getAttribute("slot"))
  })

  it("is not shown for a call that was refused", () => {
    render(<Thread view={conversation({ proposal: "proposal-1" }, "error")} />)
    expect(screen.getByTestId("host").shadowRoot!.querySelector("slot")).toBeNull()
  })
})

describe("a proposal waiting", () => {
  it("is counted and answered in Aujourd'hui, which says what became of it", async () => {
    await app("aujourdhui")
    expect(await screen.findByRole("heading", { name: "1 chose vous attend." })).toBeTruthy()
    fireEvent.click(within(await proposal()).getByRole("button", { name: "Enregistrer" }))
    expect(await screen.findByRole("heading", { name: "Rien ne vous attend." })).toBeTruthy()
    expect(screen.queryByRole("article", { name: VIEW.summary })).toBeNull()
    expect(screen.getByText("Modifier le persona « budget » : acceptée.")).toBeTruthy()
  })

  it("loses its buttons in its conversation once corrected or answered elsewhere", async () => {
    await app("conversation/bosco/c1")
    const shown = within(await proposal())
    expect(shown.getByRole("button", { name: "Enregistrer" })).toBeTruthy()
    view = { ...view, state: "replaced" }
    // Any new read of the waiting list; here the one the page makes after an answer.
    await act(async () => { window.dispatchEvent(new Event(PROPOSAL_ANSWERED)) })
    await waitFor(() => expect(shown.getByRole("status").textContent).toBe("Remplacée par une proposition plus récente."))
    expect(shown.queryByRole("button")).toBeNull()
  })

  it("is counted in its conversation until it is answered there", async () => {
    await app("conversation/bosco/c1")
    const context = () => screen.getByRole("complementary", { name: "Contexte de la conversation" })
    await waitFor(() => expect(context().querySelector('[data-proposal-waiting="proposal-1"]')).toBeTruthy())
    fireEvent.click(within(await proposal()).getByRole("button", { name: "Écarter" }))
    await waitFor(() => expect(context().querySelector("[data-proposal-waiting]")).toBeNull())
    expect(within(await proposal()).getByRole("status").textContent).toBe("Écartée : rien n’a été écrit.")
  })
})
