// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { KeepSheet } from "./keep-sheet"

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

it("says to try again when the conversation could not be read, and keeps a button for it", async () => {
  const fetched = vi.fn(async () => new Response(JSON.stringify({ code: "conversation_unread", errors: [] }), { status: 503, headers: { "content-type": "application/problem+json" } }))
  vi.stubGlobal("fetch", fetched)
  render(<KeepSheet source={{ persona: "coordinator", conversation: "c", call: "d" }} wishes={{}} onClose={() => {}} />)
  await screen.findByText(/réessayez/)
  expect(screen.queryByText("Cette réponse n’est plus dans la conversation.")).toBeNull()
  fireEvent.click(await screen.findByText("Réessayer"))
  await waitFor(() => expect(fetched).toHaveBeenCalledTimes(2))
})
