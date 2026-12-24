// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { UpdatePill, UpdatesScreen, useUpdateOffer } from "./updates"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
let calls: Call[] = []
type Reply = { status: number; body?: unknown; problem?: boolean } | "network"

function serve(route: (call: Call) => Reply | undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const call: Call = {
      method: init?.method ?? "GET",
      path: url.pathname + url.search,
      body: init?.body ? JSON.parse(String(init.body)) : null,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
    }
    calls.push(call)
    const reply = route(call) ?? { status: 404, body: { code: "not_found" }, problem: true }
    if (reply === "network") throw new TypeError("Failed to fetch")
    return {
      ok: reply.status >= 200 && reply.status < 300,
      status: reply.status,
      headers: new Headers(reply.problem ? { "content-type": "application/problem+json" } : { "content-type": "application/json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const OFFER = {
  current: "0.1.0",
  channel: { state: "enabled" },
  latest: { version: "0.2.0", notes: "### Nouveautés\n- Mises à jour depuis la page", published_at: "2026-12-18T10:00:00Z", size: 14_200_000 },
  available: true,
  checked_at: "2026-12-21T08:00:00Z",
  error: null,
}
const IDLE = { step: "idle" }
const disabled = (reason: string, command?: string) => ({
  current: reason === "dev_build" ? "dev" : "0.1.0",
  channel: { state: "disabled", reason, detail: "english detail", ...(command ? { command } : {}) },
  latest: null, available: false, checked_at: null, error: null,
})

const signedOut = vi.fn()
const notify = vi.fn()

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.useRealTimers()
  localStorage.clear()
  signedOut.mockReset()
  notify.mockReset()
})

function Header() {
  const offer = useUpdateOffer(signedOut)
  return <header>{offer.version && !offer.deferred ? <UpdatePill version={offer.version} /> : <span>aucune</span>}</header>
}

describe("the header pill", () => {
  it("shows the release offered, links to the screen, and goes away after « Plus tard » for that version", async () => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<><Header /><UpdatesScreen onSignedOut={signedOut} notify={notify} /></>)
    const pill = await screen.findByRole("link", { name: "0.2.0 disponible" })
    expect(pill.getAttribute("href")).toBe("#administration/mises-a-jour")

    fireEvent.click(await screen.findByRole("button", { name: "Plus tard" }))

    await waitFor(() => expect(screen.queryByRole("link", { name: "0.2.0 disponible" })).toBeNull())
    expect(screen.getByText("aucune")).toBeTruthy()
    expect(document.querySelector("[data-section=update-deferred]")?.textContent).toContain("0.2.0 attend")
    expect(notify).toHaveBeenCalledWith({ tone: "ok", text: "Plus tard : 0.2.0 ne s’affiche plus dans l’en-tête. Elle reste ici." })
    expect(calls.some((call) => call.method === "POST")).toBe(false)
  })

  it("is absent when the host cannot update itself or the read fails", async () => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: disabled("dev_build") } : undefined))
    render(<Header />)
    await waitFor(() => expect(calls.length).toBe(1))
    expect(screen.getByText("aucune")).toBeTruthy()
    cleanup()
    serve(() => ({ status: 500, body: { code: "internal" }, problem: true }))
    render(<Header />)
    await waitFor(() => expect(calls.length).toBe(1))
    expect(screen.getByText("aucune")).toBeTruthy()
    expect(signedOut).not.toHaveBeenCalled()
  })
})

