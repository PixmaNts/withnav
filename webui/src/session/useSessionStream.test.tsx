// @vitest-environment jsdom
// The stream seeds its view from the client it follows: a server without nav's bypass never has
// bypass notices in its transcript.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { SessionClient } from "./client";
import { useSessionStream, type SessionStream } from "./useSessionStream";

const bypassed = (seq: number, enabled: boolean, by: string) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind: "session.bypass", payload: { enabled, by } })}\n\n`;
const frames = bypassed(0, true, "user:http") + bypassed(1, false, "system:resume");
const client = (bypass: boolean) => ({
  bypass,
  events: async () => new Response(frames, { status: 200, headers: { "content-type": "text/event-stream" } }),
  onUnauthorized: () => {},
}) as unknown as SessionClient;

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; });

async function follow(bypass: boolean): Promise<SessionStream> {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  let stream!: SessionStream;
  function Harness() { stream = useSessionStream("s1", { client: client(bypass), once: true }); return null; }
  root = createRoot(document.createElement("div"));
  await act(async () => root!.render(<Harness />));
  await act(async () => { for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 20)); });
  return stream;
}

it("keeps nav's notice of a reopened session's bypass", async () => {
  const stream = await follow(true);
  expect(stream.view.items.map((i) => (i.kind === "notice" ? i.text : i.kind))).toEqual(["Bypass off: the session was reopened"]);
});

it("says nothing of bypass for a client without it", async () => {
  const stream = await follow(false);
  expect(stream.view.lastSeq).toBe(1);
  expect(stream.view.items).toEqual([]);
});

it("keeps the whole history when an event of the old connection arrives as the stream is reloaded", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const event = (seq: number, content: string) => new TextEncoder().encode(`id: ${seq}\ndata: ${JSON.stringify({ seq, kind: "message.received", payload: { source: "user:http", content } })}\n\n`);
  const history = [event(1, "old words")];
  let open!: ReadableStreamDefaultController<Uint8Array>;
  const events = async (_id: string, lastSeq: number | null) => new Response(new ReadableStream<Uint8Array>({
    start(controller) {
      open = controller;
      for (const [at, bytes] of history.entries()) if (at + 1 > (lastSeq ?? 0)) controller.enqueue(bytes);
    },
  }), { status: 200, headers: { "content-type": "text/event-stream" } });
  const live = { bypass: true, events, onUnauthorized: () => {} } as unknown as SessionClient;
  let stream!: SessionStream;
  function Harness() { stream = useSessionStream("s1", { client: live }); return null; }
  root = createRoot(document.createElement("div"));
  const wait = () => new Promise((r) => setTimeout(r, 40));
  await act(async () => root!.render(<Harness />));
  await act(wait);
  await act(async () => {
    stream.reload();
    history.push(event(2, "new words"));
    open.enqueue(history[1]!);
    await wait();
  });
  await act(wait);
  expect(stream.view.items.map((i) => (i.kind === "captain" ? i.text : i.kind))).toEqual(["old words", "new words"]);
});
