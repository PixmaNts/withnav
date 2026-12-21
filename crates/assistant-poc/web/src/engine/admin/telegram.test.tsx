// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { TelegramSetup } from "./telegram"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []
const TOKEN = "123456:secret-never-shown"

const EMPTY = {
  revision: "absent", configured: false, problem: null, enabled: false, owner_user_id: null, chat_id: null, forum: null,
  token: { source: "none", editable: true, stored: false, vault: "unlocked", problem: null },
  channel_running: false, restart_needed: false, personas: ["budget", "coordinator"],
}
const CONFIGURED = {
  ...EMPTY, revision: "sha256:one", configured: true, enabled: true, owner_user_id: 4242, chat_id: 4242,
  forum: { chat_id: -100123, topics: [{ topic: 3, persona: "budget" }] },
  token: { source: "secret", editable: true, stored: true, vault: "unlocked", problem: null },
}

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
const onSaved = vi.fn()
const open = async () => {
  render(<TelegramSetup onSignedOut={() => {}} onSaved={onSaved} onDirty={() => {}} />)
  await screen.findByText(/BotFather/)
}
const input = (label: RegExp) => screen.getByLabelText(label) as HTMLInputElement
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  onSaved.mockReset()
})

describe("Telegram setup", () => {
  it("stores the typed token once and never shows it", async () => {
    serve(EMPTY, (call) => (call.method === "PUT" && call.path === "/api/v1/admin/telegram/token"
      ? { status: 200, body: { ...EMPTY, token: CONFIGURED.token, restart_needed: true } } : undefined))
    await open()
    fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    expect(input(/Jeton du bot/).type).toBe("password")
    click(/Enregistrer le jeton/)
    expect(await screen.findByText(/Redémarrez l’assistant/)).toBeTruthy()
    expect(writes()[0].body).toEqual({ token: TOKEN })
    expect(writes()[0].headers["x-assistant-request"]).toBe("1")
    expect(input(/Jeton du bot/).value).toBe("")
    expect(document.body.textContent).not.toContain("never-shown")
  })

  it.each([
    ["environment", /ASSISTANT_TELEGRAM_BOT_TOKEN/],
    ["credential", /identifiant systemd/],
  ])("says the %s token wins and accepts none", async (source, said) => {
    serve({ ...CONFIGURED, token: { source, editable: false, stored: false, vault: "unlocked", problem: null } })
    await open()
    expect(screen.getAllByText(said).length).toBeGreaterThan(0)
    expect(screen.getByText(/ne serait pas utilisé/)).toBeTruthy()
    expect(screen.queryByLabelText(/Jeton du bot/)).toBeNull()
  })

  it("removes the stored token only after a confirmation", async () => {
    serve(CONFIGURED, (call) => (call.method === "DELETE" ? { status: 200, body: { ...CONFIGURED, token: EMPTY.token } } : undefined))
    await open()
    click(/Supprimer le jeton/)
    expect(writes()).toHaveLength(0)
    click(/Confirmer la suppression/)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0]).toMatchObject({ method: "DELETE", path: "/api/v1/admin/telegram/token" })
  })

  it("creates the channel with its forum topics", async () => {
    serve(EMPTY, (call) => (call.method === "PUT" ? { status: 200, body: { ...CONFIGURED, restart_needed: true } } : undefined))
    await open()
    fireEvent.click(input(/Canal activé/))
    fireEvent.click(input(/Canal activé/))
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "4242" } })
    fireEvent.change(input(/Identifiant du forum/), { target: { value: "-100123" } })
    click(/Ajouter un sujet/)
    fireEvent.change(input(/Numéro du sujet/), { target: { value: "3" } })
    fireEvent.change(screen.getByLabelText(/Persona du sujet/), { target: { value: "budget" } })
    click(/Enregistrer le canal/)
    await waitFor(() => expect(onSaved).toHaveBeenCalled())
    expect(writes()[0].body).toEqual({
      revision: "absent", enabled: true, owner_user_id: 4242, chat_id: 4242,
      forum: { chat_id: -100123, topics: [{ topic: 3, persona: "budget" }] },
    })
  })

  it("turns the channel off", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT" ? { status: 200, body: { ...CONFIGURED, enabled: false } } : undefined))
    await open()
    fireEvent.click(input(/Canal activé/))
    click(/Enregistrer le canal/)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toMatchObject({ revision: "sha256:one", enabled: false })
  })

  it("does not send a number that is not one", async () => {
    serve(EMPTY)
    await open()
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "moi" } })
    click(/Enregistrer le canal/)
    expect(screen.getByText(/nombre entier/)).toBeTruthy()
    expect(writes()).toHaveLength(0)
  })

  it("writes a refusal beside its field and keeps the draft", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT"
      ? { status: 400, body: { code: "invalid", errors: [{ code: "invalid", path: "/forum/topics", message: "unknown persona" }] } } : undefined))
    await open()
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "5" } })
    click(/Enregistrer le canal/)
    expect(await screen.findByText(/unknown persona/)).toBeTruthy()
    expect(input(/Votre identifiant Telegram/).value).toBe("5")
  })

  it("asks to reload when the file moved", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT" ? { status: 409, body: { code: "settings_changed", errors: [] } } : undefined))
    await open()
    fireEvent.click(input(/Canal activé/))
    click(/Enregistrer le canal/)
    expect(await screen.findByRole("button", { name: /Recharger/ })).toBeTruthy()
  })

  it("says a refused file is left as it is and offers no save", async () => {
    serve({ ...EMPTY, configured: true, problem: "telegram.json: expected a number" })
    await open()
    expect(screen.getByText(/expected a number/)).toBeTruthy()
    expect((screen.getByRole("button", { name: /Enregistrer le canal/ }) as HTMLButtonElement).disabled).toBe(true)
  })

  it("tests the connection", async () => {
    serve(CONFIGURED, (call) => (call.path.endsWith("/test") ? { status: 200, body: { ok: true, bot: "my_bot" } } : undefined))
    await open()
    click(/Tester la connexion/)
    expect(await screen.findByText(/@my_bot/)).toBeTruthy()
  })

  it("says why a connection test failed", async () => {
    serve(CONFIGURED, (call) => (call.path.endsWith("/test") ? { status: 200, body: { ok: false, reason: "unauthorized" } } : undefined))
    await open()
    click(/Tester la connexion/)
    expect(await screen.findByText(/Telegram refuse ce jeton/)).toBeTruthy()
  })

  it("fills the form from a detected chat only on the owner's choice, without saving", async () => {
    serve({ ...EMPTY, token: CONFIGURED.token }, (call) => (call.path.endsWith("/detect") ? {
      status: 200,
      body: { ok: true, candidates: [{ user_id: 7, name: "Ada", username: "ada", chat_id: 7, chat_type: "private", chat_title: null, topic: null }] },
    } : undefined))
    await open()
    click(/Détecter/)
    await screen.findByText(/Ada/)
    expect(input(/Votre identifiant Telegram/).value).toBe("")
    click(/C’est moi/)
    expect(input(/Votre identifiant Telegram/).value).toBe("7")
    expect(writes().map((call) => call.path)).toEqual(["/api/v1/admin/telegram/detect"])
  })

  it("says why detection is not offered while the channel runs", async () => {
    serve({ ...CONFIGURED, channel_running: true })
    await open()
    expect((screen.getByRole("button", { name: /Détecter/ }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText(/désactivez le canal/i)).toBeTruthy()
  })
})
