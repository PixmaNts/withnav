// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { answerCard, type EngineCard } from "./api"
import { CardView } from "./cards"

/** One `ask` step's card: the owner chooses between `keep` and `drop`, or refuses. */
const stepCard = (state = "pending"): EngineCard => ({
  id: "card-ask", state, subject: { kind: "step", run_id: "run-1", node_id: "which", iteration: 0 },
  request: { context: { fournisseur: "EDF", montant: 8200 }, options: ["keep", "drop"] },
  options: ["keep", "drop"], urgent: false, binding: "c".repeat(64),
  created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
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
    expect(screen.getByRole("button", { name: "Répondre keep" }).getAttribute("data-ask-option")).toBe("keep")
    expect(screen.getByRole("button", { name: "Répondre drop" }).getAttribute("data-ask-option")).toBe("drop")
    expect(screen.getByRole("button", { name: "Refuser la carte" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Répondre keep" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-ask" }), "keep")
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