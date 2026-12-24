// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { PersonaOffers } from "./persona-offers"

const offer = (edited: boolean) => ({
  persona: "coordinator", revision: "sha256:r", maybe_removed: false,
  rights: [{ tool: "workflow_start", words: "lancer un workflow à la demande" }, { tool: "settings_draft", words: "préparer un changement de réglage" }],
  role: { edited, current: "Old one. Same.", proposed: "New one. Same.", digest: "sha256:d" },
})

function serve(edited: boolean, refused = false) {
  const posted: { take?: boolean }[] = []
  vi.stubGlobal("fetch", vi.fn(async (_: RequestInfo | URL, init?: RequestInit) => {
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
    if (init?.method === "POST") {
      posted.push(JSON.parse(init.body as string))
      return refused ? json(409, { code: "definition_changed", errors: [] }) : json(200, { updates: [] })
    }
    return json(200, { updates: posted.length && !refused ? [] : [offer(edited)] })
  }))
  return posted
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const QUESTION = "Bosco peut maintenant : lancer un workflow à la demande ; préparer un changement de réglage. Donner ces droits au Coordinateur ?"

it("says what each new right lets do and gives them all in one press", async () => {
  const posted = serve(false)
  render(<PersonaOffers onUnauthorized={() => {}} />)
  await screen.findByText(QUESTION)
  fireEvent.click(screen.getByText("Donner ces droits"))
  await waitFor(() => expect(screen.queryByText(QUESTION)).toBeNull())
  expect(posted).toEqual([{ revision: "sha256:r", take: true, tools: ["workflow_start", "settings_draft"] }])
})

it("declines, and never offers to replace a role he edited", async () => {
  const posted = serve(true)
  render(<PersonaOffers onUnauthorized={() => {}} />)
  await screen.findByText(QUESTION)
  expect(screen.queryByText("Prendre le nouveau rôle")).toBeNull()
  expect(screen.getByText("Comparer")).toBeTruthy()
  fireEvent.click(screen.getByText("Non merci"))
  await waitFor(() => expect(posted).toEqual([{ revision: "sha256:r", take: false, tools: ["workflow_start", "settings_draft"] }]))
})

it("says nothing changed when the answer is refused and keeps the offer", async () => {
  serve(false, true)
  render(<PersonaOffers onUnauthorized={() => {}} />)
  await screen.findByText(QUESTION)
  fireEvent.click(screen.getByText("Donner ces droits"))
  expect((await screen.findByRole("alert")).textContent).toContain("Rien n’a changé")
  expect(screen.getByText(QUESTION)).toBeTruthy()
})

it("« Choisir » opens the persona at its rights and saves nothing", async () => {
  const posted = serve(false)
  render(<PersonaOffers onUnauthorized={() => {}} />)
  await screen.findByText(QUESTION)
  fireEvent.click(screen.getByText("Choisir"))
  expect(location.hash).toBe("#personas/coordinator/outils")
  expect(posted).toEqual([])
})
