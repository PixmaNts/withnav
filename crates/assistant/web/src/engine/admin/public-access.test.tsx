// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { PublicAccessSection } from "./public-access"

const HERE = "http://127.0.0.1:8711"
const PUBLIC = "https://assistant.example"
const NONE = {
  revision: "sha256:a", public_origin: null as string | null, trusted_proxies: [] as string[], problem: null as string | null,
  running: { public_origin: null as string | null, trusted_proxies: [] as string[] }, from_command: [] as string[], listen: "127.0.0.1:8711",
  direct_origins: [HERE, "http://localhost:8711"], restart_needed: false, applies: "restart",
}
type State = typeof NONE
type Put = { revision: string; public_origin: string | null; trusted_proxies: string[] }
let puts: Put[] = []
const notify = vi.fn()
const onDirty = vi.fn()
const onSaved = vi.fn()

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {
  status, headers: { "content-type": status < 300 ? "application/json" : "application/problem+json" },
})
const kept = (put: Put) => json(200, { ...NONE, ...put, revision: "sha256:b", restart_needed: true })

async function open(state: Partial<State> = {}, origin = HERE, answer: (put: Put) => Response = kept) {
  vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
    expect(path).toBe("/api/v1/admin/public-access")
    if (init?.method !== "PUT") return json(200, { ...NONE, ...state })
    expect((init.headers as Record<string, string>)["x-assistant-request"]).toBe("1")
    const put = JSON.parse(String(init.body)) as Put
    puts.push(put)
    return answer(put)
  }))
  render(<PublicAccessSection onSignedOut={() => {}} notify={notify} onDirty={onDirty} onSaved={onSaved} origin={origin} />)
  await screen.findByLabelText("Adresse publique")
}
const address = () => screen.getByLabelText("Adresse publique") as HTMLInputElement
const proxies = () => screen.getByLabelText("Proxys de confiance") as HTMLTextAreaElement
const type = (field: HTMLElement, value: string) => fireEvent.change(field, { target: { value } })
// jsdom knows no popover, so the open dialog counts as hidden there.
const dialogue = () => document.querySelector<HTMLElement>("[data-section=public-access-confirm]")
const asked = async () => { await waitFor(() => expect(dialogue()).toBeTruthy()); return dialogue()! }
const press = (dialog: HTMLElement, name: string) => fireEvent.click(within(dialog).getByRole("button", { name, hidden: true }))
const save = () => fireEvent.click(screen.getByRole("button", { name: "Enregistrer l’adresse et les proxys" }))

