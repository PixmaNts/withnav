// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { AdminOidc, AdminPassword } from "../admin-api"
import { SignInScreen } from "./sign-in"

/** Administration › Connexion, the identity provider's part. */
type Call = { method: string; path: string; body: unknown }
type Reply = { status: number; body?: unknown; code?: string; errors?: unknown[] }
let calls: Call[] = []

const PASSWORD_OFF: AdminPassword = { on: false, allowed_here: true, current_password_needed: false, replace_seconds_left: null }
const PASSWORD_ON: AdminPassword = { ...PASSWORD_OFF, on: true, current_password_needed: true }
const CALLBACK = "https://bosco.example/api/v1/sign-in/oidc/callback"
const OFF: AdminOidc = { configured: false, linked: false, issuer: null, client_id: null, name: null, problem: null, allowed_here: true, callback: CALLBACK }
const SAVED: AdminOidc = { ...OFF, configured: true, issuer: "https://auth.example", client_id: "assistant", name: "Authelia" }
const LINKED: AdminOidc = { ...SAVED, linked: true }
const ADDRESS = "Adresse du fournisseur"
const SECRET = "client-secret-marker"

function serve(oidc: () => AdminOidc, route: (call: Call) => Reply | undefined = () => undefined, password = PASSWORD_OFF) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = { method: init?.method ?? "GET", path: new URL(String(input), "http://127.0.0.1:8711").pathname.replace("/api/v1/admin/sign-in", ""), body: init?.body ? JSON.parse(String(init.body)) : undefined }
    calls.push(call)
    const reply = route(call) ?? (call.method === "GET" ? { status: 200, body: { password, oidc: oidc() } } : { status: 404, code: "not_found" })
    if (reply.status === 0) throw new TypeError("connection lost")
    if (reply.status === 204) return new Response(null, { status: 204 })
    return new Response(JSON.stringify(reply.code ? { code: reply.code, errors: reply.errors ?? [] } : reply.body), { status: reply.status, headers: { "content-type": reply.code ? "application/problem+json" : "application/json" } })
  }))
}
const leave = vi.fn()
const writes = () => calls.filter((call) => call.method !== "GET")
const open = async (address = "https://bosco.example/") => {
  render(<SignInScreen onSignedOut={() => {}} address={new URL(address)} leave={leave} />)
  const title = await screen.findByRole("heading", { level: 2, name: "Fournisseur d’identité (OIDC)" })
  return within(title.closest("section")!)
}
type Part = Awaited<ReturnType<typeof open>>
const type = (part: Part, label: string, value: string) => fireEvent.change(part.getByLabelText(label), { target: { value } })
const click = (part: Part, name: string) => fireEvent.click(part.getByRole("button", { name }))

afterEach(() => { cleanup(); vi.unstubAllGlobals(); leave.mockReset() })

