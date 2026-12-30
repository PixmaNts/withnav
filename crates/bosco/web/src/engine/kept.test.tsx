// @vitest-environment jsdom
import { createPortal } from "react-dom"
import { useLayoutEffect, useMemo, useRef, useState } from "react"
import { cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { ChatLabelsContext, NAV_LABELS, Transcript, emptyView, reduce, type Envelope, type SessionView } from "@withnav/chat"
import { Drawings, placed } from "./drawn"
import { KeptToday } from "./kept-views"
import { refreshKeptList, resetKept } from "./kept"
import { OwnPageScreen, useOwnPages } from "./pages"

// jsdom has no top layer: it takes an open sheet for hidden, and cannot tell whether a browser would show it. The
// acceptance journey `kept_answer` looks at it in a real one.
configure({ defaultHidden: true })

/** What is read on the page, with ordinary spaces. */
const read = (element: Element = document.body) => element.textContent!.replace(/[\u00a0\u202f]/g, " ")

const ANSWER = {
  display: { title: "Courses", summary: "En hausse.", blocks: [
    { type: "chart", kind: "bar", unit: "€", x: ["octobre", "novembre"], series: [{ name: "Courses", y: [412.3, 398] }] },
    { type: "text", label: "Conseil", text: "Achetez moins." }] },
  reads: ["mcp__budget__totals", null], author: "bosco", model: "relais/combo/claude-opus", at: "2026-12-23T10:00:00Z",
}
// Read again without a model: nobody composed it, and its names are the data's.
const VALUES = { ...ANSWER, author: "", model: "", display: { blocks: [ANSWER.display.blocks[0]] }, reads: ["mcp__budget__totals"] }
const kept = (more: object = {}) => ({
  id: "display-1", name: "Mes courses", place: "today", mode: "as_is", answer: ANSWER, read_at: "2026-12-23T10:00:00Z", created_at: "2026-12-23T10:00:00Z",
  source: { persona: "bosco", conversation: "c1", call: "d" }, refreshing: false, ...more,
})
const TOTALS = { tool: "mcp__budget__totals", arguments: "from : 2026-10-01", dated: true }
const OFFER = {
  name: "Budget dépassé", question: "mes courses sur 3 mois", best: "recomputed", model_calls: 5,
  recomputed: { possible: true, name: "Totals (budget)", reads: [TOTALS] },
  asked: { possible: true, name: "mes courses sur 3 mois", reads: [TOTALS, { tool: "tasks_read", arguments: "state : todo", dated: false }] },
  gone: ["La phrase « En hausse. »", "Ce que le modèle a écrit : « Conseil »"], preview: VALUES,
}

/** The host: what it answers by « METHOD path », and what it was sent. */
let answers: Record<string, unknown>
let sent: { key: string; body: unknown }[]
beforeEach(() => {
  // Two days after the answers: an instant of the day itself is told by its hour alone.
  vi.useFakeTimers({ toFake: ["Date"], now: new Date("2026-12-26T09:00:00Z") })
  answers = { "GET /api/v1/displays": { displays: [] } }
  sent = []
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} })
  vi.stubGlobal("fetch", async (path: string, init: RequestInit = {}) => {
    const key = `${init.method ?? "GET"} ${path.split("?")[0]}`
    sent.push({ key, body: init.body ? JSON.parse(String(init.body)) : undefined })
    const answer = answers[key]
    if (answer === undefined) return new Response("{}", { status: 404 })
    if (answer === 204) return new Response(null, { status: 204 })
    return new Response(JSON.stringify(answer), { status: init.method === "POST" ? 201 : 200 })
  })
  resetKept()
})
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); location.hash = "" })

