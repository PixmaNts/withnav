// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { WebhookSetup } from "./webhook"

type Call = { method: string; path: string; body: unknown }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []
const TOKEN = "ab".repeat(32)

const NONE = { status: "unprovisioned", configured: false, listener_eligible: true, accepting: false }
const ACTIVE = {
  status: "accepting", configured: true, listener_eligible: true, accepting: true,
  webhook: { source: "webhook", kind: "webhook.wake@1", generation: 2, workflow: "relance", state: "active", approved: true, events: 3 },
}
const CREATED = { token: TOKEN, generation: 1, workflow: "relance", path: "/api/v1/events" }

function serve(state: () => unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      path: new URL(String(input), "http://127.0.0.1:8711").pathname,
      body: init?.body ? JSON.parse(String(init.body)) : null,
    }
    calls.push(call)
    const reply = route(call) ?? (call.method === "GET" ? { status: 200, body: state() } : { status: 404, body: { code: "not_found" } })
    const ok = reply.status < 300
    if (reply.status === 502) throw new TypeError("connection lost")
    return {
      ok, status: reply.status,
      headers: new Headers({ "content-type": ok ? "application/json" : "application/problem+json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const writes = () => calls.filter((call) => call.method !== "GET")
const open = async (said: RegExp) => {
  render(<WebhookSetup onSignedOut={() => {}} />)
  await screen.findByText(said)
}
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))
const workflow = (value: string) => fireEvent.change(screen.getByLabelText(/nouveau workflow/), { target: { value } })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("webhook source", () => {
  it("creates the source, shows the token once and how to call it, then forgets it", async () => {
    let state: unknown = NONE
    serve(() => state, (call) => {
      if (call.method !== "POST") return undefined
      state = ACTIVE
      return { status: 201, body: CREATED }
    })
    await open(/Aucune source/)
    workflow("relance")
    click(/Créer la source/)
    expect(await screen.findByText(TOKEN)).toBeTruthy()
    expect(writes()[0]).toMatchObject({ path: "/api/v1/sources/webhook", body: { workflow: "relance", replace: false } })
    const text = document.body.textContent!
    expect(text).toContain("ne sera plus affiché")
    expect(text).toContain(`${window.location.origin}/api/v1/events`)
    expect(text).toContain('"kind":"webhook.wake@1"')
    // The example command reads the token from a variable instead of repeating it.
    expect(document.querySelector("[data-webhook-example]")!.textContent).not.toContain(TOKEN)
    click(/J’ai copié le jeton/)
    expect(document.body.textContent).not.toContain(TOKEN)
  })

  it("replaces the token only after a confirmation, at the generation read, for a new workflow", async () => {
    serve(() => ACTIVE, (call) => (call.method === "POST" ? { status: 201, body: { ...CREATED, generation: 3, workflow: "suite" } } : undefined))
    await open(/génération 2/)
    workflow("suite")
    const replace = screen.getByRole("button", { name: /Remplacer le jeton/ }) as HTMLButtonElement
    expect(replace.disabled).toBe(true)
    expect(document.body.textContent).toContain("L’ancien jeton")
    fireEvent.click(screen.getByRole("checkbox", { name: /Je confirme le remplacement/ }))
    fireEvent.click(replace)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toEqual({ workflow: "suite", replace: true, generation: 2 })
  })

  it("stops the source at the generation read", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true)
    serve(() => ACTIVE, (call) => (call.method === "POST" ? { status: 200, body: ACTIVE } : undefined))
    await open(/génération 2/)
    click(/Arrêter la source/)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0]).toMatchObject({ path: "/api/v1/sources/webhook/stop", body: { generation: 2 } })
  })

  it("says why events are not received on this server and what changes it", async () => {
    serve(() => ({ ...NONE, listener_eligible: false }))
    await open(/Aucune source/)
    const text = document.body.textContent!
    expect(text).toContain("n’est pas servie")
    expect(text).toContain("--public-origin")
    expect(text).toContain("Adresse publique")
  })

  it("after a lost reply says the token may exist, reads the state again and offers a replacement", async () => {
    let state: unknown = NONE
    serve(() => state, (call) => {
      if (call.method !== "POST") return undefined
      state = ACTIVE
      return { status: 502 }
    })
    await open(/Aucune source/)
    workflow("relance")
    click(/Créer la source/)
    expect((await screen.findByRole("alert")).textContent).toContain("Issue inconnue")
    expect(await screen.findByText(/génération 2/)).toBeTruthy()
    expect(screen.getByRole("button", { name: /Remplacer le jeton/ })).toBeTruthy()
    expect((screen.getByLabelText(/nouveau workflow/) as HTMLInputElement).value).toBe("relance")
    expect(document.body.textContent).not.toContain("Rien n’a été fait")
  })

  it("says a stopped source comes back only with a new workflow and its approval", async () => {
    serve(() => ({ ...ACTIVE, status: "stopped", accepting: false, webhook: { ...ACTIVE.webhook, state: "stopped" } }))
    await open(/Source arrêtée/)
    expect(document.querySelector("[data-webhook-status]")!.textContent).toMatch(/nouveau workflow.*approu/)
  })

  it.each([["workflow_exists", /existe déjà/], ["generation_changed", /changé/]])("explains %s and keeps the entry", async (code, said) => {
    serve(() => NONE, (call) => (call.method === "POST" ? { status: 409, body: { code } } : undefined))
    await open(/Aucune source/)
    workflow("relance")
    click(/Créer la source/)
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
    expect((screen.getByLabelText(/nouveau workflow/) as HTMLInputElement).value).toBe("relance")
  })
})
