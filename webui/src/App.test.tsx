// @vitest-environment jsdom
// nav web's chat page: what it shows of the conversations it lists.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
afterEach(() => vi.unstubAllGlobals());

it("shows the open conversation's message count beside its title, and its row's agent and model", async () => {
  const row = { id: "A", title: "Fix the basket", created_at: "2026-12-30T10:00:00Z", updated_at: "2026-12-30T10:00:00Z", message_count: 12, agent: "plan", model: "gateway/vendor/m-one", live: false, read_only: false };
  vi.stubGlobal("fetch", async (input: string) => {
    const path = new URL(input, "http://nav").pathname;
    if (path.endsWith("/events")) return new Response("");
    const body = path === "/v1/sessions" ? { sessions: [row] }
      : path === "/v1/settings" ? { fields: [] }
      : path === "/v1/projects" ? { projects: [] }
      : path === "/v1/agents" ? { agents: [], default_agent: "build" }
      : path === "/v1/sessions/A" ? { session_id: "A", actor_state: "stopped", workspace: "/work", agent: "plan", model: row.model, current_seq: 0 }
      : {};
    return new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
  });
  window.location.hash = "#/chat?ws=%2Fwork&s=A";
  const page = document.body.appendChild(document.createElement("div"));
  const root = createRoot(page);
  act(() => root.render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><App /></QueryClientProvider>));
  await act(async () => { for (let i = 0; i < 6; i++) await new Promise((resolve) => setTimeout(resolve, 10)); });
  expect(page.querySelector(".topbar")!.textContent).toContain("Fix the basket12 msgs");
  expect(page.querySelector(".sidebar .sess")!.textContent).toContain("12 msgs · plan · m-one");
  act(() => root.unmount());
});
