// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { RetentionSection } from "./retention"

const STATE = { revision: 0, enabled: true, days: 30, last_purge: { at: "2026-12-21T03:00:00Z", runs: 12 }, erased_runs: 40, suspended: null }
type Put = { revision: number; enabled: boolean; days: number; confirmed_runs: number }
let puts: Put[] = []

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {
  status, headers: { "content-type": status < 300 ? "application/json" : "application/problem+json" },
})
const notify = vi.fn()
const onDirty = vi.fn()

async function open(answer: (put: Put) => Response, first: () => Response = () => json(200, STATE)) {
  vi.stubGlobal("fetch", vi.fn(async (_: string, init?: RequestInit) => {
    if (init?.method !== "PUT") return first()
    const put = JSON.parse(String(init.body)) as Put
    puts.push(put)
    return answer(put)
  }))
  render(<RetentionSection onSignedOut={() => {}} notify={notify} onDirty={onDirty} />)
}
const days = () => screen.getByLabelText(/Après combien de jours/) as HTMLInputElement
// jsdom knows no popover, so the open dialog counts as hidden there.
const button = (name: string) => screen.getByRole("button", { name, hidden: true })
const confirmation = () => document.querySelector("[data-section=retention-confirm]")
const saved = (put: Put) => json(200, { ...STATE, revision: put.revision + 1, enabled: put.enabled, days: put.days })

