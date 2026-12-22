// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"

/** Réglages is long: its parts are ordered from everyday to rare and each one has an address of its own. */
const STATE = {
  revision: 7, providers: [], models: [], agents: [], layers: [], default_agent: "assistant",
  last_change: { revision: 7, at: "2026-12-16T09:00:00Z", actor: "owner" }, files_in_sync: true,
}
const SETTINGS = {
  revision: "sha256:one", telegram: { quiet_start: "22:00", quiet_end: "08:00", notify_enabled: false, max_per_hour: 6, web_url: null, digest_at: "08:00" },
  auto_tasks: { per_persona: 1, total: 4, per_hour: 6 }, applies: "restart",
}
const ZONES = { revision: "sha256:one", timezone: "Europe/Paris", zones: [{ name: "Europe/Paris", offset_minutes: 60 }, { name: "Asia/Tokyo", offset_minutes: 540 }], differing: [] }
const ACCESS = {
  revision: "sha256:one", public_origin: null, trusted_proxies: [], problem: null, running: { public_origin: null, trusted_proxies: [] }, from_command: [],
  listen: "127.0.0.1:8711", direct_origins: ["http://127.0.0.1:8711"], restart_needed: false, applies: "restart",
}
const TELEGRAM = {
  revision: "sha256:one", configured: true, problem: null, enabled: true, owner_user_id: 4242, chat_id: 4242, forum: null,
  token: { source: "secret", editable: true, stored: true, vault: "unlocked", problem: null },
  channel_running: true, restart_needed: false, start_problem: null, personas: ["coordinator"],
}
const BODIES: Record<string, unknown> = { "/api/v1/admin": STATE, "/api/v1/admin/settings": SETTINGS, "/api/v1/admin/timezone": ZONES, "/api/v1/admin/telegram": TELEGRAM, "/api/v1/admin/public-access": ACCESS }

function serve(configured = true) {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const path = new URL(String(input), "http://127.0.0.1:8711").pathname
    const body = path === "/api/v1/admin/telegram" && !configured ? { ...TELEGRAM, configured: false, owner_user_id: null, chat_id: null } : BODIES[path]
    return new Response(JSON.stringify(body ?? { code: "not_found" }), { status: body ? 200 : 404, headers: { "content-type": body ? "application/json" : "application/problem+json" } })
  }))
}

const PARTS = [["fuseau", "Fuseau horaire"], ["notifications", "Notifications Telegram"], ["taches", "Tâches automatiques"], ["conversations", "Conversations"],
  ["conservation", "Conservation des exécutions"], ["sauvegardes", "Sauvegarde"], ["adresse", "Adresse publique et proxy"], ["telegram", "Configurer Telegram"], ["webhook", "Source webhook"]]
const follow = async (hash: string) => act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) })
const focused = () => document.activeElement?.textContent ?? ""

beforeEach(() => {
  location.hash = ""
  Element.prototype.getAnimations ??= () => []
  Element.prototype.scrollIntoView ??= () => {}
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); location.hash = "" })

