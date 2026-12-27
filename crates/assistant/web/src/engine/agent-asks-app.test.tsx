// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { EngineApp } from "./app"

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

it("keeps counting an agent's question and says the read failed when it cannot be read again", async () => {
  Element.prototype.getAnimations ??= () => []
  let failing = false
  location.hash = "#aujourdhui"
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input)
    if (path === "/api/v1/questions") {
      return failing ? new Response("", { status: 500 }) : json({ items: [{ id: "agent:a1", from: "Helper", text: "Attend votre accord : Shelf", kind: "agent", detail: { id: "a1", task_id: "t1", task_title: "Shelf", agent: "Helper", can_allow: true, expires_at: "2026-12-25T11:00:00Z" } }] })
    }
    if (path.startsWith("/api/v1/tasks?") || path.startsWith("/api/v1/cards?")) return json({ items: [], watermark: 0 })
    return new Response("", { status: 404 })
  }))
  const settle = () => act(async () => { for (let i = 0; i < 40; i++) await Promise.resolve() })
  render(<EngineApp onSignedOut={() => {}} />); await settle(); await settle()
  expect(document.querySelector("h1")!.textContent).toBe("1 chose vous attend.")
  failing = true
  await act(async () => { fireEvent.click(screen.getAllByRole("button", { name: /Actualiser/ })[0]) })
  await settle()
  expect(document.querySelector("h1")!.textContent).toBe("1 chose vous attend.")
  expect(document.body.textContent).toMatch(/Lecture échouée|Dernière lecture échouée/)
})
