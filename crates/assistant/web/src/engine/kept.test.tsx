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
  reads: ["mcp__budget__totals", null], author: "coordinator", model: "relais/combo/claude-opus", at: "2026-12-23T10:00:00Z",
}
const VALUES = { ...ANSWER, display: { blocks: [ANSWER.display.blocks[0]] }, reads: ["mcp__budget__totals"] }
const kept = (more: object = {}) => ({
  id: "display-1", name: "Mes courses", place: "today", mode: "as_is", answer: ANSWER, read_at: "2026-12-23T10:00:00Z", created_at: "2026-12-23T10:00:00Z",
  source: { persona: "coordinator", conversation: "c1", call: "d" }, refreshing: false, ...more,
})
const OFFER = {
  name: "Courses", question: "mes courses sur 3 mois", best: "recomputed", recomputed: { possible: true }, asked: { possible: true },
  gone: ["La phrase « En hausse. »", "Ce que le modèle a écrit : « Conseil »"], preview: VALUES,
  reads: [{ tool: "mcp__budget__totals", arguments: "from : 2026-10-01", only_reads: false, dated: true }],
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
      <Drawings view={view} host={host} persona="coordinator" conversation="c1" />
      {root && createPortal(<ChatLabelsContext.Provider value={NAV_LABELS}><Transcript view={shown} onAnswer={async () => {}} /></ChatLabelsContext.Provider>, root)}
    </div>
  )
}
const drawn = { id: "d", name: "display", metadata: { display: ANSWER } }

describe("a drawn answer in the conversation", () => {
  it("stands in the place of its call, says who gave each figure and who composed it, and nothing in it can be pressed", async () => {
    render(<Thread view={conversation([{ id: "x", name: "tasks_read" }, drawn])} />)
    const article = await screen.findByRole("article", { name: "Réponse dessinée : Courses" })
    const slot = screen.getByTestId("host").shadowRoot!.querySelector("slot")!
    expect(slot.name).toBe(article.closest("[slot]")!.getAttribute("slot"))
    expect(slot.closest(".tool-wrap")!.querySelector("button")!.title).toBe("d")
    expect([...article.querySelectorAll("[data-origin]")].map(read)).toEqual(["Valeurs lues par Bosco : totals (budget)", "Écrit par le modèle"])
    expect(read(article)).toContain("Composé par Coordinateur, relais/combo/claude-opus")
    expect(within(article).queryAllByRole("button")).toHaveLength(0)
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
    expect(text()).toContain("ne sait pas si cet outil ne fait que lire")
    expect(text()).toContain("dates resteront les mêmes")
    fireEvent.click(way(/Telle quelle/))
    expect(text()).not.toContain("La phrase « En hausse. »")
    answers["POST /api/v1/displays"] = kept()
    answers["GET /api/v1/displays"] = { displays: [kept()] }
    fireEvent.change(dialog.getByLabelText("Nom"), { target: { value: "Mes courses" } })
    fireEvent.click(dialog.getByRole("button", { name: "Garder" }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(sent.find((s) => s.key === "POST /api/v1/displays")!.body).toEqual({ source: { persona: "coordinator", conversation: "c1", call: "d" }, name: "Mes courses", place: "today", mode: "as_is" })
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
    answers["GET /api/v1/displays/offer"] = { ...OFFER, best: "as_is", recomputed: { possible: false, why: "Il faut votre accord." }, asked: { possible: false, why: "Rien n’a été lu." }, gone: [], preview: undefined }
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
    expect(read(card)).toMatch(/Copie du .*23 déc.*/)
    expect(within(card).queryByRole("button", { name: /Actualiser/ })).toBeNull()
  })

  it("says that its figures are read again and whose names they bear", async () => {
    const card = await show({ mode: "recomputed", answer: VALUES, read_at: "2026-12-24T08:00:00Z" })
    expect(read(card)).toMatch(/Relu .*24 déc/)
    expect(read(card)).toMatch(/noms.*Coordinateur, relais\/combo\/claude-opus.*23 déc/)
    answers["POST /api/v1/displays/display-1/refresh"] = kept({ mode: "recomputed", answer: VALUES, refreshing: true })
    answers["GET /api/v1/displays"] = { displays: [kept({ mode: "recomputed", answer: VALUES, refreshing: true })] }
    fireEvent.click(within(card).getByRole("button", { name: "Actualiser Mes courses" }))
    await waitFor(() => expect((within(card).getByRole("button", { name: /Relecture en cours/ }) as HTMLButtonElement).disabled).toBe(true))
  })

  it("keeps the last answer when a refresh fails, and says why", async () => {
    const card = await show({ mode: "asked", failure: { at: "2026-12-24T08:00:00Z", reason: "Le modèle n’a pas répondu." }, mission: { id: "m", persona: "coordinator", goal: "q", state: "active", every_minutes: 1440, next_due_at: "2026-12-25T06:30:00Z", created_at: "" } })
    expect(read(within(card).getByRole("status"))).toContain("Le modèle n’a pas répondu.")
    expect(read(card)).toContain("412,30 €")
    expect(read(card)).toContain("Tous les jours")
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
