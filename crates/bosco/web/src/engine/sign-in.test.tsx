// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

/** The screen of a browser that is not signed in, through the whole page: which ways it offers, and the password. */
type Call = { method: string; path: string; body: string | null; headers: Record<string, string> }
type Reply = { status: number; body?: unknown; code?: string; retryAfter?: number }
let calls: Call[] = []

const LINK = { kind: "link" }
const PASSWORD = { kind: "password" }
const PAIRING = "Appairer ce navigateur"

/** A reply of status 0 is a lost connection, and of -1 no answer at all until the page gives up. */
function serve(ways: () => Reply | Promise<Reply>, signIn: () => Reply | Promise<Reply> = () => ({ status: 401, code: "unauthenticated" }), others: (path: string) => Reply = () => ({ status: 401, code: "unauthenticated" })) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = { method: init?.method ?? "GET", path: new URL(String(input), "http://127.0.0.1:8711").pathname, body: typeof init?.body === "string" ? init.body : null, headers: Object.fromEntries(new Headers(init?.headers).entries()) }
    calls.push(call)
    const reply = call.path === "/api/v1/sign-in" ? await ways() : call.path === "/api/v1/sign-in/password" ? await signIn() : others(call.path)
    if (reply.status === 0) throw new TypeError("connection lost")
    if (reply.status === 204) return new Response(null, { status: 204 })
    if (reply.status === -1) return new Promise<Response>((_, refuse) => init?.signal?.addEventListener("abort", () => refuse(new DOMException("aborted", "AbortError"))))
    const headers = new Headers({ "content-type": reply.code ? "application/problem+json" : "application/json" })
    if (reply.retryAfter) headers.set("retry-after", String(reply.retryAfter))
    return new Response(JSON.stringify(reply.code ? { status: reply.status, title: "x", code: reply.code } : reply.body), { status: reply.status, headers })
  }))
}
const both = () => ({ status: 200, body: { ways: [LINK, PASSWORD] } })
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash = "") {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const email = () => screen.getByLabelText("E-mail") as HTMLInputElement
const password = () => screen.getByLabelText("Mot de passe") as HTMLInputElement
const submit = () => fireEvent.click(screen.getByRole("button", { name: "Se connecter" }))
const fill = (mail = "owner@example.org", secret = "four words in here") => {
  fireEvent.change(email(), { target: { value: mail } })
  fireEvent.change(password(), { target: { value: secret } })
}

beforeEach(() => { location.hash = "" })
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

describe("signing in", () => {
  it("shows the pairing screen alone while only the link is open", async () => {
    serve(() => ({ status: 200, body: { ways: [LINK] } }))
    await open()
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
    expect(screen.queryByLabelText("Mot de passe")).toBeNull()
    expect(document.body.textContent).not.toMatch(/mot de passe|réessayer/i)
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["GET /api/v1/session", "GET /api/v1/sign-in"])
  })

  it("shows neither screen before it knows which ways are open", async () => {
    let answer = (_: Reply) => {}
    serve(() => new Promise<Reply>((resolve) => { answer = resolve }))
    await open()
    expect(screen.queryByRole("heading")).toBeNull()
    expect(screen.getByRole("status", { name: "Connexion au serveur" })).toBeTruthy()
    answer(both())
    expect(await screen.findByRole("heading", { level: 1, name: "Se connecter" })).toBeTruthy()
    expect(screen.queryByRole("heading", { name: PAIRING })).toBeNull()
  })

  it("ignores a way it does not know", async () => {
    serve(() => ({ status: 200, body: { ways: [LINK, { kind: "later" }] } }))
    await open()
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
  })

  it("keeps the link when the ways cannot be read, and offers to ask again", async () => {
    let down = true
    serve(() => (down ? { status: 500, code: "internal" } : both()))
    await open()
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
    down = false
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }))
    expect(await screen.findByLabelText("Mot de passe")).toBeTruthy()
  })

  it("lets a password manager fill the form, and shows the password on demand", async () => {
    serve(both)
    await open()
    expect(email().type).toBe("email")
    expect(email().autocomplete).toBe("username")
    expect(password().type).toBe("password")
    expect(password().autocomplete).toBe("current-password")
    expect(password().form).toBe(email().form)
    const show = screen.getByRole("button", { name: "Afficher le mot de passe" })
    expect(show.getAttribute("aria-pressed")).toBe("false")
    fireEvent.click(show)
    expect(password().type).toBe("text")
    expect(show.getAttribute("aria-pressed")).toBe("true")
    expect(calls.some((c) => c.method === "POST")).toBe(false)
  })

  it("sends the form once, exactly as typed, then opens the page", async () => {
    let finish = (_: Reply) => {}
    serve(both, () => new Promise<Reply>((resolve) => { finish = resolve }))
    const done = vi.fn()
    const { PairingPrompt } = await import("./app")
    render(<PairingPrompt problem={null} reopen={done} />)
    await settle()
    fill("owner@example.org", " spaces kept ")
    submit()
    fireEvent.submit(email().form!)
    await settle()
    const sent = calls.filter((c) => c.method === "POST")
    expect(sent).toHaveLength(1)
    expect(sent[0].path).toBe("/api/v1/sign-in/password")
    expect(JSON.parse(sent[0].body!)).toEqual({ email: "owner@example.org", password: " spaces kept " })
    expect(done).not.toHaveBeenCalled()
    finish({ status: 204 })
    await waitFor(() => expect(done).toHaveBeenCalledTimes(1))
  })

  it("asks for what is missing beside its field, and sends nothing", async () => {
    serve(both)
    await open()
    submit()
    expect(email().getAttribute("aria-invalid")).toBe("true")
    expect(document.getElementById(email().getAttribute("aria-describedby")!)!.textContent).toBe("Saisissez votre e-mail.")
    expect(document.activeElement).toBe(email())
    expect(screen.getAllByRole("alert")).toHaveLength(2)
    expect(calls.some((c) => c.method === "POST")).toBe(false)
    fireEvent.change(email(), { target: { value: "owner@example.org" } })
    expect(email().getAttribute("aria-invalid")).toBeNull()
  })

  it.each([
    [{ status: 401, code: "unauthenticated" }, /E-mail ou mot de passe incorrect/],
    [{ status: 429, code: "rate_limited", retryAfter: 5 }, /Trop d’essais.*5 s/],
    [{ status: 503, code: "busy", retryAfter: 5 }, /occupé.*5 s/],
    [{ status: 0 }, /ne répond pas/],
    [{ status: 500, code: "internal" }, /internal/],
  ] as [Reply, RegExp][])("announces a refusal and keeps what was typed (%o)", async (reply, said) => {
    serve(both, () => reply)
    await open()
    fill()
    submit()
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
    expect(email().value).toBe("owner@example.org")
    await waitFor(() => expect(document.activeElement).toBe(password()))
    expect((screen.getByRole("button", { name: "Se connecter" }) as HTMLButtonElement).disabled).toBe(false)
  })

  it("asks again which ways are open when the password was turned off meanwhile", async () => {
    let ways = both()
    serve(() => ways, () => { ways = { status: 200, body: { ways: [LINK] } }; return { status: 404, code: "not_found" } })
    await open()
    fill()
    submit()
    expect(await screen.findByRole("heading", { name: PAIRING })).toBeTruthy()
  })

  it("is not left waiting when the password is on again by the time it asks", async () => {
    serve(both, () => ({ status: 404, code: "not_found" }))
    await open()
    fill()
    submit()
    expect((await screen.findByRole("alert")).textContent).toMatch(/Réessayez/)
    await settle()
    const button = screen.getByRole("button", { name: "Se connecter" }) as HTMLButtonElement
    expect(button.disabled).toBe(false)
    submit()
    await settle()
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(2)
  })

  it.each(["http://bosco.example/", "http://203.0.113.5:8711/"])("at %s, never shows the form even when the server offers it, and says why", async (address) => {
    serve(both)
    const { PairingPrompt } = await import("./sign-in")
    render(<PairingPrompt problem={null} address={new URL(address)} />)
    await settle()
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
    expect(document.querySelector("input")).toBeNull()
    expect(screen.getByRole("note").textContent).toMatch(/http simple.*en clair.*https/)
  })

  it.each([["the session", "/api/v1/session"], ["the ways", "/api/v1/sign-in"], ["the link's exchange", "/api/v1/pair/exchange"]])("does not wait for ever for %s", async (_, silent) => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    let hung = true
    const quiet = (path: string): Reply => (hung && path === silent ? { status: -1 } : { status: 401, code: "unauthenticated" })
    serve(() => (quiet("/api/v1/sign-in").status === -1 ? { status: -1 } : both()), undefined, quiet)
    await open(silent.endsWith("exchange") ? "pair=slow" : "")
    expect(screen.queryByRole("heading")).toBeNull()
    await act(() => vi.advanceTimersByTimeAsync(9000))
    if (silent.endsWith("exchange")) {
      expect(screen.getByText(/L’appairage a échoué/)).toBeTruthy()
      return
    }
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
    expect(screen.getByRole("button", { name: "Réessayer" })).toBeTruthy()
    hung = false
  })

  it("starts over from the session when that is what did not answer", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    serve(both, undefined, () => ({ status: -1 }))
    const { probe } = await import("./api")
    const { PairingPrompt } = await import("./sign-in")
    const found = probe()
    await vi.advanceTimersByTimeAsync(9000)
    expect(await found).toEqual({ kind: "engine", paired: false })
    const reopen = vi.fn()
    render(<PairingPrompt problem={null} reopen={reopen} />)
    fireEvent.click(await screen.findByRole("button", { name: "Réessayer" }))
    expect(reopen).toHaveBeenCalledTimes(1)
  })

  it("keeps the link at hand, and says how to replace a forgotten password", async () => {
    serve(both)
    await open()
    const link = screen.getByText("Se connecter avec un lien").closest("details")!
    expect(link.open).toBe(false)
    expect(link.textContent).toMatch(/bosco pair --url http:\/\/localhost/)
    const forgotten = screen.getByText("Mot de passe oublié ?").closest("details")!
    expect(forgotten.textContent).toMatch(/bosco pair --url http:\/\/localhost/)
    // The guide's installation puts the program out of the PATH and the home where `--home` names it.
    expect(forgotten.textContent).toContain("~/bosco-home/bin/current/bosco --home ~/bosco-home pair")
    expect(forgotten.textContent).toMatch(/dix minutes.*Administration › Connexion.*sans donner l’ancien/)
  })

  it("says that a link was refused above the form", async () => {
    serve(both)
    await open("pair=spent")
    expect(screen.getByText(/expiré ou a déjà servi/)).toBeTruthy()
    expect(password()).toBeTruthy()
  })
})

