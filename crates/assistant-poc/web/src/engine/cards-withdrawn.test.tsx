// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { answerCard, EngineError, type EngineCard } from "./api"
import { CardView } from "./cards"

const WITHDRAWN = [
  { kind: "tool" as const, target: "searxng/search", withdrawn_at: 1_796_806_800_000 },
  { kind: "execute" as const, target: "budget", withdrawn_at: 1_796_806_800_000 },
]

const card = (withdrawn?: typeof WITHDRAWN): EngineCard => ({
  id: "c1", state: "pending", subject: { kind: "change", change_id: "x" }, request: {}, options: ["approve"], urgent: false,
  binding: "a".repeat(64), created_at: "2026-12-20T10:00:00Z", expires_at: "2099-01-01T00:00:00Z",
  change: {
    target_kind: "workflow", target_id: "recherche", version: 2, proposed_hash: "b".repeat(64),
    rights_delta: { added: [], removed: [] }, withdrawn_rights: withdrawn, affected_readers: [], sentence: "Cherche.",
    definition: "{}",
  },
})

function serve(status: number, body: unknown) {
  const fetch = vi.fn(async () => ({
    ok: status < 300, status,
    headers: new Headers({ "content-type": status < 300 ? "application/json" : "application/problem+json" }),
    json: async () => body,
  }) as Response)
  vi.stubGlobal("fetch", fetch)
  return () => JSON.parse(String((fetch.mock.calls[0] as unknown as [string, RequestInit])[1].body))
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe("a card that asks again for a withdrawn right", () => {
  it("names each right with the date of its withdrawal and says approving gives it back", () => {
    render(<CardView card={card(WITHDRAWN)} onAnswer={async () => {}} />)
    const warning = screen.getByRole("region", { name: "Droits retirés redemandés" })
    expect(warning.textContent).toMatch(/appeler searxng\/search/)
    expect(warning.textContent).toMatch(/budget.*lancer/)
    expect(warning.textContent).toMatch(/Vous aviez retiré ce droit le .*2026.* ; approuver cette version le redonne/)
  })

  it("names a withdrawn native tool", () => {
    render(<CardView card={card([{ ...WITHDRAWN[0], target: "native:read" }] as typeof WITHDRAWN)} onAnswer={async () => {}} />)
    expect(screen.getByRole("region", { name: "Droits retirés redemandés" }).textContent).toMatch(/recherche : appeler l’outil natif read/)
  })

  it("says nothing on a card that asks for none", () => {
    render(<CardView card={card()} onAnswer={async () => {}} />)
    expect(screen.queryByRole("region", { name: "Droits retirés redemandés" })).toBeNull()
  })

  it("sends what was shown with an approval, never with a refusal", async () => {
    const answered = { ...card(), state: "approved" }
    let body = serve(200, answered)
    await answerCard(card(WITHDRAWN), "approve")
    expect(body()).toEqual({ option: "approve", binding: "a".repeat(64), restores: WITHDRAWN })
    body = serve(200, answered)
    await answerCard(card(WITHDRAWN), "refuse")
    expect(body()).toEqual({ option: "refuse", binding: "a".repeat(64) })
  })

  it("reads the rights of the card a stale approval is answered with", async () => {
    serve(409, { code: "card_changed", card: card(WITHDRAWN) })
    const failure = await answerCard(card(), "approve").catch((error: unknown) => error)
    expect((failure as EngineError).card?.change?.withdrawn_rights).toEqual(WITHDRAWN)
  })
})
