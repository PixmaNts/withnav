// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { DevicesScreen, isLoopback } from "./devices"
import { disconnected } from "../api"

type Call = { method: string; path: string; headers: Record<string, string> }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []

const CODE = "c0de".repeat(16)
const HERE = { id: "a1", name: "Firefox sur Linux", paired_at: "2026-12-01T10:00:00Z", last_used_at: "2026-12-22T09:00:00Z", expires_at: "2026-12-31T10:00:00Z", current: true, opened_with: "terminal_link" }
const PHONE = { ...HERE, id: "b2", name: "Chrome sur Android", current: false }
const UNKNOWN = { ...HERE, id: "c3", name: null, current: false }
const LISTED = { devices: [HERE, PHONE, UNKNOWN], pending_links: [] as { id: string; expires_in_seconds: number }[] }
/** The same list once a link is minted. */
const WITH_LINK = { ...LISTED, pending_links: [{ id: "l1", expires_in_seconds: 300 }] }
const LINK = { id: "l1", code: CODE, expires_in_seconds: 300 }

function serve(state: () => unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = { method: init?.method ?? "GET", path: new URL(String(input), "http://127.0.0.1:8711").pathname, headers: Object.fromEntries(new Headers(init?.headers).entries()) }
    calls.push(call)
    const reply = route(call) ?? (call.method === "GET" ? { status: 200, body: state() } : { status: 404, body: { code: "not_found" } })
    if (reply.status === 502) throw new TypeError("connection lost")
    const ok = reply.status < 300
    return { ok, status: reply.status, headers: new Headers({ "content-type": ok ? "application/json" : "application/problem+json" }), json: async () => reply.body ?? null } as Response
  }))
}

const writes = () => calls.filter((call) => call.method !== "GET")
const signedOut = vi.fn()
disconnected.subscribe(signedOut)
const open = async (origin = "http://100.64.0.7:8711") => {
  render(<DevicesScreen origin={origin} />)
  await screen.findByText("Firefox sur Linux")
}
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))
const mint = (call: Call): Reply | undefined => (call.method === "POST" && call.path.endsWith("/links") ? { status: 201, body: LINK } : undefined)

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers(); signedOut.mockReset() })

