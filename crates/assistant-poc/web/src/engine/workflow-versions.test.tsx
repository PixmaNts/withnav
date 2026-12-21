// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { WorkflowVersions } from "./workflow-versions"

type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
let calls: Call[] = []

const HASH = (c: string) => c.repeat(64)
const VERSIONS = {
  active_version: 3,
  items: [
    { version: 4, hash: HASH("d"), base_version: 3, active: false, sentence: "Quand demo.reading@1 arrive : écrit morning = x < 9.", state: "pending", card_id: "card-4", created_at: "2026-12-16T09:00:00Z" },
    { version: 3, hash: HASH("c"), base_version: 2, active: true, sentence: "Quand demo.reading@1 arrive : écrit morning = x < 10.", state: "approved", card_id: "card-3" },
    { version: 2, hash: HASH("b"), base_version: 1, active: false, sentence: "Quand demo.reading@1 arrive : écrit morning = x < 11.", state: "refused", card_id: "card-2" },
    { version: 1, hash: HASH("a"), active: false, sentence: "Quand demo.reading@1 arrive : écrit morning = x < 12.", state: "approved", card_id: "card-1" },
  ],
}
const CARD = {
  id: "card-5", state: "pending", subject: { kind: "change", change_id: "change-5" }, request: {}, options: ["approve"], urgent: false,
  binding: HASH("e"), created_at: "2026-12-16T09:00:00Z", expires_at: "2026-12-16T10:00:00Z",
  change: { target_kind: "workflow", target_id: "matin", version: 5, base_version: 3, proposed_hash: HASH("a"), affected_readers: [], sentence: "s", definition: "{}" },
}

type Reply = { status: number; body?: unknown; problem?: string; errors?: unknown[] }
function serve(rollback: (c: Call) => Reply, versions: () => unknown = () => VERSIONS) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const call: Call = { method: init?.method ?? "GET", path: url.pathname, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(call)
    const reply: Reply = call.method === "POST" ? rollback(call) : { status: 200, body: versions() }
    if (reply.problem) {
      return new Response(JSON.stringify({ status: reply.status, title: "x", code: reply.problem, ...(reply.errors ? { errors: reply.errors } : {}) }),
        { status: reply.status, headers: { "content-type": "application/problem+json" } })
    }
    return new Response(JSON.stringify(reply.body), { status: reply.status, headers: { "content-type": "application/json" } })
  }))
}

const row = (version: number) => document.querySelector<HTMLElement>(`[data-version="${version}"]`)!
const rollbackButton = (version: number) => document.querySelector<HTMLButtonElement>(`[data-rollback-version="${version}"]`)
const note = () => document.querySelector<HTMLElement>("[data-versions-note]")

async function shown(onSignedOut = () => {}) {
  render(<WorkflowVersions id="matin" activeVersion={3} onSignedOut={onSignedOut} />)
  await waitFor(() => expect(row(3)).toBeTruthy())
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a workflow's version history", () => {
  it("lists every version newest first, marks the active one and offers a return to the others only", async () => {
    serve(() => ({ status: 500, problem: "internal" }))
    await shown()
    expect(calls[0].path).toBe("/api/v1/workflows/matin/versions")
    expect([...document.querySelectorAll("[data-version]")].map((li) => li.getAttribute("data-version"))).toEqual(["4", "3", "2", "1"])
    expect(row(3).getAttribute("data-active")).toBe("true")
    expect(within(row(3)).getByText("Version active")).toBeTruthy()
    expect(row(3).textContent).toContain("cccccccc")
    expect(row(3).textContent).toContain("sur la v2")
    expect(row(3).textContent).toContain("x < 10")
    expect(row(4).textContent).toContain("Proposition en attente de votre réponse")
    expect(row(2).textContent).toContain("Refusée")
    expect(row(1).textContent).not.toContain("sur la v")
    expect(rollbackButton(3)).toBeNull()
    for (const version of [4, 2, 1]) expect(rollbackButton(version)!.textContent).toContain("Revenir à cette version")
    expect(screen.getByRole("button", { name: "Revenir à cette version (version 1)" })).toBeTruthy()
  })

  it("proposes the return with the CSRF header, says nothing is active yet and reads the list again", async () => {
    serve(() => ({ status: 200, body: CARD }))
    await shown()
    fireEvent.click(rollbackButton(1)!)
    await waitFor(() => expect(note()!.getAttribute("data-versions-note")).toBe("proposed"))
    const post = calls.find((c) => c.method === "POST")!
    expect(post.path).toBe("/api/v1/workflows/matin/rollback")
    expect(JSON.parse(post.body!)).toEqual({ version: 1 })
    expect(post.headers["x-assistant-request"]).toBe("1")
    expect(note()!.textContent).toContain("Retour à la version 1 proposé comme version 5 : rien n’est activé")
    expect(within(note()!).getByRole("link", { name: "Ouvrir Aujourd’hui" }).getAttribute("href")).toBe("#aujourdhui")
    await waitFor(() => expect(calls.filter((c) => c.method === "GET").length).toBe(2))
  })

  it.each([
    [409, "already_active", undefined, "est déjà la version active"],
    [404, "unknown_version", undefined, "n’existe pas pour ce workflow"],
    [404, "not_found", undefined, "Ce workflow n’existe plus"],
    [422, "invalid", [{ code: "unknown_persona", path: "/persona", message: "no persona" }], "n’est plus valide avec ce que l’assistant propose aujourd’hui (unknown_persona : no persona)"],
  ])("says in French what a %i %s refusal means, and that nothing was stored", async (status, problem, errors, words) => {
    serve(() => ({ status, problem, errors }))
    await shown()
    fireEvent.click(rollbackButton(2)!)
    await waitFor(() => expect(note()!.getAttribute("data-versions-note")).toBe("refused"))
    expect(note()!.textContent).toContain(words)
    expect(note()!.className).toContain("text-destructive")
    expect(within(note()!).queryByRole("link")).toBeNull()
  })

  it("sends one request per click and never again after a lost answer", async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => { release = resolve })
    calls = []
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const method = init?.method ?? "GET"
      calls.push({ method, path: new URL(String(input), "http://x").pathname, headers: {}, body: null })
      if (method === "POST") { await gate; throw new TypeError("network") }
      return new Response(JSON.stringify(VERSIONS), { status: 200, headers: { "content-type": "application/json" } })
    }))
    await shown()
    fireEvent.click(rollbackButton(1)!)
    fireEvent.click(rollbackButton(1)!)
    fireEvent.click(rollbackButton(2)!)
    release()
    await waitFor(() => expect(note()!.getAttribute("data-versions-note")).toBe("refused"))
    expect(calls.filter((c) => c.method === "POST").length).toBe(1)
    expect(note()!.textContent).toContain("on ne sait pas si la proposition a été créée")
  })

  it("reports an unreadable or missing history instead of inventing one, and a 401 signs out", async () => {
    serve(() => ({ status: 500, problem: "internal" }), () => ({ items: "nope" }))
    render(<WorkflowVersions id="matin" activeVersion={3} onSignedOut={() => {}} />)
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Lecture des versions échouée"))
    cleanup()
    const out = vi.fn()
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ status: 401, title: "x", code: "unauthenticated" }), { status: 401, headers: { "content-type": "application/problem+json" } })))
    render(<WorkflowVersions id="matin" onSignedOut={out} />)
    await waitFor(() => expect(out).toHaveBeenCalled())
  })
})
