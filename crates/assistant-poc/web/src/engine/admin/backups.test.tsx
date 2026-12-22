// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { BackupList } from "./backups"

type Call = { method: string; path: string; headers: Record<string, string> }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []

const ENTRY = {
  name: "backup-20261222-101500-AB12CD", created_at: "2026-12-22T10:15:00Z", size_bytes: 3_500_000, complete: true, not_included: [] as { kind: string; path: string }[],
  restore_command: "assistant --home NOUVEAU_DOSSIER restore '/home/x/backups/backup-20261222-101500-AB12CD'",
}
const LISTED = { directory: "/home/x/backups", vault_key_file: "/home/x/.config/withnav-assistant/vault.key", vault_key_credential: null, not_included: [], backups: [ENTRY] }

function serve(state: () => unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call: Call = {
      method: init?.method ?? "GET",
      path: new URL(String(input), "http://127.0.0.1:8711").pathname,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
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
const open = async () => {
  render(<BackupList onSignedOut={() => {}} />)
  await screen.findByText(/\/home\/x\/backups$/)
}
const click = (name: RegExp) => fireEvent.click(screen.getByRole("button", { name }))

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("backups", () => {
  it("states what a backup holds, lists each with date and size and its restore command", async () => {
    serve(() => LISTED)
    await open()
    const text = document.body.textContent!
    for (const word of ["conversations", "clés des fournisseurs", "clé du coffre", "vault.key", "3,5 Mo", "2026"]) expect(text).toContain(word)
    expect(text).toContain(ENTRY.restore_command)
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

  it.each([["backup_running", 409, /déjà en cours/], ["insufficient_space", 507, /Espace disque/]])("explains %s", async (code, status, said) => {
    serve(() => LISTED, (call) => (call.method === "POST" ? { status, body: { code } } : undefined))
    await open()
    click(/Sauvegarder maintenant/)
    expect((await screen.findByRole("alert")).textContent).toMatch(said)
  })
})
