// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { TimeZoneSection } from "./timezone"

const ZONES = [
  { name: "America/New_York", offset_minutes: -300 },
  { name: "Asia/Kolkata", offset_minutes: 330 },
  { name: "Europe/Paris", offset_minutes: 60 },
  { name: "UTC", offset_minutes: 0 },
]
const STATE = { revision: "sha256:a", timezone: "Europe/Paris", zones: ZONES, differing: [] as { id: string; timezone: string }[] }
let puts: { revision: string; timezone: string }[] = []
const notify = vi.fn()
const onDirty = vi.fn()
const onSaved = vi.fn()

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {
  status, headers: { "content-type": status < 300 ? "application/json" : "application/problem+json" },
})
const saved = (put: { timezone: string }) => json(200, { ...STATE, revision: "sha256:b", timezone: put.timezone, differing: [{ id: "matin", timezone: "Europe/Paris" }] })

async function open(browser: string, answer: (put: { revision: string; timezone: string }) => Response = saved) {
  const real = Intl.DateTimeFormat.prototype.resolvedOptions
  vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockImplementation(function (this: Intl.DateTimeFormat) {
    return { ...real.call(this), timeZone: browser }
  })
  vi.stubGlobal("fetch", vi.fn(async (_: string, init?: RequestInit) => {
    if (init?.method !== "PUT") return json(200, STATE)
    const put = JSON.parse(String(init.body)) as { revision: string; timezone: string }
    puts.push(put)
    return answer(put)
  }))
  render(<TimeZoneSection onSignedOut={() => {}} notify={notify} onDirty={onDirty} onSaved={onSaved} />)
  await screen.findByLabelText("Fuseau horaire")
}
const list = () => screen.getByLabelText("Fuseau horaire") as HTMLSelectElement
const options = () => [...list().options].map((option) => option.textContent)

beforeEach(() => { puts = []; notify.mockClear(); onDirty.mockClear(); onSaved.mockClear() })
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe("the owner's time zone", () => {
  it("lists every zone with its offset now and narrows the list by the search", async () => {
    await open("Europe/Paris")
    expect(list().value).toBe("Europe/Paris")
    expect(options()).toEqual(["America/New_York (UTC−05:00)", "Asia/Kolkata (UTC+05:30)", "Europe/Paris (UTC+01:00)", "UTC (UTC+00:00)"])
    fireEvent.change(screen.getByLabelText("Chercher un fuseau"), { target: { value: "new york" } })
    // The chosen zone stays listed, so the search never changes it.
    expect(options()).toEqual(["America/New_York (UTC−05:00)", "Europe/Paris (UTC+01:00)"])
    expect(list().value).toBe("Europe/Paris")
    expect(screen.queryByRole("button", { name: /de ce navigateur/ })).toBeNull()
    expect(screen.queryByRole("button", { name: "Enregistrer le fuseau" })).toBeNull()
  })

  it("suggests the browser's zone, saves it at the revision read and names the schedules that keep theirs", async () => {
    await open("Asia/Kolkata")
    fireEvent.click(screen.getByRole("button", { name: "Choisir Asia/Kolkata, le fuseau de ce navigateur" }))
    expect(list().value).toBe("Asia/Kolkata")
    expect(onDirty).toHaveBeenLastCalledWith(true)
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer le fuseau" }))
    await waitFor(() => expect(onSaved).toHaveBeenCalled())
    expect(puts).toEqual([{ revision: "sha256:a", timezone: "Asia/Kolkata" }])
    expect(notify).toHaveBeenLastCalledWith({ tone: "ok", text: "Fuseau horaire enregistré, appliqué immédiatement." })
    expect(onDirty).toHaveBeenLastCalledWith(false)
    const text = document.body.textContent!
    expect(text).toContain("gardent le fuseau écrit dans leur planification")
    expect(text).toContain("au plus une fois par date")
    expect(document.querySelector("[data-zone-differing]")!.textContent).toContain("matin : Europe/Paris")
  })

  it("keeps the choice and offers to reload when the setting changed elsewhere", async () => {
    await open("Europe/Paris", () => json(409, { code: "settings_changed", errors: [] }))
    fireEvent.change(list(), { target: { value: "UTC" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer le fuseau" }))
    await screen.findByRole("button", { name: "Recharger le fuseau" })
    expect(document.body.textContent).toContain("Rien n’a été enregistré")
    expect(list().value).toBe("UTC")
    expect(onSaved).not.toHaveBeenCalled()
  })
})
