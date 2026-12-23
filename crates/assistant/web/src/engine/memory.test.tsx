// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { LearnedLine, LearnedSheet, useLearned } from "./learned"
import { MemoryPage } from "./memory"

/** What Bosco knows of the owner: its page (GET /api/v1/memory) and the line under a conversation that taught something. */
type Call = { method: string; path: string; body: Record<string, unknown> | null }
let calls: Call[]
let known: Record<string, unknown>
let refuse: ((c: Call) => Response | undefined) | null
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })

const lesson = (over: object = {}) => ({
  id: "a1", version: 1, text: "Préfère des résumés courts.", kind: "preference", source: "learned", persona: null,
  quote: "je veux des résumés courts", conversation: { persona: "coordinator", id: "01CONV", seq: 12 },
  created_at: "2026-12-23T10:00:00Z", updated_at: "2026-12-23T10:00:00Z", ...over,
})
const own = lesson({ id: "b2", text: "Compte joint à la banque B.", source: "owner", persona: "budget", quote: null, conversation: null })
const page = (lessons: object[], over: object = {}) => ({
  lessons, personas: [{ id: "coordinator", name: null, reads: true }, { id: "budget", name: null, reads: false }],
  settings: { revision: "r1", learn: true, read: true, rest_minutes: 20 }, fault: null,
  usage: { days: 30, calls: 4, input_tokens: 8400, output_tokens: 320, last_model: "relais/claude" }, ...over,
})