describe("signing in at the identity provider", () => {
  const OIDC = { kind: "oidc", name: "Authelia" }
  const open_ = (ways: unknown[]) => () => ({ status: 200, body: { ways } })
  const leave = vi.fn()
  const prompt = async () => {
    const { PairingPrompt } = await import("./app")
    render(<PairingPrompt problem={null} leave={leave} />)
    await settle()
  }
  const provider = (start: () => Reply): ((path: string) => Reply) => (path) => (path === "/api/v1/sign-in/oidc" ? start() : { status: 401, code: "unauthenticated" })
  beforeEach(() => { leave.mockReset(); vi.resetModules() })

  it("offers the provider by its name, without the password when that one is off", async () => {
    serve(open_([LINK, OIDC]), undefined, provider(() => ({ status: 200, body: { location: "https://auth.example/authorize" } })))
    await prompt()
    expect(screen.getByRole("heading", { level: 1, name: "Se connecter" })).toBeTruthy()
    expect(screen.queryByLabelText("Mot de passe")).toBeNull()
    expect(document.body.textContent).not.toMatch(/mot de passe/i)
    expect(screen.getByText("Se connecter avec un lien").closest("details")!.open).toBe(false)
    fireEvent.click(screen.getByRole("button", { name: "Se connecter avec Authelia" }))
    await waitFor(() => expect(leave).toHaveBeenCalledWith("https://auth.example/authorize"))
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(1)
  })

  it("has a name of its own without one, beside the password form", async () => {
    serve(open_([LINK, PASSWORD, { kind: "oidc" }]))
    await prompt()
    expect(password()).toBeTruthy()
    expect(screen.getByRole("button", { name: "Se connecter avec votre fournisseur" })).toBeTruthy()
  })

  it.each([
    [{ status: 502, code: "provider_unreachable" }, /Le fournisseur ne répond pas/],
    [{ status: 502, code: "provider_invalid" }, /Le fournisseur a répondu autre chose/],
    [{ status: 429, code: "rate_limited", retryAfter: 7 }, /Trop d’essais.*7 s/],
    [{ status: 0 }, /Le serveur ne répond pas/],
  ] as [Reply, RegExp][])("says why it could not go there, and can try again (%o)", async (reply, said) => {
    serve(open_([LINK, OIDC]), undefined, provider(() => reply))
    await prompt()
    const button = screen.getByRole("button", { name: "Se connecter avec Authelia" }) as HTMLButtonElement
    fireEvent.click(button)
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
    expect(button.disabled).toBe(false)
    expect(leave).not.toHaveBeenCalled()
  })

  it("is ready again when the browser comes back to this page from its history", async () => {
    serve(open_([LINK, OIDC]), undefined, provider(() => ({ status: 200, body: { location: "https://auth.example/authorize" } })))
    await prompt()
    const button = screen.getByRole("button", { name: "Se connecter avec Authelia" }) as HTMLButtonElement
    fireEvent.click(button)
    await waitFor(() => expect(leave).toHaveBeenCalled())
    expect(button.disabled).toBe(true)
    fireEvent(window, Object.assign(new Event("pageshow"), { persisted: true }))
    await waitFor(() => expect(button.disabled).toBe(false))
  })

  it("is not offered at an address that is not safe", async () => {
    serve(open_([LINK, OIDC]))
    const { PairingPrompt } = await import("./sign-in")
    render(<PairingPrompt problem={null} address={new URL("http://bosco.example/")} />)
    await settle()
    expect(screen.getByRole("heading", { name: PAIRING })).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Authelia/ })).toBeNull()
  })

  it.each([
    ["not_linked", /n’est pas celle liée/], ["denied", /abandonnée ou refusée/], ["stale", /expiré.*déjà servi/], ["unreachable", /ne répond pas/],
    ["identity_refused", /vérifications/], ["signed_in", /cookies/], ["never-heard-of", /a échoué/],
  ])("says how it ended, and leaves nothing of it in the address (%s)", async (end, said) => {
    serve(open_([LINK, OIDC]))
    await open(`oidc=${end}`)
    expect(screen.getByText(said)).toBeTruthy()
    expect(location.hash).toBe("")
    expect(document.body.textContent).not.toContain(end)
  })

  it("opens the page without a word once signed in, and Connexion when a link ended", async () => {
    const paired = (path: string): Reply => (path === "/api/v1/session" ? { status: 200, body: { via: "cookie", expires_at: "2027-01-01T00:00:00Z" } } : path === "/api/v1/admin/sign-in"
      ? { status: 200, body: { password: { on: false, allowed_here: true, current_password_needed: false, replace_seconds_left: null }, oidc: { configured: true, linked: true, issuer: "https://a.example", client_id: "a", name: null, problem: null, allowed_here: true, callback: null } } }
      : path === "/api/v1/admin" ? { status: 200, body: { revision: "sha256:1", catalogue: { providers: {}, models: [] }, assignments: { default_agent: "bosco", agents: {}, layers: {} }, credentials: {}, used_by: {}, gone: [], workflow_decision_default: "" } } : { status: 404, code: "not_found" })
    window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never
    serve(open_([LINK]), undefined, paired)
    await open("oidc=signed_in")
    expect(location.hash).toBe("")
    cleanup()
    await open("oidc=linked")
    expect(location.hash).toBe("#administration/connexion")
    expect(await screen.findByText(/Identité liée/)).toBeTruthy()
  })
})
