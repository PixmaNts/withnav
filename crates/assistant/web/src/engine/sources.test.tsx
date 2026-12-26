// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, sourceCard, sourceRightsCheck, type EngineCard, type EngineSource } from "./api"
import { cardDefinitions } from "./definition"
import { CardView } from "./cards"
import { EngineWorkflows } from "./workflows"

const definition = {
  lang: 1, kind: "source", id: "prices", description: "Lit le flux des prix",
  schedule: { expression: "*/5 * * * *", timezone: "UTC" },
  fetch: { url: "https://example.org/feed.json" },
  program: "rows = source['body']['items']\nrows[0]",
  event: {
    payload: {
      type: "object",
      properties: { id: { type: "string" }, amount: { type: "integer" } },
      required: ["id", "amount"],
    },
    id_field: "id",
  },
}

const sourceCardOf = (body: object = definition, added = ["net:https://example.org"]): EngineCard => ({
  id: "card-source", state: "pending", subject: { kind: "change", change_id: "change-source" },
  request: { target: { kind: "source", id: "source.prices" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] } },
  options: ["approve"], urgent: false, binding: "b".repeat(64), created_at: "2026-12-15T10:00:00Z", expires_at: "2099-12-15T11:00:00Z",
  change: {
    target_kind: "source", target_id: "source.prices", version: 1, proposed_hash: "a".repeat(64),
    rights_delta: { added, removed: [] }, affected_readers: [],
    sentence: "Lit le flux des prix : GET https://example.org/feed.json (toutes les 5 minutes (UTC))",
    schedule: "toutes les 5 minutes (UTC)", definition: JSON.stringify(body, null, 2),
  },
})

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe("a source change card", () => {
  it("shows its description, exact network access, schedule, program and event fields, and activates", () => {
    const answer = vi.fn(async () => {})
    const card = sourceCardOf()
    expect(sourceCard(cardDefinitions(card))).toMatchObject({ eventKind: "source.prices@1", schedule: "toutes les 5 minutes (UTC)" })
    expect(sourceRightsCheck(cardDefinitions(card)).kind).toBe("ok")
    expect(activatable(cardDefinitions(card))).toBe(true)
    render(<CardView card={card} onAnswer={answer} />)
    const section = screen.getByRole("region", { name: "Source HTTP" })
    expect(section.querySelector("[data-source-description]")!.textContent).toBe("Lit le flux des prix")
    expect(section.querySelector("[data-source-access]")!.textContent).toBe("Accès réseau : https://example.org/feed.json (lecture seule, GET)")
    expect(section.querySelector("[data-source-schedule]")!.textContent).toBe("Planification : toutes les 5 minutes (UTC)")
    expect(section.querySelector("[data-source-program]")!.textContent).toBe("rows = source['body']['items']\nrows[0]")
    expect(section.querySelector("[data-source-event]")!.textContent).toBe("source.prices@1")
    expect(section.querySelector('[data-source-field="id"]')!.textContent).toBe("id (string)")
    expect(section.querySelector('[data-source-field="amount"]')!.textContent).toBe("amount (integer)")
    fireEvent.click(screen.getByRole("button", { name: "Activer source.prices version 1" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-source" }), "approve")
  })

  it("refuses activation when the net right does not match the URL or the definition is unreadable", () => {
    expect(activatable(cardDefinitions(sourceCardOf(definition, ["net:https://other.example"])))).toBe(false)
    expect(activatable(cardDefinitions(sourceCardOf({ ...definition, program: "" })))).toBe(false)
    expect(sourceCard(cardDefinitions(sourceCardOf(definition)))?.fields).toEqual([
      { name: "id", text: "string", optional: false },
      { name: "amount", text: "integer", optional: false },
    ])
  })
})

const sources = (active = true): EngineSource[] => [
  {
    id: "source.prices", active_version: 1, generation: 1, state: active ? "active" : "stopped", health: "checked",
    last_success: "2026-12-15T10:05:00Z",
  },
  {
    id: "source.rates", active_version: 2, generation: 2, state: "active", health: "could_not_check",
    last_error: "program_failed", last_success: "2026-12-15T09:00:00Z", last_error_at: "2026-12-15T09:30:00Z",
  },
]

function stubPage(stopped: { value: boolean }, status = 200) {
  const calls: { path: string; body: string }[] = []
  vi.spyOn(window, "confirm").mockReturnValue(true)
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input)
    calls.push({ path, body: typeof init?.body === "string" ? init.body : "" })
    if (path.startsWith("/api/v1/workflows?")) return json({ items: [], watermark: 0 })
    if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
    if (path === "/api/v1/sources") return json({ sources: sources(!stopped.value) })
    if (path === "/api/v1/sources/source.prices/stop") {
      if (status === 200) { stopped.value = true; return json({ ...sources(false)[0], state: "stopped" }) }
      return new Response(JSON.stringify({ status: 409, title: "Conflict", code: "generation_changed" }), { status: 409, headers: { "content-type": "application/problem+json" } })
    }
    return new Response(null, { status: 404 })
  }))
  return calls
}