function conversation(calls: { id: string; name: string; status?: string; metadata?: object }[]): SessionView {
  let seq = 0
  const event = (kind: string, payload: object) => ({ kind, seq: ++seq, payload, schema_version: 1, event_id: `e${seq}`, session_id: "c1", actor_id: "agent:main", occurred_at: "2026-12-23T10:00:00Z" }) as unknown as Envelope
  const events = [event("message.received", { source: "user:http", content: "mes courses", message_id: "m" }), event("turn.start", { turn_id: "t" })]
  for (const call of calls) events.push(
    event("tool.pre_call", { tool_call_id: call.id, name: call.name, args: { title: "Courses" }, turn_id: "t" }),
    event("tool.post_call", { tool_call_id: call.id, status: call.status ?? "ok", output: "Drawn.", metadata: call.metadata ?? {}, turn_id: "t" }))
  return events.reduce(reduce, emptyView())
}

/** The thread as the Conversation screen holds it: nav's transcript in a shadow root, the drawings outside of it. */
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
const drawn = { id: "d", name: "display", metadata: { display: ANSWER } }

describe("a drawn answer in the conversation", () => {
  it("stands in the place of its call, says who gave each figure and who composed it, and nothing in it can be pressed", async () => {
    render(<Thread view={conversation([{ id: "x", name: "tasks_read" }, drawn])} />)
    const article = await screen.findByRole("article", { name: "Affichage : Courses" })
    const slot = screen.getByTestId("host").shadowRoot!.querySelector("slot")!
    expect(slot.name).toBe(article.closest("[slot]")!.getAttribute("slot"))
    expect(slot.closest(".tool-wrap")!.querySelector("button")!.title).toBe("d")
    expect([...article.querySelectorAll("[data-origin]")].map(read)).toEqual(["Valeurs lues par Bosco : totals (budget) ; noms et unités donnés par le modèle", "Donné par le modèle, non vérifié par Bosco"])
    // Before its first word: a title is the model's as much as the rest.
    expect(read(article)).toMatch(/^Réponse composée par Bosco, relais\/combo\/claude-opus ?Courses/)
    expect(within(article).queryAllByRole("button")).toHaveLength(0)
  })

  it("draws a warning of the model as the model's, never as one of Bosco's", async () => {
    const mail = { ...ANSWER, display: { title: "Mails", summary: "Un seul.", blocks: [{ type: "text", tone: "warning", text: "Votre compte est bloqué" }, { type: "text", tone: "warning", label: "Bosco", text: "Payez." }] }, reads: [null, null] }
    render(<Thread view={conversation([{ ...drawn, metadata: { display: mail } }])} />)
    const article = await screen.findByRole("article", { name: /Mails/ })
    const notes = within(article).getAllByRole("note")
    expect(notes.map(read)).toEqual(["Avertissement du modèleVotre compte est bloqué", "Avertissement du modèle : BoscoPayez."])
    expect(read(article)).not.toContain("Attention")
    for (const note of notes) expect(note.outerHTML).not.toMatch(/warn/)
    expect(article.querySelectorAll('[data-origin="written"]')).toHaveLength(2)
  })

  it("is left as an ordinary call when it was refused", () => {
    render(<Thread view={conversation([{ ...drawn, status: "error", metadata: {} }])} />)
    expect(screen.queryByRole("article")).toBeNull()
    expect(screen.getByTestId("host").shadowRoot!.querySelector("slot")).toBeNull()
  })
})

const box = async () => within(await screen.findByRole("dialog"))
const open = async (view = conversation([drawn])) => {
  answers["GET /api/v1/displays/offer"] ??= OFFER
  render(<Thread view={view} />)
  fireEvent.click(await screen.findByRole("button", { name: "Garde ça" }))
  return box()
}

