// @vitest-environment jsdom
// The rules of a screen around a conversation, as nav web uses them: one controller, whose session changes.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SessionClientContext } from "./client";
import { useChat } from "./useChat";
import { useChatScreen } from "./useChatScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

it("/new plan gives the new conversation to plan, not the one left behind", async () => {
  const posts: { path: string; body: unknown }[] = [];
  vi.stubGlobal("sessionStorage", { getItem: () => null });
  vi.stubGlobal("fetch", async (input: string, init: RequestInit = {}) => {
    const path = new URL(input, "http://nav").pathname;
    if (init.method === "POST") posts.push({ path, body: JSON.parse(String(init.body)) });
    const body = path === "/v1/sessions" ? { session_id: "B" }
      : path === "/v1/models" ? { models: [], default_agent: "build" }
      : path === "/v1/agents" ? { agents: [], default_agent: "build" }
      : path.endsWith("/events") ? undefined
      : { session_id: "A", actor_state: "idle", agent: "build", current_seq: 0 };
    return body ? new Response(JSON.stringify(body)) : new Response(new ReadableStream({ start: (stream) => stream.close() }));
  });
  let chat!: ReturnType<typeof useChat>;
  let screen!: ReturnType<typeof useChatScreen>;
  function Harness() {
    const [session, setSession] = useState<string | null>("A");
    chat = useChat("/work", session, setSession);
    const composer = useRef(null);
    screen = useChatScreen(chat, session, { composer, newSession: () => setSession(null), openModels: () => {}, openPalette: () => {} });
    return null;
  }
  root = createRoot(document.createElement("div"));
  const settle = () => act(async () => { for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 10)); });
  act(() => root!.render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><SessionClientContext.Provider value={null}><Harness /></SessionClientContext.Provider></QueryClientProvider>));
  await settle();
  act(() => screen.clientCommand("new", "plan"));
  await settle();
  await act(async () => void (await chat.send([{ type: "text", text: "go" }])));
  expect(posts[0]).toEqual({ path: "/v1/sessions", body: { workspace: "/work", agent: "plan" } });
  expect(posts.filter((p) => p.path.endsWith("/commands"))).toEqual([]);
});
