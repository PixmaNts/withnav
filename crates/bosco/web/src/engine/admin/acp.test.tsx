// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { AcpScreen } from "./acp"

const tried = { agent: "codex", version: "1", modes: ["default"], bypass: false, sign_in_needed: false, at: 1_700_000_000_000 }
const agent = { id: "a", name: "A", command: ["nav", "acp"], folder: "/srv", env: {}, mode: "bypass", enabled: true, tried }
const reply = (agents: object[]) => new Response(JSON.stringify({ revision: "r", agents }))

async function open(...answers: Response[]) {
  const fetch = vi.fn()
  for (const answer of answers) fetch.mockResolvedValueOnce(answer)
  vi.stubGlobal("fetch", fetch)
  render(<AcpScreen notify={vi.fn()} />)
  await screen.findByText("Modifier")
  return { fetch, card: () => document.querySelector("[data-acp-agent]")!.textContent!.replace(/\s+/g, " ") }
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("an agent's card", () => {
  it("says its own mode is kept when bypass was wanted and not offered", async () => {
    const { card } = await open(reply([agent]))
    expect(card()).toContain("Mode : le sien (bypass demandé, non proposé par cet agent)")
    expect(card()).not.toContain("Mode : bypass")
  })

  it("does not claim that when the try could not open a session", async () => {
    const { card } = await open(reply([{ ...agent, tried: { ...tried, sign_in_needed: true } }]))
    expect(card()).toContain("Mode : bypass")
  })

  it("shows a later failed try instead of the older success", async () => {
    const failed = { at: 1_800_000_000_000, problem: "not_acp", detail: "broke [redacted]" }
    const { card } = await open(reply([{ ...agent, failed }]))
    expect(card()).toContain("échec")
    expect(card()).toContain("broke [redacted]")
    expect(card()).not.toContain("Essayé le")
    expect(card()).toContain("Mode : bypass")
  })

  it("is read again when an edit is given up, so a failed try in it shows", async () => {
    const failed = { at: 1_800_000_000_000, problem: "not_found", detail: "nav" }
    const { card } = await open(reply([agent]), reply([{ ...agent, failed }]))
    fireEvent.click(screen.getByRole("button", { name: "Modifier a" }))
    fireEvent.click(screen.getByRole("button", { name: "Annuler la saisie" }))
    await waitFor(() => expect(card()).toContain("échec"))
  })
})

describe("a removal of an outside agent", () => {
  const remove = async (answer: (fetch: ReturnType<typeof vi.fn>) => void) => {
    const { fetch } = await open(reply([agent]))
    answer(fetch)
    fireEvent.click(screen.getByRole("button", { name: "Supprimer a" }))
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Supprimer" }))
    return (await screen.findByRole("alert")).textContent!
  }

  it("says a lost reply may have removed it", async () => {
    expect(await remove((fetch) => fetch.mockRejectedValueOnce(new TypeError("network")))).toContain("c’est peut-être déjà fait")
  })

  it("says a refusal as one", async () => {
    const problem = new Response(JSON.stringify({ code: "acp_changed" }), { status: 409, headers: { "content-type": "application/problem+json" } })
    expect(await remove((fetch) => fetch.mockResolvedValueOnce(problem))).toContain("Les agents ont changé depuis votre lecture. Rien n’a été écrit.")
  })
})