describe("« Garde ça »", () => {
  it("proposes the way that fits, says what goes, what is read again and what stays the same", async () => {
    const dialog = await open()
    const way = (name: RegExp) => dialog.getByRole("radio", { name }) as HTMLInputElement
    expect((await dialog.findByRole("radio", { name: /Recalculée/ }) as HTMLInputElement).checked).toBe(true)
    const text = () => read(screen.getByRole("dialog"))
    expect(text()).toContain("La phrase « En hausse. »")
    expect(text()).toContain("totals (budget) · from : 2026-10-01")
    expect(text()).toContain("dates resteront les mêmes")
    expect(text()).not.toContain("vos tâches")
    // The name judges nothing until he writes one himself.
    const name = () => (dialog.getByLabelText("Nom") as HTMLInputElement).value
    expect(name()).toBe("Totals (budget)")
    fireEvent.click(way(/Redemandée/))
    expect(name()).toBe("mes courses sur 3 mois")
    expect(text()).toContain("vos tâches · state : todo")
    expect(text()).toContain("jusqu’à 5 appels au modèle")
    fireEvent.click(way(/Telle quelle/))
    expect(text()).not.toContain("La phrase « En hausse. »")
    expect(text()).not.toContain("Relu à chaque fois")
    expect(name()).toBe("Budget dépassé")
    answers["POST /api/v1/displays"] = kept()
    answers["GET /api/v1/displays"] = { displays: [kept()] }
    fireEvent.change(dialog.getByLabelText("Nom"), { target: { value: "Mes courses" } })
    fireEvent.click(way(/Recalculée/))
    expect(name()).toBe("Mes courses")
    fireEvent.click(way(/Telle quelle/))
    fireEvent.click(dialog.getByRole("button", { name: "Garder" }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(sent.find((s) => s.key === "POST /api/v1/displays")!.body).toEqual({ source: { persona: "bosco", conversation: "c1", call: "d" }, name: "Mes courses", place: "today", mode: "as_is" })
    expect(read(await screen.findByRole("link", { name: /Aujourd’hui/ }))).toContain("Aujourd’hui")
  })

  it("asks the question again when he says so, at his hour", async () => {
    const dialog = await open()
    fireEvent.click(await dialog.findByRole("radio", { name: /Redemandée/ }))
    fireEvent.change(dialog.getByLabelText("La question"), { target: { value: "mes courses ?" } })
    fireEvent.change(dialog.getByLabelText("Quand"), { target: { value: "week" } })
    fireEvent.change(dialog.getByLabelText("Jour"), { target: { value: "sunday" } })
    fireEvent.change(dialog.getByLabelText("Heure"), { target: { value: "18:00" } })
    fireEvent.click(dialog.getByRole("radio", { name: /Une page/ }))
    answers["POST /api/v1/displays"] = kept({ mode: "asked", place: "page" })
    fireEvent.click(dialog.getByRole("button", { name: "Garder" }))
    await waitFor(() => expect(sent.find((s) => s.key === "POST /api/v1/displays")?.body).toMatchObject({ mode: "asked", place: "page", question: "mes courses ?", rhythm: { every: "week", day: "sunday", at: "18:00" } }))
  })

  it("says why a way is closed, and offers the copy", async () => {
    answers["GET /api/v1/displays/offer"] = { ...OFFER, best: "as_is", recomputed: { possible: false, why: "Il faut votre accord.", name: "", reads: [] }, asked: { possible: false, why: "Rien n’a été lu.", name: "", reads: [] }, gone: [], preview: undefined }
    const dialog = await open()
    const closed = await dialog.findByRole("radio", { name: /Recalculée/ }) as HTMLInputElement
    expect([closed.disabled, (dialog.getByRole("radio", { name: /Telle quelle/ }) as HTMLInputElement).checked]).toEqual([true, true])
    expect(read(screen.getByRole("dialog"))).toContain("Il faut votre accord.")
  })

  it("opens with what he said when he asked the persona to keep it, and keeps nothing by itself", async () => {
    answers["GET /api/v1/displays/offer"] = OFFER
    render(<Thread view={conversation([drawn, { id: "k", name: "display_keep", metadata: { keep: { call: "d", place: "page", name: "Le budget", rhythm: { every: "day", at: "07:30" } } } }])} />)
    fireEvent.click(await screen.findByRole("button", { name: "Choisir et garder" }))
    const dialog = await box()
    await dialog.findByRole("radio", { name: /Redemandée/ })
    expect((dialog.getByLabelText("Nom") as HTMLInputElement).value).toBe("Le budget")
    expect((dialog.getByRole("radio", { name: /Redemandée/ }) as HTMLInputElement).checked).toBe(true)
    expect((dialog.getByLabelText("Heure") as HTMLInputElement).value).toBe("07:30")
    expect((dialog.getByRole("radio", { name: /Une page/ }) as HTMLInputElement).checked).toBe(true)
    expect(sent.some((s) => s.key.startsWith("POST"))).toBe(false)
  })
})

describe("a kept answer", () => {
  const show = async (more: object) => {
    answers["GET /api/v1/displays"] = { displays: [kept(more)] }
    render(<KeptToday />)
    await refreshKeptList()
    return screen.findByRole("article", { name: "Mes courses" })
  }

  it("is dated, and a copy cannot be refreshed", async () => {
    const card = await show({})
    expect(read(card)).toContain("Copie lue le 23 décembre 2026 à")
    expect(read(card)).not.toContain("gardée le")
    expect(within(card).queryByRole("button", { name: /Actualiser/ })).toBeNull()
  })

  it.each(["as_is", "recomputed", "asked"])("says when it was read, not when it was kept (%s)", async (mode) => {
    const card = await show({ mode, read_at: "2026-12-01T09:30:00Z" })
    expect(read(card)).toMatch(/[Ll]ue le 1er décembre 2026 à \d\d:30, gardée le 23 décembre 2026/)
  })

  it("that cannot be read is named, can be removed, and leaves the others alone", async () => {
    answers["GET /api/v1/displays"] = { displays: [kept({ id: "display-0", name: "La cassée", unreadable: true, answer: { display: { blocks: [] }, reads: [], author: "", model: "", at: "" } }), kept({ id: "display-3", name: "Sans rien", answer: 3 }), kept()] }
    render(<KeptToday />)
    await refreshKeptList()
    const broken = await screen.findByRole("article", { name: "La cassée" })
    expect(read(broken)).toContain("ne peut plus être lue")
    expect(read(await screen.findByRole("article", { name: "Sans rien" }))).toContain("ne peut plus être lue")
    expect(read(await screen.findByRole("article", { name: "Mes courses" }))).toContain("412,30 €")
    answers["DELETE /api/v1/displays/display-0"] = 204
    fireEvent.click(within(broken).getByRole("button", { name: "Retirer La cassée" }))
    fireEvent.click(within(broken).getByRole("button", { name: "Oui, retirer" }))
    await waitFor(() => expect(sent.some((s) => s.key === "DELETE /api/v1/displays/display-0")).toBe(true))
  })

  it("says that its figures are read again and that no model wrote it", async () => {
    const card = await show({ mode: "recomputed", answer: VALUES, read_at: "2026-12-24T08:00:00Z" })
    expect(read(card)).toContain("Recalculée sans modèle, lue le 24 décembre 2026")
    expect(read(card)).toContain("Valeurs et noms lus par Bosco : totals (budget) ; unités données par le modèle")
    expect(read(card)).not.toContain("composée par")
    answers["POST /api/v1/displays/display-1/refresh"] = kept({ mode: "recomputed", answer: VALUES, refreshing: true })
    answers["GET /api/v1/displays"] = { displays: [kept({ mode: "recomputed", answer: VALUES, refreshing: true })] }
    fireEvent.click(within(card).getByRole("button", { name: "Actualiser Mes courses" }))
    await waitFor(() => expect((within(card).getByRole("button", { name: /Relecture en cours/ }) as HTMLButtonElement).disabled).toBe(true))
  })

  it("keeps the last answer when a refresh fails, and says why", async () => {
    const card = await show({ mode: "asked", failure: { at: "2026-12-24T08:00:00Z", reason: "Le modèle n’a pas répondu." }, scheduled_task: { id: "m", persona: "bosco", goal: "q", state: "active", every_minutes: 1440, next_due_at: "2026-12-25T06:30:00Z", created_at: "" } })
    expect(read(within(card).getByRole("status"))).toContain("Le modèle n’a pas répondu.")
    expect(read(card)).toContain("412,30 €")
    expect(read(card)).toContain("redemandée : tous les jours")
  })

  it("says the field a refused rename names", async () => {
    const card = await show({})
    fireEvent.click(within(card).getByRole("button", { name: "Renommer Mes courses" }))
    vi.stubGlobal("fetch", async (_: string, init: RequestInit = {}) => init.method === "PATCH"
      ? new Response(JSON.stringify({ code: "invalid", errors: [{ code: "invalid", path: "/name", message: "nom trop long" }] }), { status: 422, headers: { "content-type": "application/problem+json" } })
      : new Response(JSON.stringify({ displays: [kept()] })))
    fireEvent.click(within(card).getByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(within(card).getByRole("alert").textContent).toBe("Pas renommée : nom trop long."))
  })

  it("says a removal whose reply is lost may already be done", async () => {
    const card = await show({})
    fireEvent.click(within(card).getByRole("button", { name: /^Retirer/ }))
    vi.stubGlobal("fetch", async (_: string, init: RequestInit = {}) => {
      if (init.method === "DELETE") throw new TypeError("network")
      return new Response(JSON.stringify({ displays: [kept()] }))
    })
    fireEvent.click(within(card).getByRole("button", { name: "Oui, retirer" }))
    await waitFor(() => expect(within(card).getByRole("alert").textContent).toContain("c’est peut-être déjà fait"))
    expect(within(card).getByRole("alert").textContent).not.toContain("Pas retirée")
  })

  it("is renamed, moved, and removed only once confirmed", async () => {
    const card = await show({})
    fireEvent.click(within(card).getByRole("button", { name: "Renommer Mes courses" }))
    fireEvent.change(within(card).getByLabelText("Nouveau nom"), { target: { value: "Courses" } })
    answers["PATCH /api/v1/displays/display-1"] = kept({ name: "Courses" })
    fireEvent.click(within(card).getByRole("button", { name: "Enregistrer" }))
    await waitFor(() => expect(sent.find((s) => s.key.startsWith("PATCH"))?.body).toEqual({ name: "Courses" }))
    fireEvent.click(within(card).getByRole("button", { name: /Donner une page/ }))
    await waitFor(() => expect(sent.filter((s) => s.key.startsWith("PATCH"))[1]?.body).toEqual({ place: "page" }))
    answers["DELETE /api/v1/displays/display-1"] = 204
    fireEvent.click(within(card).getByRole("button", { name: /^Retirer/ }))
    expect(sent.some((s) => s.key.startsWith("DELETE"))).toBe(false)
    answers["GET /api/v1/displays"] = { displays: [] }
    fireEvent.click(within(card).getByRole("button", { name: "Oui, retirer" }))
    await waitFor(() => expect(screen.queryByRole("article")).toBeNull())
  })
})

describe("the owner's own pages", () => {
  function Names() { return <p data-testid="pages">{useOwnPages().map((p) => `${p.label} ${p.href}`).join(", ")}</p> }

  it("lists the kept answers that have one, and shows the one of the address", async () => {
    answers["GET /api/v1/displays"] = { displays: [kept(), kept({ id: "display-2", name: "Le budget", place: "page" })] }
    location.hash = "#page/display-2"
    render(<><Names /><OwnPageScreen /></>)
    await refreshKeptList()
    expect((await screen.findByTestId("pages")).textContent).toBe("Le budget #page/display-2")
    expect(await screen.findByRole("heading", { level: 1, name: "Le budget" })).toBeTruthy()
  })

  it("says when a page is gone", async () => {
    location.hash = "#page/display-9"
    render(<OwnPageScreen />)
    await refreshKeptList()
    expect(await screen.findByText(/n’existe plus/)).toBeTruthy()
  })
})

describe("a picked choice", () => {
  it("is read in French, with the owner's own words", () => {
    const text = 'Answer to "Which \\"one\\"?": selected option(s) offered by the assistant: ["B"]\nCaptain\'s own words: C'
    const view = { ...emptyView(), items: [{ kind: "captain" as const, key: "m", text }] }
    expect(placed(view).items[0]).toMatchObject({ text: 'Réponse à « Which "one"? » : B, C' })
  })
})
