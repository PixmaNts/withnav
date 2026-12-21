// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { McpScreen } from "./mcp"

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const empty = { revision: "first", applies: "restart", servers: [] }
const reply = (value: object, status = 200) => new Response(JSON.stringify(value), { status })

it("shows the empty list and the restart requirement", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(reply(empty)))
  render(<McpScreen onSignedOut={vi.fn()} />)
  expect(await screen.findByText("Aucun serveur MCP déclaré.")).toBeTruthy()
  expect(screen.getByText(/Vous devez redémarrer/)).toBeTruthy()
})

it("requires repair when the loader refuses the file", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(reply({ code: "mcp_unreadable", diagnostics: [{ message: "field names omitted" }] }, 409)))
  render(<McpScreen onSignedOut={vi.fn()} />)
  expect((await screen.findByRole("alert")).textContent).toContain("Vous devez réparer persona-mcp.json avant de continuer. field names omitted")
  expect(screen.queryByRole("button", { name: /Ajouter/ })).toBeNull()
})

it("shows the exact argv before resending with explicit confirmation", async () => {
  const fetch = vi.fn().mockResolvedValueOnce(reply(empty))
    .mockResolvedValueOnce(reply({ code: "mcp_confirm_command" }, 409))
    .mockResolvedValueOnce(reply(empty, 201))
  vi.stubGlobal("fetch", fetch)
  render(<McpScreen onSignedOut={vi.fn()} />)
  fireEvent.click(await screen.findByRole("button", { name: "Ajouter une commande locale" }))
  fireEvent.change(screen.getByLabelText("Identifiant"), { target: { value: "demo" } })
  fireEvent.change(screen.getByLabelText("Programme"), { target: { value: "/bin/echo" } })
  fireEvent.change(screen.getByLabelText(/Arguments/), { target: { value: "with spaces\n$LITERAL" } })
  fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
  expect((await screen.findByRole("alert")).textContent).toContain('["/bin/echo","with spaces","$LITERAL"]')
  expect(JSON.parse(fetch.mock.calls[1][1].body).confirm_command).toBeUndefined()
  fireEvent.click(screen.getByRole("button", { name: "Confirmer" }))
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
  expect(JSON.parse(fetch.mock.calls[2][1].body)).toMatchObject({ confirm_command: true, command: ["/bin/echo", "with spaces", "$LITERAL"] })
})