describe("Administration › Connexion, the identity provider", () => {
  it("is off by default, and shows the exact address to register", async () => {
    serve(() => OFF)
    const part = await open()
    expect(part.getByText("Désactivé")).toBeTruthy()
    expect((part.getByLabelText("Adresse de retour à déclarer chez le fournisseur") as HTMLInputElement).value).toBe(CALLBACK)
    expect(part.queryByRole("button", { name: "Lier mon identité" })).toBeNull()
    expect(part.queryByRole("button", { name: "Désactiver" })).toBeNull()
  })

  it("saves the settings, forgets the secret, and says what is left to do", async () => {
    let oidc = OFF
    serve(() => oidc, (call) => {
      if (call.method !== "PUT") return undefined
      oidc = SAVED
      return { status: 204 }
    })
    const part = await open()
    type(part, ADDRESS, " https://auth.example ")
    type(part, "Identifiant du client", "assistant")
    type(part, "Secret du client", SECRET)
    type(part, "Nom affiché (facultatif)", "Authelia")
    click(part, "Enregistrer")
    expect(await part.findByText("À lier")).toBeTruthy()
    expect(writes()).toEqual([{ method: "PUT", path: "/oidc", body: { issuer: "https://auth.example", client_id: "assistant", client_secret: SECRET, name: "Authelia" } }])
    expect(part.getByText(/Il reste à lier votre identité/).getAttribute("role")).toBe("status")
    expect(part.getByRole("button", { name: "Lier mon identité" })).toBeTruthy()
    expect(document.body.innerHTML).not.toContain(SECRET)
    expect((part.getByLabelText("Secret du client") as HTMLInputElement).value).toBe("")
  })

  it("names what is missing or wrong beside its field", async () => {
    serve(() => OFF, (call) => (call.method === "PUT" ? { status: 422, code: "invalid", errors: [{ path: "/issuer", code: "plain_http", message: "x" }] } : undefined))
    const part = await open()
    click(part, "Enregistrer")
    expect(part.getAllByRole("alert").map((p) => p.textContent)).toEqual(["Saisissez l’adresse du fournisseur.", "Saisissez l’identifiant du client.", "Saisissez le secret du client."])
    expect(document.activeElement).toBe(part.getByLabelText(ADDRESS))
    expect(writes()).toHaveLength(0)
    type(part, ADDRESS, "http://auth.example")
    type(part, "Identifiant du client", "assistant")
    type(part, "Secret du client", SECRET)
    click(part, "Enregistrer")
    await waitFor(() => expect(part.getAllByRole("alert").map((p) => p.textContent)).toEqual(["Le fournisseur doit être en https."]))
  })

  it.each([
    [null, /répond bien comme un fournisseur/],
    ["address", /n’est pas une adresse valable/],
    ["plain_http", /doivent être en https/],
    ["unreachable", /ne répond pas/],
    ["certificate", /certificat/],
    ["not_a_provider", /pas celle d’un fournisseur OpenID Connect/],
    ["issuer_differs", /se présente sous une autre adresse/],
  ])("checks an address and says in plain words what is wrong (%s)", async (problem, said) => {
    serve(() => OFF, (call) => (call.path === "/oidc/check" ? { status: 200, body: { problem, detail: problem && "the technical reason" } } : undefined))
    const part = await open()
    type(part, ADDRESS, "https://auth.example")
    click(part, "Vérifier")
    expect(await part.findByText(said)).toBeTruthy()
    expect(writes()).toEqual([{ method: "POST", path: "/oidc/check", body: { issuer: "https://auth.example" } }])
    expect(part.queryByText("the technical reason") !== null).toBe(problem !== null)
  })

  it("links the identity by going to the provider", async () => {
    serve(() => SAVED, (call) => (call.path === "/oidc/link" ? { status: 200, body: { location: "https://auth.example/authorize?x=1" } } : undefined))
    const part = await open()
    click(part, "Lier mon identité")
    await waitFor(() => expect(leave).toHaveBeenCalledWith("https://auth.example/authorize?x=1"))
    expect(writes()).toEqual([{ method: "POST", path: "/oidc/link", body: {} }])
  })

  it("asks for the current password to link, to change a linked provider and to turn it off", async () => {
    let oidc = LINKED
    serve(() => oidc, (call) => {
      if (call.path === "/oidc/off") { oidc = OFF; return { status: 200, body: { secret_left: false } } }
      return call.method === "PUT" ? { status: 204 } : call.method === "POST" ? { status: 403, code: "wrong_current_password" } : undefined
    }, PASSWORD_ON)
    const part = await open()
    expect(part.getByText("Activé")).toBeTruthy()
    click(part, "Lier une autre identité")
    expect(part.getByRole("alert").textContent).toBe("Saisissez le mot de passe actuel.")
    expect(writes()).toHaveLength(0)
    type(part, "Mot de passe actuel", "wrong")
    click(part, "Lier une autre identité")
    expect(await screen.findByText(/Mot de passe actuel incorrect/)).toBeTruthy()
    type(part, "Mot de passe actuel", "right")
    click(part, "Enregistrer")
    await waitFor(() => expect(writes().at(-1)).toEqual({ method: "PUT", path: "/oidc", body: { issuer: "https://auth.example", client_id: "assistant", name: "Authelia", current_password: "right" } }))
    await screen.findByText(/Réglages enregistrés/)
    type(part, "Mot de passe actuel", "right")
    click(part, "Désactiver")
    click(part, "Oui, désactiver")
    expect(await part.findByText("Désactivé")).toBeTruthy()
    expect(writes().at(-1)).toEqual({ method: "POST", path: "/oidc/off", body: { current_password: "right" } })
  })

  it("asks for the secret again when the address or the client changes, and says the link goes", async () => {
    serve(() => LINKED)
    const part = await open()
    expect(part.queryByText(/il faudra lier de nouveau/i)).toBeNull()
    type(part, "Identifiant du client", "another")
    expect(part.getByText(/il faudra lier de nouveau/i)).toBeTruthy()
    click(part, "Enregistrer")
    expect(part.getByRole("alert").textContent).toBe("Saisissez le secret du client.")
    expect(writes()).toHaveLength(0)
  })

  it.each([
    ["vault_locked", /coffre des secrets est verrouillé/],
    ["secret_missing", /secret du client n’est plus dans le coffre/],
    ["vault_error", /coffre des secrets ne peut pas être lu/],
  ])("says why a linked provider is off (%s)", async (problem, said) => {
    serve(() => ({ ...LINKED, problem }))
    const part = await open()
    expect(part.getByText("En panne")).toBeTruthy()
    expect(part.getByText(said)).toBeTruthy()
  })

  it("says when the secret stayed in the vault", async () => {
    let oidc = LINKED
    serve(() => oidc, (call) => { if (call.path !== "/oidc/off") return undefined; oidc = OFF; return { status: 200, body: { secret_left: true } } })
    const part = await open()
    click(part, "Désactiver")
    click(part, "Oui, désactiver")
    expect(await screen.findByText(/resté, chiffré, dans le coffre verrouillé/)).toBeTruthy()
  })

  it.each([["the page's own address", "http://bosco.example/", OFF], ["the server", "https://bosco.example/", { ...OFF, allowed_here: false }]])("shows no field where %s cannot carry a secret", async (_, address, oidc) => {
    serve(() => oidc)
    const part = await open(address)
    expect(part.queryByLabelText("Secret du client")).toBeNull()
    expect(part.getByText("Impossible à cette adresse")).toBeTruthy()
  })

  it("says when the provider does not answer the link", async () => {
    serve(() => SAVED, (call) => (call.path === "/oidc/link" ? { status: 502, code: "provider_unreachable" } : undefined))
    const part = await open()
    click(part, "Lier mon identité")
    // Beside the button that was pressed, not at the top of a long screen.
    expect((await part.findByText(/Le fournisseur ne répond pas/)).getAttribute("role")).toBe("alert")
    expect(leave).not.toHaveBeenCalled()
  })

  it.each([
    ["account_changed", 409, "Les réglages ou le mot de passe ont changé ailleurs entre-temps. Rien n’a été enregistré : vérifiez l’état ci-dessous.", 2],
    ["plain_http", 403, "Refusé : Bosco ne prend pas de secret à cette adresse. Rien n’a changé.", 1],
    ["brand_new", 409, /^Refusé : /, 1],
    [undefined, 0, "Issue inconnue : la réponse s’est perdue. Vérifiez l’état ci-dessous avant de recommencer.", 2],
  ])("says what became of a refused save: %s", async (code, status, said, reads) => {
    serve(() => SAVED, (call) => (call.method === "PUT" ? { status, code } : undefined))
    const part = await open()
    click(part, "Enregistrer")
    const alert = (await screen.findByRole("alert")).textContent!
    if (typeof said === "string") expect(alert).toBe(said)
    else expect(alert).toMatch(said)
    expect(calls.filter((call) => call.method === "GET")).toHaveLength(reads)
  })

  it("reads again when the server asks for the current password first, so that its field shows", async () => {
    let password = PASSWORD_OFF
    serve(() => SAVED, (call) => {
      if (call.method === "PUT") { password = PASSWORD_ON; return { status: 422, code: "invalid", errors: [{ path: "/current_password", code: "required", message: "x" }] } }
      return call.method === "GET" ? { status: 200, body: { password, oidc: SAVED } } : undefined
    })
    const part = await open()
    click(part, "Enregistrer")
    await waitFor(() => expect(calls.filter((call) => call.method === "GET")).toHaveLength(2))
  })
})
