// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { BackupList } from "./backups"

type Call = { method: string; path: string; headers: Record<string, string>; body?: unknown }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []

const ENTRY = {
  name: "backup-20261222-101500-AB12CD", created_at: "2026-12-22T10:15:00Z", size_bytes: 3_500_000, complete: true, other_version: false, automatic: false, not_included: [] as { kind: string; path: string }[],
  restore_command: "bosco --home NOUVEAU_DOSSIER restore '/home/x/backups/backup-20261222-101500-AB12CD'",
}
const AUTOMATIC = {
  revision: "sha256:1", enabled: true, at: "03:00", keep: 7, running: false,
  next: "2026-12-23T02:00:00Z", last_success: "2026-12-22T02:00:00Z", last_failure: null as unknown,
}
const LISTED = { directory: "/home/x/backups", vault_key_file: "/home/x/.config/withnav-assistant/vault.key", vault_key_credential: null, not_included: [], backups: [ENTRY], automatic: null as unknown }

function serve(state: () => unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      path: new URL(String(input), "http://127.0.0.1:8711").pathname,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
      body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
    }
    calls.push(call)
    const reply = route(call) ?? (call.method === "GET" ? { status: 200, body: state() } : { status: 404, body: { code: "not_found" } })
    const ok = reply.status < 300
    if (reply.status === 502) throw new TypeError("connection lost")
    return {
      ok, status: reply.status,
      headers: new Headers({ "content-type": ok ? "application/json" : "application/problem+json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const writes = () => calls.filter((call) => call.method !== "GET")
const dirty = vi.fn()
const saved = vi.fn()
const open = async () => {
  render(<BackupList onSignedOut={() => {}} onDirty={dirty} onSaved={saved} />)
  await screen.findByText(/\/home\/x\/backups$/)
}
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.clearAllMocks() })

describe("backups", () => {
  it("states what a backup holds, lists each with date and size and its restore command", async () => {
    serve(() => LISTED)
    await open()
    const text = document.body.textContent!
    for (const word of ["conversations", "clés des fournisseurs", "clé du coffre", "vault.key", "3,5 Mo", "2026"]) expect(text).toContain(word)
    expect(text).toContain(ENTRY.restore_command)
    expect(text).toContain("les exécutions non terminées sont arrêtées et rien n’est renvoyé")
    expect(text).toContain("les clés des fournisseurs en clair (auth.json) : elle est aussi privée que le dossier de Bosco")
    expect(document.querySelector("a[href*='backup']")).toBeNull()
  })

  it("writes a backup and reads the list again", async () => {
    let state: unknown = { ...LISTED, backups: [] }
    serve(() => state, (call) => {
      if (call.method !== "POST") return undefined
      state = LISTED
      return { status: 201, body: ENTRY }
    })
    await open()
    expect(document.body.textContent).toContain("Aucune sauvegarde")
    click(/Sauvegarder maintenant/)
    expect(await screen.findByText(/Sauvegarde écrite/)).toBeTruthy()
    expect(writes()[0]).toMatchObject({ method: "POST", path: "/api/v1/admin/backups" })
    expect(writes()[0].headers["x-assistant-request"]).toBe("1")
    expect(document.body.textContent).toContain("3,5 Mo")
  })

  it("deletes only after a confirmation", async () => {
    serve(() => LISTED, (call) => (call.method === "DELETE" ? { status: 204 } : undefined))
    await open()
    click(/^Supprimer$/)
    expect(writes()).toHaveLength(0)
    click(/Supprimer définitivement/)
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0]).toMatchObject({ method: "DELETE", path: `/api/v1/admin/backups/${ENTRY.name}` })
  })

  it("names what is not included, before writing and for each backup", async () => {
    const out = [{ kind: "persona_root", path: "/home/x/project" }]
    serve(() => ({ ...LISTED, not_included: out, backups: [{ ...ENTRY, not_included: [{ kind: "link", path: "/home/x/link" }] }] }))
    await open()
    expect(document.querySelector("[data-not-included=next]")!.textContent).toContain("Non inclus : /home/x/project")
    expect(document.querySelector(`[data-backup="${ENTRY.name}"]`)!.textContent).toContain("Non inclus : /home/x/link")
  })

  it("says consistency holds per database, and names the systemd credential of the vault key", async () => {
    serve(() => ({ ...LISTED, vault_key_file: null, vault_key_credential: "vault-key" }))
    await open()
    const text = document.body.textContent!
    expect(text).toContain("n’est pas un instantané")
    expect(text).toContain("identifiant systemd « vault-key »")
    expect(text).not.toContain("Copie cohérente")
  })

  it.each([["POST", /peut-être encore en cours/], ["DELETE", /peut-être eu lieu/]])("after a lost reply to %s, says the outcome is unknown and reads the list again", async (method, said) => {
    serve(() => LISTED, (call) => (call.method === method ? { status: 502 } : undefined))
    await open()
    if (method === "POST") click(/Sauvegarder maintenant/)
    else { click(/^Supprimer$/); click(/Supprimer définitivement/) }
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
    expect(document.body.textContent).not.toContain("Rien n’a été fait")
    expect(calls.filter((call) => call.method === "GET")).toHaveLength(2)
  })

  it.each([["backup_running", 409, /déjà en cours/], ["backup_location", 409, /dossier des sauvegardes/]])("explains %s", async (code, status, said) => {
    serve(() => LISTED, (call) => (call.method === "POST" ? { status, body: { code } } : undefined))
    await open()
    click(/Sauvegarder maintenant/)
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
  })

  it("tells a backup of another version from one that was cut off", async () => {
    const older = { ...ENTRY, name: "backup-20261201-101500-AB12CE", created_at: null, complete: false, other_version: true }
    const cut = { ...older, name: "backup-20261201-101500-AB12CF", other_version: false }
    serve(() => ({ ...LISTED, backups: [older, cut] }))
    await open()
    const said = (name: string) => document.querySelector(`[data-backup="${name}"] p`)!.textContent
    expect(said(older.name)).toContain("faite par une autre version")
    expect(said(older.name)).not.toContain("incomplète")
    expect(said(cut.name)).toContain("incomplète")
  })

  it("says the copies are on the same disk, names the folder to copy elsewhere, and gives the space used", async () => {
    serve(() => ({ ...LISTED, backups: [ENTRY, { ...ENTRY, name: "backup-auto-20261222-020000-AB12CE", automatic: true }] }))
    await open()
    const text = document.body.textContent!
    expect(text).toContain("sur le même disque")
    expect(text).toContain("ne protègent pas")
    expect(text).toContain("Recopiez ailleurs le dossier /home/x/backups")
    expect(text).toContain("Ne contient pas la clé du coffre")
    expect(text).toContain("Espace utilisé : 7 Mo")
    expect(document.querySelector('[data-backup^="backup-auto"] p')!.textContent).toContain("automatique")
    expect(document.querySelector(`[data-backup="${ENTRY.name}"] p`)!.textContent).not.toContain("automatique")
  })

  it("shows the last success, the next backup and the last failure with its reason", async () => {
    serve(() => ({ ...LISTED, automatic: { ...AUTOMATIC, last_failure: { at: "2026-12-21T02:00:00Z", reason: "backup_location", message: "the folder is a link" } } }))
    await open()
    const text = document.querySelector("[data-section=automatic-backups]")!.textContent!
    expect(text).toMatch(/Dernière réussie : 22 déc\. 2026.*03:00/)
    expect(text).toContain("Si Bosco était éteint à l’heure prévue, la sauvegarde se fait environ une minute après son retour. Une nouvelle")
    expect(text).toMatch(/Prochaine : 23 déc\. 2026.*03:00/)
    expect(text).toMatch(/Dernier échec : 21 déc\. 2026.*03:00.*est un lien/i)
    expect(text).not.toContain("the folder is a link")
  })

  it("says when none succeeded, when they are off, and when one is being written", async () => {
    serve(() => ({ ...LISTED, automatic: { ...AUTOMATIC, enabled: false, next: null, last_success: null, running: true } }))
    await open()
    const text = document.querySelector("[data-section=automatic-backups]")!.textContent!
    expect(text).toContain("Aucune n’a encore réussi")
    expect(text).toContain("Désactivées")
    expect(text).toContain("en cours d’écriture")
  })

  it("saves the hour, the number kept and the switch at the revision read", async () => {
    let automatic = AUTOMATIC
    serve(() => ({ ...LISTED, automatic }), (call) => {
      if (call.method !== "PUT") return undefined
      automatic = { ...AUTOMATIC, revision: "sha256:2", enabled: false, at: "04:30", keep: 3 }
      return { status: 200, body: automatic }
    })
    await open()
    expect(screen.queryByRole("button", { name: /Enregistrer/ })).toBeNull()
    fireEvent.change(screen.getByLabelText(/^Heure/), { target: { value: "04:30" } })
    fireEvent.change(screen.getByLabelText(/Nombre gardé/), { target: { value: "3" } })
    fireEvent.click(screen.getByLabelText(/chaque nuit/))
    expect(dirty).toHaveBeenLastCalledWith(true)
    click(/Enregistrer/)
    expect(await screen.findByText(/Réglage enregistré/)).toBeTruthy()
    expect(writes()).toHaveLength(1)
    expect(writes()[0]).toMatchObject({ method: "PUT", path: "/api/v1/admin/backups", body: { revision: "sha256:1", enabled: false, at: "04:30", keep: 3 } })
    // The page says « enregistré » just before its effect runs: on a loaded machine the effect came later.
    await waitFor(() => expect(dirty).toHaveBeenLastCalledWith(false))
    expect(saved).toHaveBeenCalledTimes(1)
  })

  it("refuses a number out of bounds without a request", async () => {
    serve(() => ({ ...LISTED, automatic: AUTOMATIC }))
    await open()
    fireEvent.change(screen.getByLabelText(/Nombre gardé/), { target: { value: "31" } })
    click(/Enregistrer/)
    expect((await screen.findByRole("alert")).textContent).toMatch(/de 1 à 30/)
    expect(writes()).toHaveLength(0)
  })

  it("keeps an edit and offers to read again when the settings changed elsewhere", async () => {
    let automatic = AUTOMATIC
    serve(() => ({ ...LISTED, automatic }), (call) => (call.method === "PUT" ? { status: 409, body: { code: "settings_changed" } } : undefined))
    await open()
    fireEvent.change(screen.getByLabelText(/Nombre gardé/), { target: { value: "3" } })
    click(/Enregistrer/)
    expect((await screen.findByRole("alert")).textContent).toMatch(/changé ailleurs/)
    expect((screen.getByLabelText(/Nombre gardé/) as HTMLInputElement).value).toBe("3")
    automatic = { ...AUTOMATIC, revision: "sha256:9", keep: 5 }
    click(/Relire/)
    await waitFor(() => expect((screen.getByLabelText(/Nombre gardé/) as HTMLInputElement).value).toBe("5"))
  })

  it("keeps an edit when the list is read again after a backup by hand", async () => {
    serve(() => ({ ...LISTED, automatic: { ...AUTOMATIC } }), (call) => (call.method === "POST" ? { status: 201, body: ENTRY } : undefined))
    await open()
    fireEvent.change(screen.getByLabelText(/Nombre gardé/), { target: { value: "3" } })
    click(/Sauvegarder maintenant/)
    await screen.findByText(/Sauvegarde écrite/)
    expect((screen.getByLabelText(/Nombre gardé/) as HTMLInputElement).value).toBe("3")
  })

  it("lists the backups when the settings cannot be read", async () => {
    serve(() => LISTED)
    await open()
    expect(document.body.textContent).toContain("Les réglages des sauvegardes automatiques sont illisibles")
    expect(document.body.textContent).toContain("3,5 Mo")
  })
})