describe("the updates screen", () => {
  it("shows the changelog of the release offered with its date, size and signature", async () => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    const offer = await screen.findByText("Bosco 0.2.0")
    expect(document.querySelector("[data-update-current]")?.textContent).toBe("0.1.0")
    expect(offer.parentElement?.textContent).toContain("14,2 Mo · signée")
    expect(document.querySelector("[data-section=update-notes]")?.textContent).toContain("Mises à jour depuis la page")
    expect(screen.getByRole("button", { name: "Installer 0.2.0" })).toBeTruthy()
  })

  it.each([
    ["dev_build", "Version de développement"],
    ["no_release_key", "Aucune clé de publication"],
    ["not_under_service", "Redémarrez à la main"],
  ])("explains a host that never updates itself (%s) and offers no install", async (reason, title) => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: disabled(reason) } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    expect(await screen.findByText(title)).toBeTruthy()
    expect(document.querySelector(`[data-update-disabled=${reason}]`)).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Installer/ })).toBeNull()
    expect(screen.queryByRole("button", { name: "Vérifier maintenant" })).toBeNull()
  })

  it("says a Nix package's version and that NixOS updates it", async () => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: { ...disabled("nix_package"), current: "0.13.0" } } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    expect(await screen.findByText("Installé par NixOS")).toBeTruthy()
    expect(document.querySelector("[data-update-current]")?.textContent).toBe("0.13.0")
    expect(document.querySelector("[data-update-disabled=nix_package]")?.textContent).toBe("La page ne propose pas de mise à jour ici : votre configuration NixOS s’en charge. Mettez-y à jour l’entrée qui fournit Bosco, puis lancez nixos-rebuild switch.")
    expect(document.body.textContent).not.toContain("L’installation redémarre le service")
    expect(screen.queryByRole("button", { name: /Installer/ })).toBeNull()
  })

  it("gives the exact reinstall command when the unit does not use the launch pointer", async () => {
    const command = "/h/bin/0.1.0/bosco --home /h install-service --force --listen 127.0.0.1:8711 && systemctl --user daemon-reload && systemctl --user restart bosco"
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: disabled("service_outdated", command) } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    expect(await screen.findByText("Service à réinstaller")).toBeTruthy()
    expect(document.querySelector("[data-update-command]")?.textContent).toBe(command)
  })

  it("reports a failed check without offering anything", async () => {
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: { ...OFFER, latest: null, available: false, error: "the releases API answered HTTP 503" } } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: IDLE } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    expect((await screen.findByText("La vérification a échoué")).parentElement?.textContent).toContain("the releases API answered HTTP 503")
    expect(screen.queryByRole("button", { name: /Installer/ })).toBeNull()
  })

  it("installs with the CSRF header, follows the steps through the restart, and reloads once the new release answers", async () => {
    let status: unknown = IDLE
    let restarting = false
    serve((call) => {
      if (call.path === "/api/v1/admin/update") return { status: 200, body: OFFER }
      if (call.path === "/api/v1/admin/update/install" && call.method === "POST") {
        status = { step: "download", version: "0.2.0", from: "0.1.0" }
        return { status: 202, body: status }
      }
      if (call.path === "/api/v1/admin/update/status") return restarting ? "network" : { status: 200, body: status }
      return undefined
    })
    const reload = vi.fn()
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} reload={reload} pollMs={20} />)
    fireEvent.click(await screen.findByRole("button", { name: "Installer 0.2.0" }))

    await screen.findByText("Installation de 0.2.0")
    const install = calls.find((call) => call.method === "POST")!
    expect(install.body).toEqual({ version: "0.2.0" })
    expect(install.headers["x-assistant-request"]).toBe("1")
    expect(document.querySelector("[data-step=download]")?.getAttribute("data-state")).toBe("run")

    status = { step: "restart", version: "0.2.0", from: "0.1.0" }
    await waitFor(() => expect(document.querySelector("[data-step=restart]")?.getAttribute("data-state")).toBe("run"))
    expect(document.querySelector("[data-step=install]")?.getAttribute("data-state")).toBe("done")
    restarting = true
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 60)) })
    expect(screen.getByText(/Le service redémarre/)).toBeTruthy()
    expect(reload).not.toHaveBeenCalled()

    restarting = false
    status = { step: "done", version: "0.2.0", from: "0.1.0" }
    await waitFor(() => expect(reload).toHaveBeenCalledTimes(1))
  })

  it("says what failed and what was put back", async () => {
    const failed = {
      step: "failed", version: "0.2.0", from: "0.1.0", failed_step: "health",
      reason: "the new release did not answer its health check within 60 s",
      restored: { pointer: true, database: true, previous_running: true },
      pointer: "/opt/assistant/0.1.0",
    }
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: failed } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    const banner = await waitFor(() => { const found = document.querySelector("[data-section=update-failed]"); expect(found).toBeTruthy(); return found as HTMLElement })
    expect(banner.textContent).toContain("La mise à jour vers 0.2.0 a échoué à l’étape « contrôle de santé ».")
    expect(banner.textContent).toContain("the new release did not answer its health check within 60 s")
    expect(banner.textContent).toContain("le lien bin/current pointe de nouveau sur /opt/assistant/0.1.0")
    expect(banner.textContent).toContain("la base engine.db d’avant la migration a été remise en place")
    expect(banner.textContent).toContain("0.1.0 répond de nouveau.")
  })

  it("says nothing changed when the failure came before the install", async () => {
    const failed = { step: "failed", version: "0.2.0", from: "0.1.0", failed_step: "signature", reason: "signature refused: signed by another key", restored: { pointer: false, database: false, previous_running: false } }
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: failed } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    const banner = await waitFor(() => { const found = document.querySelector("[data-section=update-failed]"); expect(found).toBeTruthy(); return found as HTMLElement })
    expect(banner.textContent).toContain("« vérification de la signature »")
    expect(banner.textContent).toContain("Rien n’a été modifié : la version installée continue de tourner.")
  })

  it("names a refused install in a message and starts nothing", async () => {
    serve((call) => {
      if (call.path === "/api/v1/admin/update") return { status: 200, body: OFFER }
      if (call.path === "/api/v1/admin/update/status") return { status: 200, body: IDLE }
      if (call.path === "/api/v1/admin/update/install") return { status: 409, body: { code: "update_running" }, problem: true }
      return undefined
    })
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    fireEvent.click(await screen.findByRole("button", { name: "Installer 0.2.0" }))
    await waitFor(() => expect(notify).toHaveBeenCalledWith({ tone: "bad", text: "Une installation est déjà en cours." }))
    expect(screen.queryByText("Installation de 0.2.0")).toBeNull()
  })

  it("offers the install again when the helper of a running step is gone", async () => {
    const stale = { step: "install", version: "0.2.0", from: "0.1.0", stale: true }
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: stale } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} pollMs={20} />)
    expect(await screen.findByRole("button", { name: "Installer 0.2.0" })).toBeTruthy()
    expect(screen.queryByText("Installation de 0.2.0")).toBeNull()
    expect(document.querySelector("[data-section=update-stale]")?.textContent).toContain("L’installation de 0.2.0 s’est arrêtée à l’étape « installation »")
  })

  it("names an interrupted update and where bin/current points now", async () => {
    const interrupted = { step: "failed", version: "0.2.0", from: "0.1.0", failed_step: "restart", reason: "interrupted: the update helper stopped before finishing", pointer: "0.2.0" }
    serve((call) => (call.path === "/api/v1/admin/update" ? { status: 200, body: OFFER } : call.path === "/api/v1/admin/update/status" ? { status: 200, body: interrupted } : undefined))
    render(<UpdatesScreen onSignedOut={signedOut} notify={notify} />)
    const banner = await waitFor(() => { const found = document.querySelector("[data-section=update-failed]"); expect(found).toBeTruthy(); return found as HTMLElement })
    expect(banner.textContent).toContain("La mise à jour vers 0.2.0 a été interrompue à l’étape « redémarrage du service ».")
    expect(banner.textContent).toContain("bin/current pointe sur 0.2.0")
    expect(screen.getByRole("button", { name: "Installer 0.2.0" })).toBeTruthy()
  })
})
