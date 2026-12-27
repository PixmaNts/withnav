// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { getCard } from "./api"
import { ProposedDefinition } from "./cards"

const definition = {
  lang: 1, kind: "workflow", id: "notes", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { saved: { type: "string" } }, steps: [{ id: "out", output: { saved: "'v1'" } }],
}

/** A workflow creation card as the server sends it, with the last test-case report when given. */
const wireCard = (testReport?: unknown) => ({
  id: "card-notes", state: "pending", subject: { kind: "change", change_id: "change-notes" },
  request: { target: { kind: "workflow", id: "notes" }, base_hash: null, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] } },
  options: ["approve"], binding: "c".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
  change: {
    target_kind: "workflow", target_id: "notes", version: 1, proposed_hash: "b".repeat(64),
    rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Quand une note arrive : écrit saved.",
    definition: JSON.stringify(definition, null, 2), test_report: testReport,
  },
})

const report = {
  card_id: "card-notes", workflow: "notes", proposed_hash: "b".repeat(64), ran_at: "2026-12-12T19:01:00Z",
  passed: 1, failed: 2, partial: 1,
  cases: [
    { index: 0, name: "chemin nominal", verdict: "pass", state: "succeeded", steps: ["out"], steps_truncated: false, mismatches: [] },
    {
      index: 1, name: "sortie fausse", verdict: "fail", state: "succeeded", steps: ["out"], steps_truncated: false,
      mismatches: [{ code: "output", path: "outputs/saved", expected: "\"v2\"", got: "\"v1\"" }],
    },
    { index: 2, name: "sans résultat", verdict: "fail", steps: ["triage"], steps_truncated: false, mismatches: [{ code: "fixture_missing", path: "fixtures/triage", expected: "a canned result for this step" }] },
    { index: 3, name: "attente", verdict: "partial", steps: ["pause"], steps_truncated: false, mismatches: [], partial: { step: "pause", reason: "unsupported_step" } },
  ],
}

async function shown(card: unknown) {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(card), { status: 200, headers: { "content-type": "application/json" } })))
  const read = await getCard("card-notes")
  render(<ProposedDefinition offered={read!} answer={async () => {}} />)
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("rapport des cas de test d’une proposition de workflow", () => {
  it("montre chaque cas, attendu contre obtenu, et dit que les réponses sont simulées", async () => {
    await shown(wireCard(report))
    expect(screen.getByText("Les réponses des modèles et des outils sont simulées : ce test vérifie l'enchaînement, pas la qualité des réponses.")).toBeTruthy()
    const cases = [...document.querySelectorAll("[data-test-case]")]
    expect(cases.map((node) => node.getAttribute("data-test-case"))).toEqual(["pass", "fail", "fail", "partial"])
    expect(cases[0].textContent).toContain("Réussi · chemin nominal")
    expect(cases[1].textContent).toContain("Sortie saved")
    expect(cases[1].textContent).toContain("attendu : \"v2\"")
    expect(cases[1].textContent).toContain("obtenu : \"v1\"")
    expect(cases[2].textContent).toContain("Résultat simulé manquant pour l'étape triage")
    expect(cases[3].textContent).toContain("Arrêté avant l'étape pause")
    expect(document.body.textContent).toContain("1 réussi, 2 en échec, 1 partiel")
  })

  it("ne montre rien tant qu’aucun test n’a tourné sur cette définition", async () => {
    await shown(wireCard())
    expect(document.querySelector("[data-test-report]")).toBeNull()
  })

  it("relance exactement les cas gardés et montre le nouveau rapport", async () => {
    const fresh = { ...report, ran_at: "2026-12-12T19:05:00Z", passed: 4, failed: 0, partial: 0, cases: [report.cases[0]] }
    const fetchMock = vi.fn(async (_path: string, init?: RequestInit) => new Response(
      JSON.stringify(init?.method === "POST" ? fresh : wireCard(report)), { status: 200, headers: { "content-type": "application/json" } },
    ))
    vi.stubGlobal("fetch", fetchMock)
    const read = await getCard("card-notes")
    render(<ProposedDefinition offered={read!} answer={async () => {}} />)
    expect(document.body.textContent).toContain("1 réussi, 2 en échec, 1 partiel")
    fireEvent.click(screen.getByRole("button", { name: "Relancer les cas" }))
    await waitFor(() => expect(document.body.textContent).toContain("4 réussis, 0 en échec, 0 partiel"))
    const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST")!
    expect(post[0]).toBe("/api/v1/proposals/card-notes/test-cases")
    expect(JSON.parse(String(post[1]?.body))).toEqual({ rerun: true })
    expect(new Headers(post[1]?.headers).get("x-assistant-request")).toBe("1")
  })

  it("dit pourquoi une relance est refusée", async () => {
    const problem = { code: "no_kept_cases", status: 409, title: "x" }
    vi.stubGlobal("fetch", vi.fn(async (_path: string, init?: RequestInit) => init?.method === "POST"
      ? new Response(JSON.stringify(problem), { status: 409, headers: { "content-type": "application/problem+json" } })
      : new Response(JSON.stringify(wireCard(report)), { status: 200, headers: { "content-type": "application/json" } })))
    const read = await getCard("card-notes")
    render(<ProposedDefinition offered={read!} answer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Relancer les cas" }))
    await waitFor(() => expect(document.querySelector("[data-test-rerun-error]")?.textContent).toContain("redémarré"))
  })

  it("signale une clé de résultat simulé sans étape, sans en faire un échec", async () => {
    const warned = { ...report, passed: 1, failed: 0, partial: 0, cases: [{ ...report.cases[0], warnings: [{ code: "unused_fixture", path: "fixtures/triege" }] }] }
    await shown(wireCard(warned))
    expect(document.querySelector("[data-test-warning]")?.textContent).toContain("triege")
  })
})