beforeEach(() => { puts = []; notify.mockClear(); onDirty.mockClear(); Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("retention of finished runs", () => {
  it("shows the setting, what is erased and kept, and the last purge with its count", async () => {
    await open(saved)
    await waitFor(() => expect(days().value).toBe("30"))
    const text = document.body.textContent!
    expect(text).toContain("Effacé définitivement :")
    expect(text).toContain("Gardé :")
    expect(text).toContain("Vos conversations, vos tâches et vos workflows ne sont pas touchés.")
    expect(text).toContain("Un événement reçu par plusieurs exécutions garde son contenu jusqu’à l’effacement de la dernière.")
    expect(text).toContain("Un événement qui n’a lancé aucune exécution garde le sien.")
    expect(text).toContain("n’est effacée qu’une fois son incident clos")
    expect(document.querySelector("[data-section=retention-suspended]")).toBeNull()
    const last = document.querySelector("[data-retention-last]")!
    expect(last.querySelector("time")!.dateTime).toBe("2026-12-21T03:00:00Z")
    expect(last.textContent).toContain("détail de 12 exécutions effacé")
    expect(last.textContent).toContain("40 exécutions au total")
    expect(screen.queryByRole("button", { name: "Appliquer cette durée" })).toBeNull()
  })

  it("asks with the number of runs before a shorter duration erases them, and sends that number", async () => {
    await open((put) => put.confirmed_runs < 3
      ? json(409, { code: "retention_unconfirmed", errors: [{ code: "retention_unconfirmed", path: "/confirmed_runs", message: "3" }] })
      : saved(put))
    await waitFor(() => expect(days().value).toBe("30"))
    fireEvent.change(days(), { target: { value: "7" } })
    expect(onDirty).toHaveBeenLastCalledWith(true)
    fireEvent.click(button("Appliquer cette durée"))
    await waitFor(() => expect(confirmation()?.textContent).toContain("Effacer le détail d’au moins 3 exécutions ?"))
    expect(confirmation()!.textContent).toContain("depuis plus de 7 jours")
    expect(confirmation()!.textContent).toContain("La règle continue de s’appliquer")
    fireEvent.click(button("Ne rien effacer"))
    await waitFor(() => expect(confirmation()).toBeNull())
    expect(puts).toEqual([{ revision: 0, enabled: true, days: 7, confirmed_runs: 0 }])
    fireEvent.click(button("Appliquer cette durée"))
    await waitFor(() => expect(confirmation()).toBeTruthy())
    fireEvent.click(button("Effacer ces détails"))
    await waitFor(() => expect(notify).toHaveBeenLastCalledWith({ tone: "ok", text: "Durée de conservation enregistrée." }))
    expect(puts.at(-1)).toEqual({ revision: 0, enabled: true, days: 7, confirmed_runs: 3 })
    expect(onDirty).toHaveBeenLastCalledWith(false)
  })

  it("refuses a duration out of bounds beside the field, without sending it", async () => {
    await open(saved)
    await waitFor(() => expect(days().value).toBe("30"))
    for (const value of ["0", "3651", "1.5", ""]) {
      fireEvent.change(days(), { target: { value } })
      fireEvent.click(button("Appliquer cette durée"))
      expect(screen.getByRole("alert").textContent).toBe("Entrez un nombre entier de jours, de 1 à 3650.")
    }
    expect(puts).toEqual([])
  })

  it("turns the purge off, and reads again after another save won", async () => {
    let attempts = 0
    await open((put) => (attempts++ === 0 ? json(409, { code: "settings_changed", errors: [] }) : saved(put)))
    await waitFor(() => expect(days().value).toBe("30"))
    const off = () => fireEvent.click(screen.getByLabelText("Effacer le détail des exécutions terminées"))
    off()
    fireEvent.click(button("Appliquer cette durée"))
    fireEvent.click(await screen.findByRole("button", { name: "Relire la conservation" }))
    await waitFor(() => expect(screen.queryByRole("button", { name: "Relire la conservation" })).toBeNull())
    off()
    fireEvent.click(button("Appliquer cette durée"))
    await waitFor(() => expect(puts).toHaveLength(2))
    expect(puts[1]).toEqual({ revision: 0, enabled: false, days: 30, confirmed_runs: 0 })
  })

  it("says since when the purge is suspended with both dates, and confirms the date shown only while it holds", async () => {
    const suspendedAt = (clock_at: string) => ({ ...STATE, suspended: { since: "2027-12-22T08:00:00Z", trusted_at: "2026-12-21T09:00:00Z", clock_at } })
    let shown = "2027-12-22T08:30:00Z"
    const confirmed: string[] = []
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (!path.endsWith("/resume")) return json(200, suspendedAt(shown))
      const seen = (JSON.parse(String(init!.body)) as { clock_at: string }).clock_at
      confirmed.push(seen)
      if (seen === "2026-12-22T09:00:00Z") return json(200, STATE)
      shown = "2026-12-22T09:00:00Z"
      return json(409, { code: "clock_moved", errors: [] })
    }))
    render(<RetentionSection onSignedOut={() => {}} notify={notify} onDirty={onDirty} />)
    const banner = () => document.querySelector("[data-section=retention-suspended]")
    const dates = () => [...banner()!.querySelectorAll("time")].map((time) => time.dateTime)
    await waitFor(() => expect(banner()).toBeTruthy())
    expect(dates()).toEqual(["2027-12-22T08:30:00Z", "2026-12-21T09:00:00Z", "2027-12-22T08:00:00Z"])
    expect(banner()!.textContent).toContain("22 décembre 2027")
    expect(banner()!.textContent).toContain("Rien n’est effacé.")
    fireEvent.change(days(), { target: { value: "45" } })
    fireEvent.click(button("La date est correcte, reprendre"))
    await waitFor(() => expect(dates()[0]).toBe("2026-12-22T09:00:00Z"))
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ tone: "bad" }))
    fireEvent.click(button("La date est correcte, reprendre"))
    await waitFor(() => expect(banner()).toBeNull())
    expect(confirmed).toEqual(["2027-12-22T08:30:00Z", "2026-12-22T09:00:00Z"])
    expect(days().value).toBe("45")
  })

  it("names a read that failed, with a retry", async () => {
    let reads = 0
    await open(saved, () => (reads++ === 0 ? json(500, { code: "internal", errors: [] }) : json(200, STATE)))
    fireEvent.click(await screen.findByRole("button", { name: "Relire la conservation" }))
    await waitFor(() => expect(days().value).toBe("30"))
  })
})
