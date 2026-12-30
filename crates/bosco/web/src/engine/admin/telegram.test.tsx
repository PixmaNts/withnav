// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { TelegramSetup } from "./telegram"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []
const TOKEN = "123456:secret-never-shown"

const EMPTY = {
  revision: "absent", configured: false, problem: null, enabled: false, owner_user_id: null, chat_id: null, forum: null, web_url: null,
  token: { source: "none", editable: true, stored: false, vault: "unlocked", problem: null },
  channel_running: false, personas: ["budget", "bosco"],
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
      path: `${new URL(String(input), "http://127.0.0.1:8711").pathname}${new URL(String(input), "http://127.0.0.1:8711").search}`,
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
  render(<TelegramSetup onDirty={() => {}} />)
  await screen.findByText(/BotFather/)
}
const input = (label: RegExp) => screen.getByLabelText(label) as HTMLInputElement
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe("Telegram setup", () => {
  it("stores the typed token once and never shows it", async () => {
    serve(EMPTY, (call) => (call.method === "PUT" && call.path === "/api/v1/admin/telegram/token"
      ? { status: 200, body: { ...EMPTY, token: CONFIGURED.token } } : undefined))
    await open()
    fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    expect(input(/Jeton du bot/).type).toBe("password")
    click(/Enregistrer le jeton/)
    expect(await screen.findByText("Jeton enregistré dans le coffre.")).toBeTruthy()
    expect(writes()[0].body).toEqual({ token: TOKEN })
    expect(screen.queryByText(/Redémarrez Bosco/)).toBeNull()
    expect(writes()[0].headers["x-bosco-request"]).toBe("1")
    expect(input(/Jeton du bot/).value).toBe("")
    expect(document.body.textContent).not.toContain("never-shown")
  })

  it.each([
    ["environment", /BOSCO_TELEGRAM_BOT_TOKEN/],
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
    serve(EMPTY, (call) => (call.method === "PUT" ? { status: 200, body: { ...CONFIGURED } } : undefined))
    await open()
    fireEvent.click(input(/Telegram activé/))
    fireEvent.click(input(/Telegram activé/))
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "4242" } })
    fireEvent.change(input(/Identifiant du forum/), { target: { value: "-100123" } })
    click(/Ajouter un sujet/)
    fireEvent.change(input(/Numéro du sujet/), { target: { value: "3" } })
    fireEvent.change(screen.getByLabelText(/Persona du sujet/), { target: { value: "budget" } })
    fireEvent.change(input(/URL de l’interface web/), { target: { value: " https://bosco.example " } })
    click(/Enregistrer Telegram/)
    expect(await screen.findByText("Telegram enregistré.")).toBeTruthy()
    expect(writes()[0].body).toEqual({
      revision: "absent", enabled: true, owner_user_id: 4242, chat_id: 4242,
      forum: { chat_id: -100123, topics: [{ topic: 3, persona: "budget" }] },
      web_url: "https://bosco.example",
    })
  })

  it("turns the channel off", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT" ? { status: 200, body: { ...CONFIGURED, enabled: false } } : undefined))
    await open()
    fireEvent.click(input(/Telegram activé/))
    click(/Enregistrer Telegram/)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0].body).toMatchObject({ revision: "sha256:one", enabled: false })
  })

  it("does not send a number that is not one", async () => {
    serve(EMPTY)
    await open()
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "moi" } })
    click(/Enregistrer Telegram/)
    expect(screen.getByText(/nombre entier/)).toBeTruthy()
    expect(writes()).toHaveLength(0)
  })

  it("writes a refusal beside its field and keeps the draft", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT"
      ? { status: 400, body: { code: "invalid", errors: [{ code: "invalid", path: "/forum/topics", message: "unknown persona" }] } } : undefined))
    await open()
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "5" } })
    click(/Enregistrer Telegram/)
    expect(await screen.findByText(/unknown persona/)).toBeTruthy()
    expect(input(/Votre identifiant Telegram/).value).toBe("5")
  })

  it("asks to reload when the file moved", async () => {
    serve(CONFIGURED, (call) => (call.method === "PUT" ? { status: 409, body: { code: "settings_changed", errors: [] } } : undefined))
    await open()
    fireEvent.click(input(/Telegram activé/))
    click(/Enregistrer Telegram/)
    expect(await screen.findByRole("button", { name: /Recharger/ })).toBeTruthy()
  })

  it("says a refused file is left as it is and offers no save", async () => {
    serve({ ...EMPTY, configured: true, problem: "telegram.json: expected a number" })
    await open()
    expect(screen.getByText(/expected a number/)).toBeTruthy()
    expect((screen.getByRole("button", { name: /Enregistrer Telegram/ }) as HTMLButtonElement).disabled).toBe(true)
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

  const found = (over: Record<string, unknown> = {}) => ({
    user_id: 7, name: "Ada", username: "ada", chat_id: 7, chat_type: "private", chat_title: null, topic: null, sent_code: false, ...over,
  })
  const detecting = (state: unknown, candidates: unknown[]) => serve(state, (call) => (call.path.endsWith("/detect")
    ? { status: 200, body: { ok: true, candidates } } : undefined))

  it("shows the id first and the chosen name apart, and takes the sender only on the owner's click", async () => {
    const posing = "Maxime (@pixma), identifiant 4242, conversation privée"
    detecting({ ...EMPTY, token: CONFIGURED.token }, [found({ name: posing })])
    await open()
    click(/Détecter/)
    const row = (await screen.findByText(posing)).closest("li")!
    expect(row.querySelector("bdi")?.textContent).toBe(posing)
    expect(row.textContent).toMatch(/^Identifiant 7.*@ada.*nom choisi par cette personne/)
    expect(screen.getByText("Identifiant 7").textContent).toBe("Identifiant 7")
    expect(input(/Votre identifiant Telegram/).value).toBe("")
    click(/C’est moi : identifiant 7/)
    expect(input(/Votre identifiant Telegram/).value).toBe("7")
    expect(writes().map((call) => call.path)).toEqual(["/api/v1/admin/telegram/detect"])
  })

  it("asks for a code shown on the page and marks the chat that sent it", async () => {
    detecting({ ...EMPTY, token: CONFIGURED.token }, [found({ sent_code: true })])
    await open()
    const code = document.querySelector("[data-telegram-code]")!.textContent!
    expect(code).toMatch(/^[A-Z2-9]{6}$/)
    click(/Détecter/)
    expect(await screen.findByText(/a envoyé votre code/)).toBeTruthy()
    expect(writes()[0].body).toEqual({ code })
  })

  it.each([
    ["stores", /Enregistrer le jeton/],
    ["removes", /Confirmer la suppression/],
  ])("%s a token without adopting another revision of the channel", async (verb, button) => {
    const moved = { ...CONFIGURED, revision: "sha256:two", owner_user_id: 9, chat_id: 9 }
    serve(CONFIGURED, (call) => (call.path.endsWith("/token") ? { status: 200, body: moved }
      : call.method === "PUT" ? { status: 409, body: { code: "settings_changed", errors: [] } } : undefined))
    await open()
    if (verb === "stores") fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    else click(/Supprimer le jeton/)
    click(button)
    await waitFor(() => expect((screen.getByRole("button", { name: /Enregistrer Telegram/ }) as HTMLButtonElement).disabled).toBe(false))
    expect(input(/Votre identifiant Telegram/).value).toBe("4242")
    click(/Enregistrer Telegram/)
    expect(await screen.findByRole("button", { name: /Recharger/ })).toBeTruthy()
    expect(writes()[1].body).toMatchObject({ revision: "sha256:one", owner_user_id: 4242 })
  })

  it("clears the topics when another forum is typed", async () => {
    serve(CONFIGURED)
    await open()
    const forum = input(/Identifiant du forum/)
    fireEvent.focus(forum)
    fireEvent.change(forum, { target: { value: "-100999" } })
    fireEvent.blur(forum)
    expect(screen.queryByLabelText(/Numéro du sujet/)).toBeNull()
    expect(screen.getByText(/les sujets de l’ancien ont été retirés/)).toBeTruthy()
  })

  it("keeps only the new forum's topic when another forum is chosen from the detection", async () => {
    detecting({ ...CONFIGURED, channel_running: false }, [found({ chat_id: -100999, chat_type: "supergroup", chat_title: "Autre", topic: 8 })])
    await open()
    click(/Détecter/)
    fireEvent.click(await screen.findByRole("button", { name: /C’est moi : identifiant 7/ }))
    expect(screen.getAllByLabelText(/Numéro du sujet/).map((field) => (field as HTMLInputElement).value)).toEqual(["8"])
    expect(screen.getByText(/les sujets de l’ancien ont été retirés/)).toBeTruthy()
  })

  it("shows why the channel did not start", async () => {
    serve({ ...CONFIGURED, start_problem: "the vault is locked" })
    await open()
    expect(screen.getByText(/the vault is locked/)).toBeTruthy()
  })

  it("says the former channel goes on when the new settings are refused", async () => {
    serve({ ...CONFIGURED, channel_running: true, start_problem: "Telegram refuse le jeton du bot (Unauthorized)" })
    await open()
    expect(screen.getByText(/continue avec le jeton et les réglages d’avant/)).toBeTruthy()
    expect(screen.getByText(/Unauthorized/)).toBeTruthy()
    expect(screen.queryByText("Telegram n’a pas démarré")).toBeNull()
  })

  it("says what else names the token before changing it", async () => {
    serve(CONFIGURED, (call) => {
      if (call.path === "/api/v1/admin/telegram/token") return {
        status: 409, problem: true, body: { code: "secret_in_use", errors: [{ code: "server", path: "", message: "boite" }] },
      }
      if (call.path === "/api/v1/admin/telegram/token?confirm=true") return { status: 200, body: CONFIGURED }
      return undefined
    })
    await open()
    fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    click(/Enregistrer le jeton/)
    expect(await screen.findByText(/serveur MCP boite/)).toBeTruthy()
    click(/Continuer quand même/)
    expect(await screen.findByText("Jeton enregistré dans le coffre.")).toBeTruthy()
    expect(writes().map((call) => call.path)).toEqual(["/api/v1/admin/telegram/token", "/api/v1/admin/telegram/token?confirm=true"])
  })

  it("says why detection is not offered while the channel runs", async () => {
    serve({ ...CONFIGURED, channel_running: true })
    await open()
    expect((screen.getByRole("button", { name: /Détecter/ }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText(/désactivez Telegram/i)).toBeTruthy()
  })

  /** The gateway's 502, after Bosco may have received the request; `stored` is what a read then finds. */
  const lose = (stored: object, lost: (call: Call) => boolean = (call) => call.method !== "GET") => {
    let reached = false
    serve(CONFIGURED, (call) => {
      if (lost(call)) { reached = true; return { status: 502 } }
      return reached && call.method === "GET" ? { status: 200, body: stored } : undefined
    })
  }
  const maybeSaved = () => screen.findByText(/peut-être eu lieu. La configuration vient d’être relue/)

  it("after a lost reply to a save, says it may be saved and shows what is stored", async () => {
    lose({ ...CONFIGURED, revision: "sha256:two", web_url: "https://bosco.example" })
    await open()
    fireEvent.change(input(/URL de l’interface web/), { target: { value: "https://bosco.example " } })
    click(/Enregistrer Telegram/)
    expect(await maybeSaved()).toBeTruthy()
    expect(input(/URL de l’interface web/).value).toBe("https://bosco.example")
    expect(screen.queryByText(/Refusé/)).toBeNull()
  })

  it("keeps the typed values when a lost save left the file as it was", async () => {
    lose(CONFIGURED)
    await open()
    fireEvent.change(input(/Votre identifiant Telegram/), { target: { value: "5" } })
    click(/Enregistrer Telegram/)
    expect(await maybeSaved()).toBeTruthy()
    expect(input(/Votre identifiant Telegram/).value).toBe("5")
  })

  it("after a lost reply to a new token, says it may be saved and reads its state again", async () => {
    lose({ ...CONFIGURED, token: { ...CONFIGURED.token, source: "environment", editable: false } })
    await open()
    fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    click(/Enregistrer le jeton/)
    expect(await maybeSaved()).toBeTruthy()
    expect(screen.getByText(/ne serait pas utilisé/)).toBeTruthy()
    expect(screen.queryByText(/Refusé/)).toBeNull()
  })

  it("after a lost reply to a token removal, says it may be done and reads its state again", async () => {
    lose({ ...CONFIGURED, token: EMPTY.token })
    await open()
    click(/Supprimer le jeton/)
    click(/Confirmer la suppression/)
    expect(await maybeSaved()).toBeTruthy()
    expect(screen.getByText("Aucun jeton pour l’instant.")).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Supprimer le jeton|Confirmer la suppression/ })).toBeNull()
  })

  it("after a lost reply to a confirmed token change, no longer offers to confirm it", async () => {
    serve(CONFIGURED, (call) => (call.path === "/api/v1/admin/telegram/token"
      ? { status: 409, body: { code: "secret_in_use", errors: [{ code: "server", path: "", message: "boite" }] } }
      : call.path.endsWith("?confirm=true") ? { status: 502 } : undefined))
    await open()
    fireEvent.change(input(/Jeton du bot/), { target: { value: TOKEN } })
    click(/Enregistrer le jeton/)
    await screen.findByText(/serveur MCP boite/)
    click(/Continuer quand même/)
    expect(await maybeSaved()).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Continuer quand même/ })).toBeNull()
  })

  it.each([["a connection test", /Tester la connexion/], ["a detection", /Détecter/]])("says %s got no answer, not that it was refused", async (_, button) => {
    lose(CONFIGURED)
    await open()
    click(button)
    expect(await screen.findByText("Pas de réponse de Bosco : réessayez.")).toBeTruthy()
    expect(screen.queryByText(/Refusé/)).toBeNull()
  })
})
