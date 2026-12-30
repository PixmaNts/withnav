// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"
import type { AdminPassword } from "../admin-api"
import { SignInScreen } from "./sign-in"
import { disconnected } from "../api"

type Call = { method: string; path: string; headers: Record<string, string>; body: unknown }
type Reply = { status: number; body?: unknown; code?: string; errors?: unknown[] }
let calls: Call[] = []

const STATE = { revision: "sha256:1", catalogue: { providers: {}, models: [] }, assignments: { default_agent: "bosco", agents: {}, layers: {} }, credentials: {}, used_by: {}, gone: [], workflow_decision_default: "" }
const OFF: AdminPassword = { on: false, allowed_here: true, current_password_needed: false, replace_seconds_left: null }
const ON = { on: true, allowed_here: true, current_password_needed: true, replace_seconds_left: null }
const RIGHT = { ...ON, current_password_needed: false, replace_seconds_left: 480 }
const OIDC = { configured: false, linked: false, issuer: null, client_id: null, name: null, problem: null, allowed_here: true, callback: null }
const NEW = "four words in here"

function serve(password: () => unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = { method: init?.method ?? "GET", path: new URL(String(input), "http://127.0.0.1:8711").pathname, headers: Object.fromEntries(new Headers(init?.headers).entries()), body: init?.body ? JSON.parse(String(init.body)) : undefined }
    calls.push(call)
    const reply = route(call) ?? (call.path === "/api/v1/admin" ? { status: 200, body: STATE }
      : call.path === "/api/v1/admin/sign-in" ? { status: 200, body: { password: password(), oidc: { ...OIDC, allowed_here: false } } } : { status: 404, code: "not_found" })
    if (reply.status === 0) throw new TypeError("connection lost")
    if (reply.status === 204) return new Response(null, { status: 204 })
    return new Response(JSON.stringify(reply.code ? { code: reply.code, errors: reply.errors ?? [] } : reply.body), { status: reply.status, headers: { "content-type": reply.code ? "application/problem+json" : "application/json" } })
  }))
}
const signedOut = vi.fn()
disconnected.subscribe(signedOut)
const writes = () => calls.filter((call) => call.method !== "GET")
const open = async () => {
  location.hash = "#administration/connexion"
  render(<Admin />)
  await screen.findByRole("heading", { level: 1, name: "Connexion" })
  await screen.findByRole("heading", { level: 2, name: "E-mail et mot de passe" })
}
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }))

beforeEach(() => { Element.prototype.getAnimations ??= () => []; Element.prototype.scrollIntoView ??= () => {} })
afterEach(() => { cleanup(); vi.unstubAllGlobals(); signedOut.mockReset(); location.hash = ""; vi.useRealTimers() })

