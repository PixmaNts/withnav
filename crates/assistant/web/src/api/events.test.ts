import { afterEach, describe, expect, it, vi } from "vitest";
import { openEventStream, sseDecoder } from "./events";

const frame = (seq: number, kind: string) => `id: ${seq}\nevent: ${kind}\ndata: ${JSON.stringify({ seq, kind, entity_id: "e", at: 0, data: {} })}\n\n`;

function body(chunks: string[]): ReadableStream<Uint8Array> {
  const enc = new TextEncoder();
  return new ReadableStream({
    start(c) {
      chunks.forEach((x) => c.enqueue(enc.encode(x)));
      c.close();
    },
  });
}

describe("sseDecoder", () => {
  it("joins frames split across chunks and skips keepalive comments", () => {
    const decode = sseDecoder();
    const all = frame(1, "item.completed") + ":\n\n" + frame(2, "decision.answered");
    expect(decode(all.slice(0, 20))).toEqual([]);
    const out = decode(all.slice(20));
    expect(out.map((f) => [f.id, f.event])).toEqual([["1", "item.completed"], ["2", "decision.answered"]]);
    expect(JSON.parse(out[0]!.data).seq).toBe(1);
  });
});

describe("openEventStream", () => {
  afterEach(() => vi.useRealTimers());

  it("delivers kinds, then reconnects with Last-Event-ID after the stream ends", async () => {
    vi.useFakeTimers();
    const seen: (string | null)[] = [];
    const replies = [body([frame(4, "decision.answered"), frame(5, "item.completed")]), body([frame(6, "evidence.created")])];
    const fetch = vi.fn(async (_u: RequestInfo | URL, init?: RequestInit) => {
      seen.push((init?.headers as Record<string, string>)["Last-Event-ID"] ?? null);
      const next = replies.shift();
      return next ? new Response(next, { status: 200 }) : new Promise<Response>(() => {});
    });
    const changes: string[][] = [];
    const s = openEventStream({ fetch: fetch as unknown as typeof globalThis.fetch, onChanges: (k) => changes.push(k), onUnauthorized: () => {}, backoff: () => 5, coalesceMs: 1 });
    await vi.advanceTimersByTimeAsync(50);
    s.stop();
    expect(seen).toEqual([null, "5", "6"]);
    expect(changes.flat()).toEqual(["decision.answered", "item.completed", "evidence.created"]);
  });

  it("stops on 401 and tells the session", async () => {
    const fetch = vi.fn(async () => new Response("{}", { status: 401 }));
    const lost = vi.fn();
    openEventStream({ fetch: fetch as unknown as typeof globalThis.fetch, onChanges: () => {}, onUnauthorized: lost, backoff: () => 1 });
    await vi.waitFor(() => expect(lost).toHaveBeenCalledOnce());
    await new Promise((r) => setTimeout(r, 20));
    expect(fetch).toHaveBeenCalledOnce();
  });
});
