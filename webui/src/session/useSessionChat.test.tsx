// @vitest-environment jsdom
// A permission answer from the shared controller: bound to the card's call and turn, and a call the
// review already started is told as such, in the product's words.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { HttpError } from "../api/errors";
import type { SessionClient } from "./client";
import { ChatLabelsContext, NAV_LABELS } from "./labels";
import { emptyView } from "./reducer";
import { useSessionChat, type SessionChat } from "./useSessionChat";

vi.mock("./chatQueries", () => ({
  useSummaryQuery: () => ({ data: { session_id: "s1", actor_state: "idle", read_only: false } }),
  useAgentsQuery: () => ({}), useModelsQuery: () => ({}), 
}));
vi.mock("./useSessionStream", () => ({
  useSessionStream: () => ({ status: "live", seeContext: () => {}, expire: () => {}, view: { ...emptyView(), permissions: { r1: { requestId: "r1", toolCallId: "c", tool: "skill", agent: "coordinator", reason: "", scope: { kind: "", value: "" }, arguments: "{}", callDigest: "d1", turnId: "t1" } } } }),
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; });

/** The controller as it was last rendered. */
let chat: SessionChat;
function mount(over: Partial<SessionClient>, alreadyStarted?: string): SessionChat {
  const client = { context: async () => { throw new Error("no context"); }, ...over } as SessionClient;
  function Harness() { chat = useSessionChat(client, "s1", () => {}); return null; }
  root = createRoot(document.createElement("div"));
  const tree = <QueryClientProvider client={new QueryClient()}><Harness /></QueryClientProvider>;
  act(() => root!.render(alreadyStarted ? <ChatLabelsContext.Provider value={{ ...NAV_LABELS, alreadyStarted }}>{tree}</ChatLabelsContext.Provider> : tree));
  return chat;
}

const started = () => {
  const answerPermission = vi.fn(async () => { throw new HttpError(409, "Conflict", "permission_already_started"); });
  return { client: { scope: "s", bypass: true, answerPermission } as unknown as SessionClient, answerPermission };
};

it("binds the answer to the card's call and turn and says the review already started the call", async () => {
  const { client, answerPermission } = started();
  const chat = mount(client);
  await expect(chat.answerCard("r1", "allow_once")).rejects.toThrow("Already started by Metacognition — it ran once.");
  expect(answerPermission).toHaveBeenCalledWith("s1", "r1", "allow_once", undefined, { callDigest: "d1", turnId: "t1" });
});

it("says it in the product's words", async () => {
  const { client } = started();
  const chat = mount(client, "Déjà lancé par la relecture automatique.");
  await expect(chat.answerCard("r1", "hold")).rejects.toThrow("Déjà lancé par la relecture automatique.");
});

it("names the image the server refuses", async () => {
  const upload = vi.fn(async () => { throw new HttpError(415, "unsupported image type"); });
  mount({ scope: "s", bypass: true, upload, send: vi.fn() } as unknown as SessionClient);
  await act(async () => void (await chat.send([], [new File(["x"], "photo.png", { type: "image/png" })])));
  expect(chat.error).toBe("photo.png: unsupported image type");
});
