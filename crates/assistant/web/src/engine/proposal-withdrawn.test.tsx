// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { RunQuestion } from "./api"
import { ProposedDefinition } from "./proposed-definition"
import type { Offered } from "./definition"

const WITHDRAWN = [
  { kind: "tool" as const, target: "searxng/search", withdrawn_at: 1_796_806_800_000 },
  { kind: "execute" as const, target: "budget", withdrawn_at: 1_796_806_800_000 },
]

const proposal = (withdrawn?: typeof WITHDRAWN): RunQuestion & Offered => ({
  id: "c1", state: "pending", subject: { kind: "change" }, request: {}, options: ["approve"],
  binding: "a".repeat(64), created_at: "2026-12-20T10:00:00Z", expires_at: "2099-01-01T00:00:00Z",
  change: {
    target_kind: "workflow", target_id: "recherche", version: 2, proposed_hash: "b".repeat(64),
    rights_delta: { added: [], removed: [] }, withdrawn_rights: withdrawn, affected_readers: [], sentence: "Cherche.",
    definition: "{}",
  },
})

afterEach(cleanup)

describe("a proposal that asks again for a withdrawn right", () => {
  it("names each right with the date of its withdrawal and says accepting gives it back", () => {
    render(<ProposedDefinition offered={proposal(WITHDRAWN)} />)
    const warning = screen.getByRole("region", { name: "Droits retirés redemandés" })
    expect(warning.textContent).toMatch(/appeler searxng\/search/)
    expect(warning.textContent).toMatch(/budget.*lancer/)
    expect(warning.textContent).toMatch(/Vous aviez retiré ce droit le .*2026.* ; accepter cette version le redonne/)
  })

  it("names a withdrawn native tool", () => {
    render(<ProposedDefinition offered={proposal([{ ...WITHDRAWN[0], target: "native:read" }] as typeof WITHDRAWN)} />)
    expect(screen.getByRole("region", { name: "Droits retirés redemandés" }).textContent).toMatch(/recherche : appeler l’outil natif read/)
  })

  it("says nothing on a proposal that asks for none", () => {
    render(<ProposedDefinition offered={proposal()} />)
    expect(screen.queryByRole("region", { name: "Droits retirés redemandés" })).toBeNull()
  })
})