beforeEach(() => { Element.prototype.getAnimations ??= () => []; puts = []; notify.mockClear(); onDirty.mockClear(); onSaved.mockClear() })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("the public address and the trusted proxies", () => {
  it("says that webhook calls stop with a public address, before one is saved", async () => {
    await open()
    expect(document.querySelector("[data-section=admin-public-access]")!.textContent).toMatch(/adresse publique.*webhook/i)
  })

  it("asks before saving an address other than the page's, and says how to come back", async () => {
    await open()
    type(address(), PUBLIC)
    type(proxies(), "127.0.0.1\n 172.18.0.0/16 \n\n")
    expect(onDirty).toHaveBeenLastCalledWith(true)
    save()
    const dialog = await asked()
    expect(puts).toEqual([])
    const said = dialog.textContent!
    expect(said).toContain(PUBLIC)
    expect(said).toContain(HERE)
    expect(said).toContain(`install-service --listen 127.0.0.1:8711 --public-origin ${HERE} --force`)
    expect(said).toContain("systemctl --user restart withnav-assistant")
    press(dialog, "Ne rien changer")
    await waitFor(() => expect(dialogue()).toBeNull())
    expect(puts).toEqual([])
    expect(address().value).toBe(PUBLIC)

    save()
    press(await asked(), "Enregistrer cette adresse")
    await waitFor(() => expect(onSaved).toHaveBeenCalled())
    expect(puts).toEqual([{ revision: "sha256:a", public_origin: PUBLIC, trusted_proxies: ["127.0.0.1", "172.18.0.0/16"] }])
    expect(onDirty).toHaveBeenLastCalledWith(false)
    expect(dialogue()).toBeNull()
    expect(document.body.textContent).toContain("Redémarrez l’assistant pour appliquer ce changement.")
  })

  it("saves at once the page's own address, however it is written, and a change of proxies alone", async () => {
    await open({}, PUBLIC)
    type(address(), "https://Assistant.example:443/")
    save()
    await waitFor(() => expect(puts).toHaveLength(1))
    expect(dialogue()).toBeNull()
    cleanup()
    puts = []
    await open({ public_origin: "https://other.example" })
    type(proxies(), "::1")
    save()
    await waitFor(() => expect(puts).toHaveLength(1))
    expect(puts[0]).toMatchObject({ public_origin: "https://other.example", trusted_proxies: ["::1"] })
  })

  it("asks too when removing the address the page is open at, not when the page is open at the machine's own", async () => {
    await open({ public_origin: PUBLIC }, PUBLIC)
    type(address(), "")
    save()
    expect((await asked()).textContent).toContain(HERE)
    cleanup()
    await open({ public_origin: PUBLIC })
    type(address(), " ")
    save()
    await waitFor(() => expect(puts).toHaveLength(1))
    expect(puts[0].public_origin).toBeNull()
  })

  it("puts each refusal at its field, in the owner's words, and keeps what was typed", async () => {
    await open({}, HERE, () => json(400, { code: "invalid", errors: [
      { code: "invalid", path: "/public_origin", message: "x" }, { code: "invalid", path: "/trusted_proxies/1", message: "y" },
    ] }))
    type(address(), "https://assistant.example/app")
    type(proxies(), "127.0.0.1\n0.0.0.0/0")
    save()
    press(await asked(), "Enregistrer cette adresse")
    await waitFor(() => expect(address().getAttribute("aria-invalid")).toBe("true"))
    const said = (field: HTMLElement) => field.getAttribute("aria-describedby")!.split(" ").map((id) => document.getElementById(id)!.textContent).join(" ")
    expect(said(address())).toContain("sans chemin")
    expect(said(proxies())).toContain("0.0.0.0/0")
    expect(document.activeElement).toBe(address())
    expect(proxies().value).toBe("127.0.0.1\n0.0.0.0/0")
    expect(onSaved).not.toHaveBeenCalled()
    type(address(), PUBLIC)
    expect(address().getAttribute("aria-invalid")).toBeNull()
  })

  it("says when the start command wins, when the saved values are wrong and when a restart waits", async () => {
    await open({ from_command: ["public_origin"], running: { public_origin: PUBLIC, trusted_proxies: [] }, problem: "public_access.public_origin: wrong", restart_needed: true }, PUBLIC)
    const text = document.body.textContent!
    expect(text).toContain("--public-origin")
    expect(text).toContain("--from-settings")
    expect(text).toContain(PUBLIC)
    expect(text).toContain("public_access.public_origin: wrong")
    expect(text).toContain("Redémarrez l’assistant")
  })

  it("warns that a public address without a trusted proxy counts every browser as one", async () => {
    await open()
    expect(document.body.textContent).not.toContain("comme un seul")
    type(address(), PUBLIC)
    expect(document.body.textContent).toContain("comme un seul")
    type(proxies(), "127.0.0.1")
    expect(document.body.textContent).not.toContain("comme un seul")
  })

  it("keeps the edit and offers to reload when the settings changed elsewhere", async () => {
    await open({}, HERE, () => json(409, { code: "settings_changed", errors: [] }))
    type(proxies(), "127.0.0.1")
    save()
    await screen.findByRole("button", { name: "Recharger l’adresse" })
    expect(proxies().value).toBe("127.0.0.1")
  })
})
