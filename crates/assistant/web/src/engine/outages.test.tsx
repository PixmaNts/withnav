// @vitest-environment jsdom
import { act, cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { listPendingCards } from "./api"
import { ProposedDefinition } from "./cards"
import { EngineToday } from "./today"

/** The services that do not answer (GET /api/v1/outages) on Aujourd'hui, and what a change card says it affects. */
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
let answer: () => Response

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) =>
    String(input) === "/api/v1/outages" ? answer() : new Response(null, { status: 404 })))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const today = (at: Date) => <EngineToday data={{ tasks: [], cards: [], at }} reread={() => {}} onSignedOut={() => {}} />
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0)) })
const OUTAGES = {
  workflows: [{ workflow_id: "tri", step: "lire", since: "2026-12-22T13:05:00Z" }],
  sources: [{ source_id: "source.prix", reason: "fetch:status_503", since: "2026-12-22T07:00:00Z" },
    { source_id: "source.meteo", reason: "request_too_large", since: "2026-12-22T07:00:00Z" },
    { source_id: "source.velo", reason: "something_new", since: "2026-12-22T07:00:00Z" }],
  capped: [{ workflow_id: "tri", runs_per_day: 4 }],
  backup: { at: "2026-12-22T02:00:00Z", reason: "backup_location" },
}

describe("Aujourd’hui, services that do not answer", () => {
  it("shows each one with since when and why, as long as it lasts, and counts none as waiting on the owner", async () => {
    answer = () => json(OUTAGES)
    const page = render(today(new Date("2026-12-23T08:00:00Z")))
    const section = (await screen.findByRole("heading", { name: "En panne" })).closest("section")!
    expect(within(section).getAllByRole("listitem").map((line) => line.textContent)).toEqual([
      "triService extérieur indisponible depuis le 22 déc. 2026, 14:05 (étape lire)",
      "source.prixLecture impossible depuis le 22 déc. 2026, 08:00 : le serveur a répondu par une erreur HTTP 503",
      "source.meteoLecture impossible depuis le 22 déc. 2026, 08:00 : la réponse et le programme de la source sont trop gros ensemble",
      "source.veloLecture impossible depuis le 22 déc. 2026, 08:00 : la vérification a échoué",
      "triPlafond du jour atteint (4 par jour) : les départs suivants sont ignorés jusqu’à minuit",
      "Sauvegarde automatiqueLa dernière a échoué le 22 déc. 2026, 03:00 : le dossier des sauvegardes est un lien, ou se trouve dans un dossier sauvegardé",
    ])
    expect(within(section).getByRole("link", { name: /triService/ }).getAttribute("href")).toBe("#workflows/tri")
    expect(within(section).getByRole("link", { name: /Sauvegarde/ }).getAttribute("href")).toBe("#administration/reglages/sauvegardes")
    expect(screen.getByRole("heading", { name: "Rien ne vous attend." })).toBeTruthy()

    answer = () => json({ workflows: [], sources: [], capped: [] })
    page.rerender(today(new Date("2026-12-23T08:01:00Z")))
    await settle()
    expect(screen.queryByRole("heading", { name: "En panne" })).toBeNull()
  })

  it("keeps the last reading and says so when the next one fails", async () => {
    answer = () => json(OUTAGES)
    const page = render(today(new Date("2026-12-23T08:00:00Z")))
    await screen.findByRole("heading", { name: "En panne" })
    answer = () => json({}, 500)
    page.rerender(today(new Date("2026-12-23T08:01:00Z")))
    expect(await screen.findByText(/^Pannes non relues/)).toBeTruthy()
    expect(screen.getAllByText("tri")).toHaveLength(2)
  })
})

describe("a proposed version's other workflows", () => {
  const read = async (affected: object) => {
    vi.stubGlobal("fetch", vi.fn(async () => json({ watermark: 0, items: [{
      id: "card", state: "pending", subject: { kind: "change", change_id: "c" }, request: {}, options: ["approve"],
      binding: "a".repeat(64), created_at: "2026-12-23T08:00:00Z", expires_at: "2099-12-23T09:00:00Z",
      change: { target_kind: "workflow", target_id: "total", version: 2, proposed_hash: "b".repeat(64),
        rights_delta: { added: [], removed: [] }, sentence: "Un total.", definition: "{}", ...affected },
    }] })))
    const [card] = await listPendingCards()
    render(<ProposedDefinition offered={card} />)
    return screen.getByText(/^Autres workflows affectés/).textContent
  }

  it("names them, says there are none, or says they could not be checked", async () => {
    expect(await read({ affected_readers: ["appelant", "nouveau"] })).toBe("Autres workflows affectés : appelant, nouveau")
    cleanup()
    expect(await read({ affected_readers: [] })).toBe("Autres workflows affectés : aucun")
    cleanup()
    expect(await read({})).toBe("Autres workflows affectés : non vérifié")
  })
})
