// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { PairingPrompt } from "./app"
import { exchange } from "./api"
import { assistantSessionClient } from "./conversation-client"
import { mcpRequest } from "./admin/mcp-api"
import { OriginRefused, clearOriginRefused } from "./origin-refused"

afterEach(() => { cleanup(); clearOriginRefused(); vi.unstubAllGlobals() })

const refuse = (code: string) => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code, errors: [] }), {
  status: 403, headers: { "content-type": "application/problem+json" },
})))

it.each([
  ["a pairing", () => exchange("code")],
  ["a conversation", () => assistantSessionClient("coordinator", () => {}).create({})],
  ["an MCP server", () => mcpRequest("POST", undefined, {})],
])("says why %s was refused at this address, and which setting corrects it", async (_, action) => {
  render(<OriginRefused />)
  refuse("csrf")
  await act(async () => { await action().catch(() => {}) })
  expect(screen.queryByRole("alert")).toBeNull()
  refuse("origin")
  await act(async () => { await action().catch(() => {}) })
  const said = screen.getByRole("alert").textContent!
  expect(said).toContain(location.origin)
  expect(said).toContain("Adresse publique")
  expect(said).toContain(`--public-origin ${location.origin}`)
  fireEvent.click(screen.getByRole("button", { name: "Fermer" }))
  expect(screen.queryByRole("alert")).toBeNull()
})

it("says it on the pairing screen, the first one a new address shows", async () => {
  refuse("origin")
  await exchange("code").catch(() => {})
  render(<PairingPrompt problem="refus" />)
  // The screen first asks which ways are open.
  await screen.findByRole("heading", { name: "Appairer ce navigateur" })
  expect(document.body.textContent).toContain(`--public-origin ${location.origin}`)
})