describe("Administration › Connexion", () => {
  it("turns the password on, forgets what was typed and says it is on", async () => {
    let password = OFF
    serve(() => password, (call) => {
      if (call.method !== "PUT") return undefined
      password = RIGHT
      return { status: 200, body: { disconnected: 0, links_cancelled: 0 } }
    })
    await open()
    // The password and the identity provider each say theirs.
    expect(screen.getAllByText("Désactivé")).toHaveLength(2)
    expect((screen.getByLabelText("E-mail") as HTMLInputElement).autocomplete).toBe("username")
    expect((screen.getByLabelText("Mot de passe") as HTMLInputElement).autocomplete).toBe("new-password")
    expect(screen.queryByLabelText("Mot de passe actuel")).toBeNull()
    type("E-mail", "owner@example.org")
    type("Mot de passe", NEW)
    click("Activer")
    expect(await screen.findByText("Activé")).toBeTruthy()
    expect(writes()[0]).toMatchObject({ method: "PUT", path: "/api/v1/admin/sign-in/password", body: { email: "owner@example.org", password: NEW } })
    expect(writes()[0].headers["x-bosco-request"]).toBe("1")
    expect(screen.getByText(/peut maintenant se connecter/).getAttribute("role")).toBe("status")
    expect(document.body.innerHTML).not.toContain(NEW)
    expect(document.body.innerHTML).not.toContain("owner@example.org")
  })

  it("names what is wrong beside its field, before and after sending", async () => {
    serve(() => OFF, (call) => (call.method === "PUT" ? { status: 422, code: "invalid", errors: [{ path: "/email", code: "email", message: "x" }, { path: "/password", code: "too_long", message: "x" }] } : undefined))
    await open()
    click("Activer")
    expect(screen.getAllByRole("alert").map((p) => p.textContent)).toEqual(["Saisissez une adresse e-mail.", "12 caractères au moins."])
    expect(document.activeElement).toBe(screen.getByLabelText("E-mail"))
    type("E-mail", "owner")
    type("Mot de passe", "x".repeat(2000))
    expect(writes()).toHaveLength(0)
    click("Activer")
    await waitFor(() => expect(screen.getAllByRole("alert").map((p) => p.textContent)).toEqual(["Cette adresse e-mail n’est pas valable.", "Ce mot de passe est trop long : 1 024 octets au plus."]))
  })

  it("refuses plain http from its own address, even when the server allows it, and says what to do", async () => {
    serve(() => OFF)
    render(<SignInScreen address={new URL("http://bosco.example/")} />)
    await screen.findAllByText("Désactivé")
    expect(document.body.textContent).toMatch(/http simple.*en clair.*https.*--public-origin.*Tailscale/)
    expect(document.querySelector("input")).toBeNull()
  })

  it("says which address to use, and what a proxy forwards, when the server refuses this one", async () => {
    serve(() => ({ ...OFF, allowed_here: false }))
    await open()
    expect(document.body.textContent).toMatch(/adresse déclarée.*--public-origin.*Host.*X-Forwarded-Proto/)
    expect(screen.queryByLabelText("Mot de passe")).toBeNull()
  })

  it("changes the password with the current one, and says who was disconnected", async () => {
    serve(() => ON, (call) => (call.method === "PUT" ? { status: 200, body: { disconnected: 2, links_cancelled: 1 } } : undefined))
    await open()
    expect(document.body.textContent).toMatch(/déconnecte les autres/)
    expect((screen.getByLabelText("Mot de passe actuel") as HTMLInputElement).autocomplete).toBe("current-password")
    type("Mot de passe actuel", "the current one")
    type("Nouveau mot de passe", NEW)
    click("Changer le mot de passe")
    expect((await screen.findByText(/2 appareils déconnectés/)).getAttribute("role")).toBe("status")
    // An e-mail left empty stays as it is.
    expect(writes()[0].body).toEqual({ password: NEW, current_password: "the current one" })
  })

  it("says how long a link of the terminal lets it do without the current password", async () => {
    serve(() => RIGHT)
    await open()
    expect(screen.queryByLabelText("Mot de passe actuel")).toBeNull()
    expect(document.body.textContent).toMatch(/lien du terminal.*une seule fois.*Il vous reste 8 minutes/)
  })

  it("asks for the current password once the time is over, keeps what was typed and says what to do", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    serve(() => ({ ...RIGHT, replace_seconds_left: 50 }))
    await open()
    expect(document.body.textContent).toMatch(/Il vous reste moins d’une minute/)
    type("Nouveau mot de passe", NEW)
    await act(() => vi.advanceTimersByTimeAsync(51_000))
    expect(screen.getByLabelText("Mot de passe actuel")).toBeTruthy()
    expect((screen.getByLabelText("Nouveau mot de passe") as HTMLInputElement).value).toBe(NEW)
    expect(document.body.textContent).toMatch(/oublié.*bosco pair.*dix minutes/)
  })

  it("asks for the current password when the server says the right is over first", async () => {
    let password: unknown = RIGHT
    serve(() => password, (call) => {
      if (call.method !== "PUT") return undefined
      password = ON
      return { status: 422, code: "invalid", errors: [{ path: "/current_password", code: "required", message: "x" }] }
    })
    await open()
    type("Nouveau mot de passe", NEW)
    click("Changer le mot de passe")
    expect(await screen.findByLabelText("Mot de passe actuel")).toBeTruthy()
    expect(screen.getByText("Saisissez le mot de passe actuel.")).toBeTruthy()
    expect((screen.getByLabelText("Nouveau mot de passe") as HTMLInputElement).value).toBe(NEW)
  })

  it("sends once however fast the form is submitted twice", async () => {
    serve(() => ON, (call) => (call.method === "GET" ? undefined : { status: 200, body: { disconnected: 0, links_cancelled: 0 } }))
    await open()
    type("Mot de passe actuel", "the current one")
    type("Nouveau mot de passe", NEW)
    const form = screen.getByRole("form", { name: "Changer le mot de passe" })
    // In one batch: no render comes between the two.
    await act(async () => { fireEvent.submit(form); fireEvent.submit(form) })
    expect(writes()).toHaveLength(1)
    click("Désactiver")
    type("Mot de passe actuel, pour désactiver", "the current one")
    const off = screen.getByRole("form", { name: "Désactiver le mot de passe" })
    await act(async () => { fireEvent.submit(off); fireEvent.submit(off) })
    expect(writes()).toHaveLength(2)
  })

  it.each([
    ["wrong_current_password", 403, /Mot de passe actuel incorrect/],
    ["rate_limited", 429, /Trop d’essais/],
    ["busy", 503, /occupé/],
    ["account_changed", 409, /changé ailleurs/],
  ])("says why a change is refused: %s", async (code, status, said) => {
    serve(() => ON, (call) => (call.method === "PUT" ? { status, code } : undefined))
    await open()
    type("Mot de passe actuel", "not the one")
    type("Nouveau mot de passe", NEW)
    click("Changer le mot de passe")
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
  })

  it.each([
    ["account_changed", 409, "Le compte a changé ailleurs entre-temps. Rien n’a été enregistré : vérifiez l’état ci-dessous.", 2],
    ["plain_http", 403, "Refusé : Bosco ne prend pas de mot de passe à cette adresse. Rien n’a changé.", 1],
    ["brand_new", 409, /^Refusé : /, 1],
  ])("says exactly what became of a refused change: %s", async (code, status, said, reads) => {
    serve(() => ON, (call) => (call.method === "PUT" ? { status, code } : undefined))
    await open()
    type("Mot de passe actuel", "not the one")
    type("Nouveau mot de passe", NEW)
    click("Changer le mot de passe")
    const alert = (await screen.findByRole("alert")).textContent!
    if (typeof said === "string") expect(alert).toBe(said)
    else expect(alert).toMatch(said)
    expect(calls.filter((call) => call.path === "/api/v1/admin/sign-in" && call.method === "GET")).toHaveLength(reads)
  })

  it("turns the password off only after a confirmation that says what stays", async () => {
    let password: unknown = ON
    serve(() => password, (call) => { if (call.method !== "POST") return undefined; password = OFF; return { status: 204 } })
    await open()
    click("Désactiver")
    expect(writes()).toHaveLength(0)
    expect(document.body.textContent).toMatch(/appareils connectés le restent.*lien/)
    click("Garder")
    expect(screen.queryByRole("button", { name: "Oui, désactiver" })).toBeNull()
    click("Désactiver")
    type("Mot de passe actuel, pour désactiver", "the current one")
    click("Oui, désactiver")
    expect(await screen.findAllByText("Désactivé")).toBeTruthy()
    expect(writes()[0]).toMatchObject({ method: "POST", path: "/api/v1/admin/sign-in/password/off", body: { current_password: "the current one" } })
  })

  it("at a public plain http address, never asks for the current password", async () => {
    serve(() => ({ ...ON, allowed_here: false }))
    await open()
    expect(document.body.textContent).toMatch(/ne sert pas à cette adresse/)
    expect(document.querySelector("input[type=password]")).toBeNull()
    expect(screen.queryByRole("button", { name: "Désactiver" })).toBeNull()
    expect(document.body.textContent).toMatch(/lien du terminal/)
  })

  it("says that a lost reply leaves the outcome unknown", async () => {
    serve(() => OFF, (call) => (call.method === "PUT" ? { status: 0 } : undefined))
    await open()
    type("E-mail", "owner@example.org")
    type("Mot de passe", NEW)
    click("Activer")
    expect((await screen.findByRole("alert")).textContent).toMatch(/Issue inconnue/)
    expect(calls.filter((call) => call.path === "/api/v1/admin/sign-in").length).toBeGreaterThan(1)
  })

  it("signs out when this browser is no longer connected", async () => {
    let gone = false
    serve(() => ON, (call) => (gone && call.path.startsWith("/api/v1/admin/sign-in") ? { status: 401, code: "unauthenticated" } : undefined))
    await open()
    gone = true
    type("Mot de passe actuel", "the current one")
    type("Nouveau mot de passe", NEW)
    await act(async () => click("Changer le mot de passe"))
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })
})