describe("devices", () => {
  it("lists the paired browsers, marks the current one and names an unknown one", async () => {
    serve(() => LISTED)
    await open()
    expect(document.querySelector("[data-device=a1]")!.textContent).toContain("Cet appareil")
    expect(document.querySelector("[data-device=b2]")!.textContent).not.toContain("Cet appareil")
    expect(document.querySelector("[data-device=b2]")!.textContent).toMatch(/Appairé le .*2026.*Dernière utilisation.*2026.*Expire le .*2026/)
    expect(document.querySelector("[data-device=c3]")!.textContent).toContain("Appareil inconnu")
    expect(document.querySelector("[data-device=a1] button")).toBeNull()
  })

  it("says which browsers signed in with the password", async () => {
    serve(() => ({ ...LISTED, devices: [HERE, { ...PHONE, opened_with: "password" }, UNKNOWN] }))
    await open()
    expect(document.querySelector("[data-device=a1]")!.textContent).toMatch(/Appairé le/)
    expect(document.querySelector("[data-device=b2]")!.textContent).toMatch(/Connecté avec le mot de passe le .*2026/)
    expect(document.querySelector("[data-device=c3]")!.textContent).toMatch(/Appairé le/)
  })

  it("shows a name as text, never as markup", async () => {
    serve(() => ({ ...LISTED, devices: [HERE, { ...PHONE, name: "<img src=x>" }] }))
    await open()
    expect(document.querySelector("[data-device] img")).toBeNull()
    expect(screen.getByText("<img src=x>")).toBeTruthy()
  })

  it("says where each browser was opened from and last seen, and nothing when it is not known", async () => {
    serve(() => ({ ...LISTED, devices: [{ ...HERE, opened_from: "203.0.113.7", last_from: "2001:db8::5" }, { ...PHONE, opened_from: null, last_from: null }, UNKNOWN] }))
    await open()
    const said = (id: string) => document.querySelector(`[data-device=${id}]`)!.textContent!
    expect(said("a1")).toMatch(/Appairé le .*2026.* depuis 203\.0\.113\.7\. Dernière utilisation : .*à quelques minutes près, depuis 2001:db8::5\. Expire le/)
    for (const id of ["b2", "c3"]) expect(said(id)).not.toMatch(/depuis|null|undefined/)
  })

  it("shows a new link once, with its QR code, its remaining time and what it gives", async () => {
    serve(() => ({ ...LISTED, pending_links: [{ id: "l1", expires_in_seconds: 300 }] }), mint)
    await open()
    click(/Ajouter un appareil/)
    const field = await screen.findByRole("textbox", { name: /Lien/ }) as HTMLInputElement
    expect(field.value).toBe(`http://100.64.0.7:8711/#pair=${CODE}`)
    expect(writes()[0]).toMatchObject({ method: "POST", path: "/api/v1/admin/devices/links" })
    expect(writes()[0].headers["x-bosco-request"]).toBe("1")
    const qr = screen.getByRole("img", { name: /QR code/ })
    expect(qr.querySelector("path")!.getAttribute("d")!.length).toBeGreaterThan(500)
    expect(screen.getByRole("reminder").textContent).toMatch(/[45] min/)
    expect(document.body.textContent).toContain("accès complet")
    expect(document.body.textContent).not.toContain("que sur cette machine")
    // The link on screen is not offered a second time among the pending ones.
    expect(document.querySelector("[data-pending]")).toBeNull()
  })

  it("copies the link, and says how to do it by hand when the browser refuses", async () => {
    serve(() => WITH_LINK, mint)
    const writeText = vi.fn(async () => {})
    vi.stubGlobal("navigator", { clipboard: { writeText } })
    await open()
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    click(/Copier le lien/)
    expect(await screen.findByText("Lien copié.")).toBeTruthy()
    expect(writeText).toHaveBeenCalledWith(`http://100.64.0.7:8711/#pair=${CODE}`)
    // Plain http outside this machine has no clipboard API.
    vi.stubGlobal("navigator", {})
    click(/Copier le lien/)
    expect(await screen.findByText(/copiez-le à la main/)).toBeTruthy()
  })

  it("on a loopback address, says the link only works here and how a phone gets in", async () => {
    serve(() => WITH_LINK, mint)
    await open("http://127.0.0.1:8711")
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    expect(document.body.textContent).toContain("que sur cette machine")
    expect(document.body.textContent).toContain("serve --listen")
    expect(document.body.textContent).toContain("Tailscale")
    expect(screen.queryByRole("img", { name: /QR code/ })).toBeNull()
  })

  it.each([
    ["http://localhost:8711", true], ["http://127.4.0.1:8711", true], ["http://[::1]:8711", true], ["http://0.0.0.0:8711", true],
    ["http://100.64.0.7:8711", false], ["https://bosco.example", false], ["https://127.example.com", false],
  ])("knows whether %s is this machine", (origin, expected) => { expect(isLoopback(origin)).toBe(expected) })

  it("cancels the link on screen and one minted elsewhere", async () => {
    let pending = [{ id: "l1", expires_in_seconds: 300 }, { id: "l9", expires_in_seconds: 100 }]
    serve(() => ({ ...LISTED, pending_links: pending }), (call) => {
      if (call.method !== "DELETE") return mint(call)
      pending = pending.filter((link) => !call.path.endsWith(link.id))
      return { status: 204 }
    })
    await open()
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    click(/Annuler ce lien/)
    await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull())
    expect(document.body.innerHTML).not.toContain(CODE)
    fireEvent.click(document.querySelector("[data-pending=l9] button")!)
    await waitFor(() => expect(document.querySelector("[data-pending]")).toBeNull())
    expect(writes().map((call) => call.path)).toEqual(["/api/v1/admin/devices/links", "/api/v1/admin/devices/links/l1", "/api/v1/admin/devices/links/l9"])
  })

  it.each([["the link on screen", true], ["a link minted elsewhere", false]])("when cancelling %s finds nothing, says it may have been used and to check the devices", async (_, own) => {
    let state: unknown = own ? WITH_LINK : { ...LISTED, devices: [HERE], pending_links: [{ id: "l9", expires_in_seconds: 100 }] }
    serve(() => state, (call) => {
      if (call.method !== "DELETE") return mint(call)
      state = { ...LISTED, devices: [HERE, PHONE] }
      return undefined
    })
    await open()
    if (own) {
      click(/Ajouter un appareil/)
      await screen.findByRole("textbox", { name: /Lien/ })
      click(/Annuler ce lien/)
    } else fireEvent.click(document.querySelector("[data-pending=l9] button")!)
    const said = await screen.findByRole("alert")
    expect(said.textContent).toMatch(/utilisé, annulé ou il a expiré.*Vérifiez la liste des appareils/)
    expect(await screen.findByText("Chrome sur Android")).toBeTruthy()
    expect(document.body.innerHTML).not.toContain(CODE)
    expect(document.body.textContent).not.toContain("déjà fait")
  })

  it("keeps saying the link may have been used when the list cannot be read again", async () => {
    let broken = false
    serve(() => WITH_LINK, (call) => {
      if (call.method === "DELETE") { broken = true; return undefined }
      return broken ? { status: 500, body: { code: "internal" } } : mint(call)
    })
    await open()
    fireEvent.click(document.querySelector("[data-pending=l1] button")!)
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/utilisé, annulé.*Lecture impossible/))
  })

  it("says why no link can be made when the terminal holds every place", async () => {
    serve(() => LISTED, (call) => (call.method === "POST" ? { status: 409, body: { code: "too_many_links" } } : undefined))
    await open()
    click(/Ajouter un appareil/)
    expect((await screen.findByRole("alert")).textContent).toMatch(/seize liens.*Annulez-en un/)
  })

  it("removes the link once it is used, and shows the new device", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    let state: unknown = { ...LISTED, devices: [HERE], pending_links: [{ id: "l1", expires_in_seconds: 300 }] }
    serve(() => state, mint)
    await open()
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    state = { ...LISTED, devices: [HERE, PHONE] }
    await act(() => vi.advanceTimersByTimeAsync(6000))
    expect(screen.queryByRole("textbox")).toBeNull()
    expect(screen.getByText("Chrome sur Android")).toBeTruthy()
    expect(document.body.textContent).toMatch(/utilisé, annulé ou il a expiré.*Vérifiez la liste des appareils/)
  })

  it("removes the link once it has expired", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    serve(() => ({ ...LISTED, pending_links: [{ id: "l1", expires_in_seconds: 4 }] }), (call) => (mint(call) ? { status: 201, body: { ...LINK, expires_in_seconds: 4 } } : undefined))
    await open()
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    await act(() => vi.advanceTimersByTimeAsync(5500))
    expect(document.body.innerHTML).not.toContain(CODE)
    expect(document.body.textContent).toContain("a expiré")
  })

  it("disconnects one device only after a confirmation", async () => {
    let devices = LISTED.devices
    serve(() => ({ ...LISTED, devices }), (call) => {
      if (call.method !== "DELETE") return undefined
      devices = [HERE, UNKNOWN]
      return { status: 204 }
    })
    await open()
    fireEvent.click(document.querySelector("[data-device=b2] button")!)
    expect(writes()).toHaveLength(0)
    click(/Oui, déconnecter/)
    await waitFor(() => expect(document.querySelector("[data-device=b2]")).toBeNull())
    expect(writes()[0]).toMatchObject({ method: "DELETE", path: "/api/v1/admin/devices/b2" })
  })

  it("disconnects all the others after a confirmation, and drops the link on screen", async () => {
    let state: unknown = WITH_LINK
    serve(() => state, (call) => {
      if (!call.path.endsWith("/disconnect-others")) return mint(call)
      state = { devices: [HERE], pending_links: [] }
      return { status: 200, body: { disconnected: 2, links_cancelled: 1 } }
    })
    await open()
    click(/Ajouter un appareil/)
    await screen.findByRole("textbox", { name: /Lien/ })
    click(/Déconnecter tous les autres/)
    expect(writes()).toHaveLength(1)
    click(/Oui, tous les déconnecter/)
    expect(await screen.findByText(/2 appareils déconnectés/)).toBeTruthy()
    expect(document.body.innerHTML).not.toContain(CODE)
    expect(screen.queryByRole("button", { name: /Déconnecter tous les autres/ })).toBeNull()
  })

  it("says a lost reply leaves the outcome unknown, and reads the list again", async () => {
    serve(() => LISTED, (call) => (call.method === "DELETE" ? { status: 502 } : undefined))
    await open()
    fireEvent.click(document.querySelector("[data-device=b2] button")!)
    click(/Oui, déconnecter/)
    expect((await screen.findByRole("alert")).textContent).toMatch(/Issue inconnue/)
    expect(calls.filter((call) => call.method === "GET").length).toBeGreaterThan(1)
  })

  it("signs out when this browser is no longer paired", async () => {
    serve(() => LISTED, (call) => (call.method === "POST" ? { status: 401, body: { code: "unauthenticated" } } : undefined))
    await open()
    click(/Ajouter un appareil/)
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })
})
