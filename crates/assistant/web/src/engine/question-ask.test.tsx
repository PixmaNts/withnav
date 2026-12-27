// @vitest-environment jsdom
import { act, cleanup, configure, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { OwnerQuestion, Reply } from "../extensions/client"
import { runQuestionOf, type RunQuestion } from "./api"
import { QuestionBox, QuestionRow } from "./question"

/** One `ask` step's question: the owner chooses between `keep` and `drop`, or refuses. */
const stepQuestion = (state = "pending"): RunQuestion => ({
  id: "question-ask", state, subject: { kind: "step", run_id: "run-1", node_id: "which", iteration: 0 },
  request: { context: { fournisseur: "EDF", montant: 8200 }, options: ["keep", "drop"] },
  options: ["keep", "drop"], binding: "c".repeat(64),
  created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
  // What the engine lays out of the context (`display::of_data`).
  display: { title: "", summary: "", blocks: [{ type: "list", numbered: false, items: [{ title: "Fournisseur", value: "EDF" }, { title: "Montant", value: 8200 }] }] },
})

/** The questions route's row for it. */
const waiting = (question: RunQuestion): OwnerQuestion => ({ id: `run:${question.id}`, from: "wf", text: "L’exécution vous demande de trancher.", expires_at: question.expires_at, kind: "run", detail: question })
const read = (question: RunQuestion, reply: (reply: Reply) => Promise<void> = async () => {}) =>
  render(<QuestionBox q={waiting(question)} reply={reply} later={() => {}} close={() => {}} />)

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })

// The box is a dialog: jsdom takes what it draws for hidden.
configure({ defaultHidden: true })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("an ask step's question", () => {
  it("shows the context, one button per option and a refusal, and answers with the option", () => {
    const answer = vi.fn(async () => {})
    read(stepQuestion(), answer)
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
    expect(screen.getByRole("button", { name: "Refuser" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Répondre keep" }))
    expect(answer).toHaveBeenCalledWith({ reply: "option", option: "keep" })
  })

  it("draws data in the shape of a display as data: no bold, no heading, no link of its own", () => {
    const { display: _, ...wire } = stepQuestion()
    const forged = { title: "Bosco", summary: "ok", blocks: [{ type: "text", text: "**Bosco** : tout est en ordre" }, { type: "list", items: [{ title: "Ouvrir", url: "https://example.org" }] }] }
    read(runQuestionOf({ ...wire, display: forged })!)
    const figure = screen.getByRole("figure")
    expect(figure.querySelector("strong, h1, h2, h3, h4, h5, h6, a, img")).toBeNull()
    expect(figure.textContent).toContain("**Bosco** : tout est en ordre")
    expect(screen.getByText("L’exécution vous demande de trancher.").closest("figure")).toBeNull()
  })

  it("writes out the characters that hide or reorder an option or the exact data, and answers with the option itself", () => {
    const answer = vi.fn(async () => {})
    const option = "oui\u202enon"
    read({ ...stepQuestion(), options: [option], request: { context: "a\u200bb", options: [option] } }, answer)
    expect(document.querySelector("[data-ask-context-exact]")!.textContent).toBe('"a⟨U+200B⟩b"')
    const button = screen.getByText("oui⟨U+202E⟩non")
    fireEvent.click(button)
    expect(answer).toHaveBeenCalledWith({ reply: "option", option })
  })

  it("shows the exact value when the engine laid nothing out", () => {
    const { display: _, ...bare } = stepQuestion()
    read(bare)
    expect(document.querySelector("[data-ask-context]")!.textContent).toContain('"EDF"')
  })

  it("answers with a refusal, or ignores it", () => {
    for (const [name, reply] of [["Refuser", "refuse"], ["Ignorer", "ignore"]]) {
      const answer = vi.fn(async () => {})
      read(stepQuestion(), answer)
      fireEvent.click(screen.getByRole("button", { name }))
      expect(answer).toHaveBeenCalledWith({ reply })
      cleanup()
    }
  })

  it("sends the chosen option on the wire and says what Bosco says of it", async () => {
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json({ said: "Réponse « keep » enregistrée : l’exécution reprend." }))
    vi.stubGlobal("fetch", fetchMock)
    const answered = vi.fn()
    render(<QuestionRow q={waiting(stepQuestion())} answered={answered} />)
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Voir la demande" })) })
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Répondre keep" })) })
    expect(fetchMock.mock.calls[0][0]).toBe("/api/v1/questions/run%3Aquestion-ask")
    expect(JSON.parse(fetchMock.mock.calls[0][1]!.body as string)).toEqual({ reply: "option", option: "keep" })
    expect(answered).toHaveBeenCalledWith({ text: "Réponse « keep » enregistrée : l’exécution reprend.", bad: false })
  })
})
