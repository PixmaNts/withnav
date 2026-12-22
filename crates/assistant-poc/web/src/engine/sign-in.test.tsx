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

  it.each(["http://assistant.example/", "http://203.0.113.5:8711/"])("at %s, never shows the form even when the server offers it, and says why", async (address) => {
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
    expect(link.textContent).toMatch(/assistant pair --url http:\/\/localhost/)
    const forgotten = screen.getByText("Mot de passe oublié ?").closest("details")!
    expect(forgotten.textContent).toMatch(/assistant pair --url http:\/\/localhost/)
    expect(forgotten.textContent).toMatch(/dix minutes.*Administration › Connexion.*sans donner l’ancien/)
  })

  it("says that a link was refused above the form", async () => {
    serve(both)
    await open("pair=spent")
    expect(screen.getByText(/expiré ou a déjà servi/)).toBeTruthy()
    expect(password()).toBeTruthy()
  })
})
