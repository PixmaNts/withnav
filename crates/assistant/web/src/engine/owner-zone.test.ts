import { afterEach, describe, expect, it, vi } from "vitest"
import { probe } from "./api"
import { setOwnerZone } from "./owner-zone"
import { atFr } from "./reminder-views"
import { dateTimeFr, dayOf } from "./task-words"

afterEach(() => { vi.unstubAllGlobals(); setOwnerZone("Europe/Paris") })

describe("the owner's time zone on the page", () => {
  const instant = "2026-12-21T23:30:00Z"
  it("dates tasks and reminders in the zone the session names", async () => {
    expect(dayOf(instant)).toBe("2026-12-22")
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ via: "cookie", expires_at: "2099-01-01T00:00:00Z", timezone: "America/New_York" }), { status: 200, headers: { "content-type": "application/json" } })))
    await probe()
    expect(dayOf(instant)).toBe("2026-12-21")
    expect(dateTimeFr(instant)).toContain("18:30")
    expect(atFr(instant, new Date(instant))).toBe("à 18:30")
  })
  it("keeps the zone it had when a name is unknown to this browser", () => {
    setOwnerZone("Mars/Olympus")
    expect(dayOf(instant)).toBe("2026-12-22")
  })
})