describe("the address of a screen", () => {
  it("follows the menu, so that a reload comes back to the same screen", async () => {
    serve()
    for (const [label, address] of [["Mises à jour", "mises-a-jour"], ["Modèles", "modeles"], ["Réglages", "reglages"], ["Droits", "droits"], ["Fournisseurs", "fournisseurs"]]) {
      render(<Admin onSignedOut={() => {}} />)
      fireEvent.click(within(await screen.findByRole("navigation", { name: "Administration" })).getByRole("button", { name: label }))
      expect(location.hash).toBe(`#administration/${address}`)
      cleanup()
      render(<Admin onSignedOut={() => {}} />)
      const nav = await screen.findByRole("navigation", { name: "Administration" })
      expect(within(nav).getByRole("button", { name: label }).getAttribute("aria-current")).toBe("page")
      cleanup()
    }
  })

  it("opens the first screen for an address it does not know", async () => {
    serve()
    location.hash = "#administration/reglages"
    render(<Admin onSignedOut={() => {}} />)
    const nav = await screen.findByRole("navigation", { name: "Administration" })
    await follow("#administration/inconnu")
    expect(within(nav).getByRole("button", { name: "Fournisseurs" }).getAttribute("aria-current")).toBe("page")
  })

  it("says the version in use after an update started from the menu reloaded the page", async () => {
    BODIES["/api/v1/admin/update"] = { current: "0.2.0", channel: { state: "enabled" }, latest: null, available: false, checked_at: null, error: null }
    BODIES["/api/v1/admin/update/status"] = { step: "done", version: "0.2.0", from: "0.1.0" }
    serve()
    render(<Admin onSignedOut={() => {}} />)
    fireEvent.click(within(await screen.findByRole("navigation", { name: "Administration" })).getByRole("button", { name: "Mises à jour" }))
    cleanup()
    render(<Admin onSignedOut={() => {}} />)
    expect(await screen.findByText("Vous utilisez maintenant 0.2.0.")).toBeTruthy()
  })
})

describe("finding a setting", () => {
  it("opens every screen of the administration by its own address", async () => {
    serve()
    render(<Admin onSignedOut={() => {}} />)
    const nav = await screen.findByRole("navigation", { name: "Administration" })
    for (const [arg, label] of [["modeles", "Modèles"], ["fournisseurs", "Fournisseurs"], ["secrets", "Secrets"], ["roles", "Rôles"], ["reglages", "Réglages"]]) {
      await follow(`#administration/${arg}`)
      expect(within(nav).getByRole("button", { name: label }).getAttribute("aria-current")).toBe("page")
    }
  })

  it("lists the parts from everyday to rare, each with a real link, and draws them in that order", async () => {
    serve()
    location.hash = "#administration/reglages"
    render(<Admin onSignedOut={() => {}} />)
    const menu = within(await screen.findByRole("navigation", { name: "Sur cette page" }))
    expect(menu.getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual(PARTS.map(([id]) => `#administration/reglages/${id}`))
    expect([...document.querySelectorAll<HTMLElement>("[data-part]")].map((part) => part.dataset.part)).toEqual(PARTS.map(([id]) => id))
  })

  it("opens a part's address on its heading and keeps an unsaved edit while moving between parts", async () => {
    serve()
    location.hash = "#administration/reglages/telegram"
    render(<Admin onSignedOut={() => {}} />)
    await waitFor(() => expect(focused()).toBe("Configurer Telegram"))
    const zone = await screen.findByLabelText("Fuseau horaire", { selector: "select" }) as HTMLSelectElement
    fireEvent.change(zone, { target: { value: "Asia/Tokyo" } })
    await follow("#administration/reglages/taches")
    await waitFor(() => expect(focused()).toBe("Tâches automatiques"))
    await follow("#administration/reglages/fuseau")
    await waitFor(() => expect(focused()).toBe("Fuseau horaire"))
    expect(zone.value).toBe("Asia/Tokyo")
    expect(screen.getByRole("button", { name: "Enregistrer le fuseau" })).toBeTruthy()
    // The same link again, after the owner scrolled elsewhere: the address does not change, the heading still takes the focus.
    zone.focus()
    fireEvent.click(within(screen.getByRole("navigation", { name: "Sur cette page" })).getByRole("link", { name: "Fuseau horaire" }))
    await waitFor(() => expect(focused()).toBe("Fuseau horaire"))
  })

  it("folds the Telegram set-up steps only once a channel is configured", async () => {
    serve()
    location.hash = "#administration/reglages"
    render(<Admin onSignedOut={() => {}} />)
    const steps = (await screen.findByText(/BotFather, envoyez/)).closest("details")
    expect(steps).toBeTruthy()
    expect(steps!.open).toBe(false)
    cleanup()
    serve(false)
    render(<Admin onSignedOut={() => {}} />)
    expect((await screen.findByText(/BotFather, envoyez/)).closest("details")).toBeNull()
  })
})