describe("the HTTP sources list", () => {
  it("shows health with its time and reason and stops an active source with its generation", async () => {
    const stopped = { value: false }
    const calls = stubPage(stopped)
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    const section = await waitFor(() => {
      const found = document.querySelector<HTMLElement>('[data-section="http-sources"]')
      expect(found?.textContent).toContain("source.prices")
      return found!
    })
    const prices = section.querySelector<HTMLElement>('[data-source-id="source.prices"]')!
    expect(prices.querySelector("[data-source-health]")!.textContent).toContain("Vérifiée")
    expect(prices.querySelector("[data-source-last-success]")!.getAttribute("datetime")).toBe("2026-12-15T10:05:00Z")
    const rates = section.querySelector<HTMLElement>('[data-source-id="source.rates"]')!
    expect(rates.querySelector("[data-source-health]")!.textContent).toContain("Vérification impossible : program_failed")
    expect(rates.querySelector("[data-source-health]")!.textContent).toContain("dernier échec :")
    expect(rates.querySelector("[data-source-last-error-at]")!.getAttribute("datetime")).toBe("2026-12-15T09:30:00Z")
    expect(rates.querySelector("[data-source-last-success]")!.getAttribute("datetime")).toBe("2026-12-15T09:00:00Z")
    expect(within(rates).getByRole("button", { name: "Arrêter" })).toBeTruthy()
    expect(prices.querySelector('[data-action="source-stop"]')!.getAttribute("data-source-generation")).toBe("1")

    fireEvent.click(within(prices).getByRole("button", { name: "Arrêter" }))
    await waitFor(() => expect(calls.some((c) => c.path === "/api/v1/sources/source.prices/stop")).toBe(true))
    const post = calls.find((c) => c.path === "/api/v1/sources/source.prices/stop")!
    expect(JSON.parse(post.body)).toEqual({ generation: 1 })
    await waitFor(() => expect(section.querySelector('[data-source-id="source.prices"]')!.textContent).toContain("Arrêtée"))
    expect(within(section.querySelector<HTMLElement>('[data-source-id="source.prices"]')!).queryByRole("button", { name: "Arrêter" })).toBeNull()
    expect(section.querySelector("[data-sources-note]")!.textContent).toContain("Source source.prices arrêtée.")
  })

  it("on a stale generation reloads the list and says so", async () => {
    const stopped = { value: false }
    const calls = stubPage(stopped, 409)
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    const prices = await waitFor(() => {
      const found = document.querySelector<HTMLElement>('[data-source-id="source.prices"]')
      expect(found).toBeTruthy()
      return found!
    })
    const reads = () => calls.filter((c) => c.path === "/api/v1/sources").length
    const before = reads()
    fireEvent.click(within(prices).getByRole("button", { name: "Arrêter" }))
    await waitFor(() => expect(document.querySelector("[data-sources-note]")!.textContent).toContain("changé de génération"))
    await waitFor(() => expect(reads()).toBe(before + 1))
    expect(calls.some((c) => c.path === "/api/v1/sources/source.prices/stop")).toBe(true)
  })
})
