// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { ConversationSettings, TimeZoneNote } from "./conversations"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []

const DEFAULTS = { review: "on", compaction_writer: "metacognition", chunk_tokens: 64000 }
const STATE = { revision: "absent", ...DEFAULTS, defaults: DEFAULTS, set: [], problems: [], chunk_tokens_min: 20000, metacognition_assigned: true, applies: "new_conversations" }

function serve(state: unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      path: new URL(String(input), "http://127.0.0.1:8711").pathname,
      body: init?.body ? JSON.parse(String(init.body)) : null,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
    }
    calls.push(call)
    const reply = route(call) ?? (call.method === "GET" ? { status: 200, body: state } : { status: 404, body: { code: "not_found" } })
    const ok = reply.status < 300
    return {
      ok, status: reply.status,
      headers: new Headers({ "content-type": ok ? "application/json" : "application/problem+json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const writes = () => calls.filter((call) => call.method !== "GET")
const open = async () => {
  render(<ConversationSettings onSignedOut={() => {}} onDirty={() => {}} />)
  await screen.findByLabelText(/Relecture des autorisations/)
}
const field = (label: RegExp) => screen.getByLabelText(label) as HTMLSelectElement & HTMLInputElement
const change = (label: RegExp, value: string) => fireEvent.change(field(label), { target: { value } })
const save = () => screen.getByRole("button", { name: /Enregistrer les conversations/ }) as HTMLButtonElement

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("conversation settings", () => {
  it("shows each default, says when a save applies and sends null for a setting left at its default", async () => {
    serve(STATE, (call) => (call.method === "PUT" ? { status: 200, body: { ...STATE, revision: "fnv:1", chunk_tokens: 32000, set: ["chunk_tokens"] } } : undefined))
    await open()
    expect(document.body.textContent).toContain("conversations ouvertes ou reprises après l’enregistrement")
    expect(document.body.textContent).toContain("64000")
    expect(save().disabled).toBe(true)
    change(/Taille des morceaux/, "32000")
    fireEvent.click(save())
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toEqual({ revision: "absent", review: null, compaction_writer: null, chunk_tokens: 32000, confirm_review: false })
    expect(writes()[0].headers["x-assistant-request"]).toBe("1")
    expect(await screen.findByText(/Enregistré\./)).toBeTruthy()
  })

  it("refuses to save a chunk size under the floor", async () => {
    serve(STATE)
    await open()
    change(/Taille des morceaux/, "19999")
    expect(field(/Taille des morceaux/).min).toBe("20000")
    expect(save().disabled).toBe(true)
    expect((await screen.findByRole("alert")).textContent).toContain("Au moins 20000")
  })

  it("warns about a lower value the file holds and still saves the other settings", async () => {
    serve({ ...STATE, chunk_tokens: 1, set: ["chunk_tokens"] }, (call) => (call.method === "PUT" ? { status: 200, body: STATE } : undefined))
    await open()
    expect(document.querySelector("[data-chunk-warning]")!.textContent).toContain("ne plus pouvoir être résumées")
    change(/Rédaction des résumés/, "session")
    fireEvent.click(save())
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toMatchObject({ compaction_writer: "session", chunk_tokens: 1 })
  })

  it("after a lost reply does not claim nothing was saved", async () => {
    serve(STATE, (call) => { if (call.method === "PUT") throw new TypeError("connection lost"); return undefined })
    await open()
    change(/Taille des morceaux/, "32000")
    fireEvent.click(save())
    expect((await screen.findByRole("alert")).textContent).toContain("Issue inconnue")
  })

  it("returns a set value to its default", async () => {
    serve({ ...STATE, revision: "fnv:2", compaction_writer: "session", set: ["compaction_writer"] }, (call) => (call.method === "PUT" ? { status: 200, body: STATE } : undefined))
    await open()
    expect(field(/Rédaction des résumés/).value).toBe("session")
    change(/Rédaction des résumés/, "")
    fireEvent.click(save())
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toMatchObject({ compaction_writer: null })
  })

  it.each([["off", /second avis/], ["on", /à votre place/]])("asks to confirm a change of the review to %s, saying what it changes", async (to, said) => {
    const from = { ...STATE, revision: "fnv:3", review: "shadow", set: ["review"] }
    serve(from, (call) => (call.method === "PUT" ? { status: 200, body: { ...STATE, review: to } } : undefined))
    await open()
    change(/Relecture des autorisations/, to)
    expect(save().disabled).toBe(true)
    const confirm = screen.getByRole("checkbox", { name: /Je confirme/ })
    expect(confirm.closest("[data-confirm-review]")!.textContent).toMatch(said)
    fireEvent.click(confirm)
    fireEvent.click(save())
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toMatchObject({ review: to, confirm_review: true })
  })

  it("says why the review has no effect without a metacognition model and links to Rôles", async () => {
    serve({ ...STATE, metacognition_assigned: false })
    await open()
    expect(document.body.textContent).toContain("Aucun modèle de métacognition")
    expect(screen.getByRole("link", { name: /Choisir dans Rôles/ }).getAttribute("href")).toBe("#administration/roles")
  })

  it("on a moved revision keeps the edit and offers to reload", async () => {
    serve(STATE, (call) => (call.method === "PUT" ? { status: 409, body: { code: "settings_changed" } } : undefined))
    await open()
    change(/Taille des morceaux/, "32000")
    fireEvent.click(save())
    expect(await screen.findByRole("button", { name: /Recharger/ })).toBeTruthy()
    expect(field(/Taille des morceaux/).value).toBe("32000")
  })
})

describe("the time zone note", () => {
  it("names the zone used and where", () => {
    render(<TimeZoneNote />)
    const text = document.body.textContent!
    for (const word of ["Europe/Paris", "UTC", "heures calmes", "résumé du matin", "planifi"]) expect(text).toContain(word)
  })
})
