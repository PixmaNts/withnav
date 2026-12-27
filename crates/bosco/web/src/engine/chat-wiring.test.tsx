// @vitest-environment jsdom
import { afterEach, expect, it } from "vitest"
import { cleanup, render, screen } from "@testing-library/react"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { Markdown, useSkillsQuery, type SessionClient } from "@withnav/chat"

/**
 * nav web's chat is built from webui/src into this page. A hook of that tree must find this page's QueryClient and
 * its Markdown must render with this page's React: two copies of either would throw or render nothing.
 */
afterEach(cleanup)

const client = {
  scope: "assistant",
  skills: async () => ({ skills: [{ name: "demo", description: "**loaded** from the chat entry" }] }),
} as unknown as SessionClient

function Probe() {
  const skills = useSkillsQuery(client, "c1", true)
  return <Markdown text={skills.data?.skills[0]?.description ?? "loading"} />
}

it("renders a webui hook and Markdown with this page's React and QueryClient", async () => {
  render(<QueryClientProvider client={new QueryClient()}><Probe /></QueryClientProvider>)
  const strong = await screen.findByText("loaded")
  expect(strong.tagName).toBe("STRONG")
  expect(strong.parentElement?.textContent).toBe("loaded from the chat entry")
})
