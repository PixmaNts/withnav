// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { ExtensionRequest } from "./card"
import { HELLO_MS, OwnPage, PING_MS, SILENT_MS } from "./page"
import type { EngineCard } from "../engine/api"

const FROZE = /La dernière fois, cette page a été interrompue/

beforeEach(() => {
  vi.useFakeTimers()
  localStorage.clear()
  window.name = ""
  vi.stubGlobal("fetch", async () => new Response(JSON.stringify({ address: "/api/v1/extension-page/one" }), { headers: { "content-type": "application/json" } }))
})
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals() })

const tab = async () => {
  const shown = render(<OwnPage id="trip" title="Voyage" view="page" version={1} data={{}} native={<p>Affichage de Bosco</p>} />)
  await act(async () => { await vi.advanceTimersByTimeAsync(10) })
  return { ...shown, frame: () => shown.container.querySelector("iframe") }
}
const says = async (frame: HTMLIFrameElement, kind: string) => {
  await act(async () => { window.dispatchEvent(new MessageEvent("message", { data: { bosco: kind }, source: frame.contentWindow })) })
}
const lasts = async (ms: number) => { await act(async () => { await vi.advanceTimersByTimeAsync(ms) }) }

describe("a page of its own", () => {
  it("gives way to the display when its author's script drew nothing, though the helper answers", async () => {
    const one = await tab()
    const frame = one.frame()!
    await says(frame, "hello")
    for (let at = 0; at < HELLO_MS + PING_MS; at += PING_MS) { await says(frame, "alive"); await lasts(PING_MS) }
    expect(one.frame()).toBeNull()
    expect(screen.getByText("Affichage de Bosco")).toBeTruthy()
  })

  it("stays once it said it drew", async () => {
    const one = await tab()
    await says(one.frame()!, "hello")
    await says(one.frame()!, "drawn")
    for (let at = 0; at < HELLO_MS + PING_MS; at += PING_MS) { await says(one.frame()!, "alive"); await lasts(PING_MS) }
    expect(one.frame()).not.toBeNull()
  })

  it("remembers a frozen tab although another tab of the same page was closed", async () => {
    const healthy = await tab()
    await tab()
    healthy.unmount()
    // The other tab froze: nothing of it runs while the time passes.
    vi.setSystemTime(Date.now() + SILENT_MS + 1_000)
    const next = await tab()
    expect(screen.getByText(FROZE)).toBeTruthy()
    expect(next.frame()).toBeNull()
    expect(screen.getByRole("button", { name: "Voir avec sa mise en page" })).toBeTruthy()
  })

  it("says nothing of a tab that runs, nor twice of one that froze", async () => {
    await tab()
    const second = await tab()
    expect(second.frame()).not.toBeNull()
    cleanup()
    localStorage.setItem("assistant.page.open.trip/page/1#gone", String(Date.now() - SILENT_MS))
    await tab()
    expect(screen.getByText(FROZE)).toBeTruthy()
    cleanup()
    expect((await tab()).frame()).not.toBeNull()
  })

  it("is marked before the frame has its address", async () => {
    const marks: number[] = []
    const given = Element.prototype.setAttribute
    vi.spyOn(HTMLIFrameElement.prototype, "setAttribute").mockImplementation(function (this: HTMLIFrameElement, name: string, value: string) {
      if (name === "src") marks.push(Object.keys(localStorage).filter((k) => k.startsWith("assistant.page.open.trip/page/1#")).length)
      given.call(this, name, value)
    })
    await tab()
    vi.restoreAllMocks()
    expect(marks).toEqual([1])
  })

  it("keeps its author and « N’y tapez jamais un mot de passe » pinned above the frame", async () => {
    const one = await tab()
    const header = one.container.querySelector("[data-page-header]")!
    expect(header.textContent).toContain("Page écrite par l’extension « Voyage », version 1")
    expect(header.textContent).toContain("N’y tapez jamais un mot de passe.")
    expect(header.textContent).toContain("Voir sans mise en page")
    expect(header.className).toContain("sticky")
    expect(header.contains(one.frame())).toBe(false)
  })
})

describe("the files of a card", () => {
  const before = Array.from({ length: 40 }, (_, i) => `line ${i}`).join("\n")
  const card = { id: "card-1", state: "pending", options: ["approve"], binding: "b", change: { sentence: "Une page.", proposed_hash: "abcdef0123", does: "Une page." } } as unknown as EngineCard

  it("gives each changed file whole beside its difference", async () => {
    vi.useRealTimers()
    vi.stubGlobal("fetch", async () => new Response(JSON.stringify({ card_id: "card-1", id: "trip", title: "Voyage", version: 2, base_version: 1, sentence: "Une page.", abilities: [], added: [], dropped: [], evidence: {}, files: [{ name: "page.html", text: `${before}\nnew`, old: before }] }), { headers: { "content-type": "application/json" } }))
    render(<ExtensionRequest card={card} sending={false} onAnswer={() => {}} />)
    fireEvent.click(await screen.findByText(/Le code/))
    expect(document.querySelector("pre")!.textContent).not.toMatch(/line 3(?!\d)/)
    const whole = screen.getByText("Voir le fichier entier").closest("details")!
    expect(whole.querySelector("pre")!.textContent).toBe(`${before}\nnew`)
    const old = screen.getByText("Voir le fichier d’avant").closest("details")!
    expect(old.querySelector("pre")!.textContent).toBe(before)
  })
})