beforeEach(() => {
  calls = []
  refuse = null
  known = page([lesson(), own])
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call = { method: init?.method ?? "GET", path: String(input), body: typeof init?.body === "string" ? JSON.parse(init.body) : null }
    calls.push(call)
    const refused = refuse?.(call)
    if (refused) return refused
    const lessons = known.lessons as Record<string, unknown>[]
    if (call.path === "/api/v1/memory" && call.method === "GET") return json(known)
    if (call.path === "/api/v1/memory") {
      const added = lesson({ id: "c3", source: "owner", quote: null, conversation: null, text: call.body!.text, persona: call.body!.persona })
      known = page([added, ...lessons])
      return json(added, 201)
    }
    if (call.path === "/api/v1/admin/memory") return json(known = { ...known, settings: { revision: "r2", rest_minutes: 20, learn: call.body!.learn, read: call.body!.read } })
    if (call.path.endsWith("/lessons")) return json({ lessons: lessons.filter((l) => l.conversation) })
    const id = call.path.split("/").pop()
    const found = lessons.find((l) => l.id === id)!
    if (call.method === "DELETE") { known = page(lessons.filter((l) => l !== found)); return json(found) }
    const fixed = { ...found, text: call.body!.text, persona: call.body!.persona, source: "owner", version: 2 }
    known = page(lessons.map((l) => (l === found ? fixed : l)))
    return json(fixed)
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const rows = () => [...document.querySelectorAll<HTMLElement>("[data-lesson]")]
const row = (id: string) => rows().find((r) => r.dataset.lesson === id)!
const writes = () => calls.filter((c) => c.method !== "GET").map((c) => [c.method, c.path, c.body])

describe("Ce que Bosco sait de vous", () => {
  it("lists each entry with its words, its date, where it comes from and whom it is for", async () => {
    render(<MemoryPage onUnauthorized={() => {}} />)
    await screen.findByText("Préfère des résumés courts.")
    const learned = row("a1")
    expect(learned.textContent).toContain("« je veux des résumés courts »")
    expect(learned.textContent).toContain("23 déc. 2026")
    expect(within(learned).getByText("Tous les personas")).toBeTruthy()
    expect(within(learned).getByRole("link", { name: /conversation avec Coordinateur/ }).getAttribute("href")).toBe("#conversation/coordinator/01CONV?message=m%3A12")
    expect(within(row("b2")).getByText("Budget seulement")).toBeTruthy()
    expect(row("b2").textContent).toContain("Écrit par vous")
    expect(screen.getByText(/4 lectures en 30 jours/).textContent).toMatch(/8\s400 jetons lus/)
    // A persona whose memory is off is named: what is known does not reach it.
    expect(screen.getByText(/Budget ne la lit pas/)).toBeTruthy()
  })

  it("tells what Bosco refuses from what it only asks of the model, and what forgetting does", async () => {
    render(<MemoryPage onUnauthorized={() => {}} />)
    await screen.findByText("Préfère des résumés courts.")
    const said = [...document.querySelectorAll("p")].map((p) => p.textContent ?? "")
    const refused = said.find((p) => /refuse ce qui ressemble/.test(p))!
    expect(refused).toMatch(/mot de passe.*clé.*carte.*compte/)
    expect(refused).not.toMatch(/santé|montants/)
    const asked = said.find((p) => /santé/.test(p))!
    expect(asked).toMatch(/demandé au modèle.*montants.*peut se tromper/)
    const forgetting = said.find((p) => /« Oublier » efface/.test(p))!
    expect(forgetting).toMatch(/anciennes versions/)
    expect(forgetting).toMatch(/Si vous la redites, Bosco peut l’apprendre de nouveau/)
    expect(forgetting).toMatch(/sauvegarde plus ancienne la contient encore/)
    expect(said.join(" ")).not.toMatch(/n’est pas réapprise|une fois, quand/)
    expect(said.join(" ")).toMatch(/vos nouveaux messages si vous la reprenez/)
  })

  it("forgets, corrects and adds at once, one request each", async () => {
    render(<MemoryPage onUnauthorized={() => {}} />)
    await screen.findByText("Préfère des résumés courts.")
    fireEvent.click(within(row("b2")).getByRole("button", { name: "Oublier : Compte joint à la banque B." }))
    await waitFor(() => expect(rows()).toHaveLength(1))
    expect(screen.getByRole("status").textContent).toMatch(/Oublié/)

    fireEvent.click(within(row("a1")).getByRole("button", { name: /^Corriger/ }))
    const field = within(row("a1")).getByLabelText("Ce que Bosco doit retenir")
    fireEvent.change(field, { target: { value: "Veut trois lignes au plus." } })
    fireEvent.change(within(row("a1")).getByLabelText("Pour"), { target: { value: "coordinator" } })
    fireEvent.click(within(row("a1")).getByRole("button", { name: "Enregistrer" }))
    await screen.findByText("Veut trois lignes au plus.")
    expect(row("a1").textContent).toContain("Corrigé par vous")

    fireEvent.change(screen.getByLabelText("À retenir"), { target: { value: "Habite à Nantes." } })
    fireEvent.click(screen.getByRole("button", { name: "Ajouter" }))
    await screen.findByText("Habite à Nantes.")
    expect(writes()).toEqual([
      ["DELETE", "/api/v1/memory/b2", null],
      ["PUT", "/api/v1/memory/a1", { text: "Veut trois lignes au plus.", version: 1, persona: "coordinator" }],
      ["POST", "/api/v1/memory", { text: "Habite à Nantes.", persona: null }],
    ])
  })

  it("keeps the correction being written when it is refused, and says why", async () => {
    render(<MemoryPage onUnauthorized={() => {}} />)
    await screen.findByText("Préfère des résumés courts.")
    refuse = (c) => (c.method === "PUT" ? json({ status: 409, code: "memory_changed", title: "x" }, 409) : undefined)
    fireEvent.click(within(row("a1")).getByRole("button", { name: /^Corriger/ }))
    fireEvent.change(within(row("a1")).getByLabelText("Ce que Bosco doit retenir"), { target: { value: "Autre." } })
    fireEvent.click(within(row("a1")).getByRole("button", { name: "Enregistrer" }))
    expect((await screen.findByRole("alert")).textContent).toMatch(/a changé entre-temps/)
    expect((within(row("a1")).getByLabelText("Ce que Bosco doit retenir") as HTMLTextAreaElement).value).toBe("Autre.")
  })

  it("never says « Oublié » while the text may remain, and keeps the entry in sight", async () => {
    render(<MemoryPage onUnauthorized={() => {}} />)
    await screen.findByText("Préfère des résumés courts.")
    for (const [code, said] of [["memory_not_erased", /^Non oublié : rien n’a été effacé, réessayez\.$/], ["memory_text_remains", /^Non oublié : .*encore sur le disque ; Bosco réessaie seul/]] as const) {
      refuse = (c) => (c.method === "DELETE" ? json({ status: 503, code, title: "Service Unavailable" }, 503) : undefined)
      fireEvent.click(within(row("a1")).getByRole("button", { name: /^Oublier/ }))
      await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(said))
      expect(row("a1").textContent).toContain("Préfère des résumés courts.")
      expect(screen.queryByText(/^Oublié/)).toBeNull()
    }
  })

  it("stops learning and reading with two switches, and says what fails", async () => {
    known = page([], { fault: { since: "2026-12-23T08:00:00Z", reason: "provider" } })
    render(<MemoryPage onUnauthorized={() => {}} />)
    expect((await screen.findByText(/n’arrive plus à relire vos conversations/)).textContent).toMatch(/23 déc\. 2026/)
    expect(screen.getByText(/Rien pour l’instant/)).toBeTruthy()
    fireEvent.click(screen.getByRole("switch", { name: "Apprendre de mes conversations" }))
    await waitFor(() => expect(screen.getByRole("switch", { name: "Apprendre de mes conversations" }).getAttribute("aria-checked")).toBe("false"))
    fireEvent.click(screen.getByRole("switch", { name: "S’en servir dans les nouvelles conversations" }))
    await waitFor(() => expect(writes()).toHaveLength(2))
    expect(writes()).toEqual([
      ["PUT", "/api/v1/admin/memory", { revision: "r1", learn: false, read: true }],
      ["PUT", "/api/v1/admin/memory", { revision: "r2", learn: false, read: false }],
    ])
  })
})

describe("the line of a conversation that taught something", () => {
  const signedOut = () => {}
  function Conversation({ id }: { id: string | null }) {
    const learned = useLearned("coordinator", id, null, signedOut)
    return <><LearnedLine learned={learned} /><LearnedSheet learned={learned} /></>
  }

  it("says how much was retained, opens it with the same actions, and goes once all is forgotten", async () => {
    known = page([lesson(), lesson({ id: "a2", text: "Veut les sources.", quote: "je veux les sources" })])
    render(<Conversation id="01CONV" />)
    fireEvent.click(await screen.findByRole("button", { name: "Bosco a retenu 2 choses" }))
    await screen.findByText("Veut les sources.")
    for (const left of [1, 0]) {
      // jsdom runs no transition, so the sheet stays marked as opening.
      fireEvent.click(within(rows()[0]).getByRole("button", { name: /^Oublier/, hidden: true }))
      await waitFor(() => expect(rows()).toHaveLength(left))
    }
    expect(screen.queryByRole("button", { name: /Bosco a retenu/, hidden: true })).toBeNull()
    expect(calls.filter((c) => c.path.endsWith("/lessons")).every((c) => c.path === "/api/v1/personas/coordinator/conversations/01CONV/lessons")).toBe(true)
  })

  it("says nothing for a new conversation, none learned, or an unreadable answer", async () => {
    refuse = () => json({}, 500)
    const view = render(<Conversation id={null} />)
    expect(calls).toHaveLength(0)
    view.rerender(<Conversation id="01CONV" />)
    await act(async () => { await new Promise((r) => setTimeout(r, 0)) })
    expect(document.body.textContent).toBe("")
  })
})
