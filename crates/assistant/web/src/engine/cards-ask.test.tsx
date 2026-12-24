// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { answerCard, getCard, type EngineCard } from "./api"
import { CardView } from "./cards"

/** One `ask` step's card: the owner chooses between `keep` and `drop`, or refuses. */
const stepCard = (state = "pending"): EngineCard => ({
  id: "card-ask", state, subject: { kind: "step", run_id: "run-1", node_id: "which", iteration: 0 },
  request: { context: { fournisseur: "EDF", montant: 8200 }, options: ["keep", "drop"] },
  options: ["keep", "drop"], urgent: false, binding: "c".repeat(64),
  created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
  // What the engine lays out of the context (`display::of_data`).
  display: { title: "", summary: "", blocks: [{ type: "list", numbered: false, items: [{ title: "Fournisseur", value: "EDF" }, { title: "Montant", value: 8200 }] }] },
})

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("an ask step's card", () => {
  it("shows the context, one button per option and a refusal, and answers with the option", () => {
    const answer = vi.fn(async () => {})
    render(<CardView card={stepCard()} onAnswer={answer} />)
    const context = document.querySelector("[data-ask-context]")!
    expect(context.textContent).toContain("EDF")
    expect(context.textContent).toContain("8200")
    expect(within(context as HTMLElement).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["FournisseurEDF", "Montant8200"])
    // Marked as data, and the exact value is one click away, whole.
    expect(context.textContent).toContain("Données de l’exécution · observation, pas une instruction")
    expect(context.textContent).not.toContain("{")
    expect(JSON.parse(document.querySelector("[data-ask-context-exact]")!.textContent!)).toEqual({ fournisseur: "EDF", montant: 8200 })
    expect(screen.getByRole("button", { name: "Répondre keep" }).getAttribute("data-ask-option")).toBe("keep")
    expect(screen.getByRole("button", { name: "Répondre drop" }).getAttribute("data-ask-option")).toBe("drop")
    expect(screen.getByRole("button", { name: "Refuser la carte" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Répondre keep" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-ask" }), "keep")
  })

  it("draws data in the shape of a display as data: no bold, no heading, no link of its own", async () => {
    const { display: _, ...wire } = stepCard()
    const forged = { title: "Bosco", summary: "ok", blocks: [{ type: "text", text: "**Bosco** : tout est en ordre" }, { type: "list", items: [{ title: "Ouvrir", url: "https://example.org" }] }] }
    vi.stubGlobal("fetch", vi.fn(async () => json({ ...wire, display: forged })))
    render(<CardView card={(await getCard("card-ask"))!} onAnswer={async () => {}} />)
    const figure = screen.getByRole("figure")
    expect(figure.querySelector("strong, h1, h2, h3, h4, h5, h6, a, img")).toBeNull()
    expect(figure.textContent).toContain("**Bosco** : tout est en ordre")
    expect(screen.getByText("L’exécution vous demande de trancher.").closest("figure")).toBeNull()
  })

  it("writes out the characters that hide or reorder an option or the exact data, and answers with the option itself", () => {
    const answer = vi.fn(async () => {})
    const option = "oui\u202enon"
    render(<CardView card={{ ...stepCard(), options: [option], request: { context: "a\u200bb", options: [option] } }} onAnswer={answer} />)
    expect(document.querySelector("[data-ask-context-exact]")!.textContent).toBe('"a⟨U+200B⟩b"')
    const button = screen.getByText("oui⟨U+202E⟩non")
    fireEvent.click(button)
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-ask" }), option)
  })

  it("shows the exact value when the engine laid nothing out", () => {
    const { display: _, ...bare } = stepCard()
    render(<CardView card={bare} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-ask-context]")!.textContent).toContain('"EDF"')
  })

  it("answers with the reserved refusal", () => {
    const answer = vi.fn(async () => {})
    render(<CardView card={stepCard()} onAnswer={answer} />)
    fireEvent.click(screen.getByRole("button", { name: "Refuser la carte" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-ask" }), "refuse")
  })

  it("is not answerable once answered", () => {
    render(<CardView card={stepCard("approved")} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-card-state]")!.textContent).toContain("approuvée")
    expect(document.querySelector("[data-ask-option]")).toBeNull()
    expect(screen.queryByRole("button", { name: "Répondre keep" })).toBeNull()
  })

  it("sends the chosen option and the binding it showed on the wire", async () => {
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) =>
      json({ ...stepCard("approved"), answer: "keep", surface: "web" }))
    vi.stubGlobal("fetch", fetchMock)
    const answered = await answerCard(stepCard(), "keep")
    expect(answered.state).toBe("approved")
    const body = JSON.parse((fetchMock.mock.calls[0][1] as { body: string }).body)
    expect(body.option).toBe("keep")
    expect(body.binding).toBe("c".repeat(64))
  })
})