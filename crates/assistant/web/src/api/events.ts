// The server's change stream, `GET /v1/events`, read with fetch streaming: the session cookie
// rides along like on any same-origin request, and `Last-Event-ID` resumes after the last
// sequence received. Each change is an invalidation hint; the queries re-read what it touches.

import type { WireEvent } from "./wire";

export interface SseFrame {
  id: string | null;
  event: string | null;
  data: string;
}

/** Incremental text/event-stream decoder: feed chunks, get the complete frames so far. */
export function sseDecoder() {
  let buffer = "";
  return (chunk: string): SseFrame[] => {
    buffer += chunk.replace(/\r\n?/g, "\n");
    const frames: SseFrame[] = [];
    let end: number;
    while ((end = buffer.indexOf("\n\n")) >= 0) {
      const block = buffer.slice(0, end);
      buffer = buffer.slice(end + 2);
      let id: string | null = null;
      let event: string | null = null;
      const data: string[] = [];
      for (const line of block.split("\n")) {
        if (!line || line.startsWith(":")) continue;
        const colon = line.indexOf(":");
        const field = colon < 0 ? line : line.slice(0, colon);
        const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
        if (field === "id") id = value;
        else if (field === "event") event = value;
        else if (field === "data") data.push(value);
      }
      // A keepalive comment has no data: nothing to deliver.
      if (data.length) frames.push({ id, event, data: data.join("\n") });
    }
    return frames;
  };
}

export interface StreamOptions {
  fetch: typeof fetch;
  url?: string;
  /** Called with the kinds received in a burst; replay after a reconnect arrives as one burst. */
  onChanges: (kinds: string[]) => void;
  onUnauthorized: () => void;
  /** Delay before reconnect attempt `n` (from 0). */
  backoff?: (attempt: number) => number;
  /** Coalescing window for bursts, in milliseconds. */
  coalesceMs?: number;
}

/**
 * Keeps one stream open until stopped, reconnecting with backoff and resuming after the last
 * sequence. A `400` means the cursor is ahead of the server's log (a reseeded home): start over
 * from nothing. A `401` stops the stream until the browser is paired again.
 */
export function openEventStream(o: StreamOptions): { stop(): void } {
  const backoff = o.backoff ?? ((n) => Math.min(15_000, 1_000 * 2 ** n));
  const coalesce = o.coalesceMs ?? 60;
  let stopped = false;
  let controller: AbortController | null = null;
  let lastId: string | null = null;
  let pending = new Set<string>();
  let flushTimer: ReturnType<typeof setTimeout> | null = null;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;

  const flush = () => {
    flushTimer = null;
    if (stopped || pending.size === 0) return;
    const kinds = [...pending];
    pending = new Set();
    o.onChanges(kinds);
  };
  const deliver = (kind: string) => {
    pending.add(kind);
    flushTimer ??= setTimeout(flush, coalesce);
  };

  const run = async (attempt: number) => {
    if (stopped) return;
    controller = new AbortController();
    let next = attempt + 1;
    try {
      const headers: Record<string, string> = { Accept: "text/event-stream" };
      if (lastId) headers["Last-Event-ID"] = lastId;
      const res = await o.fetch(o.url ?? "/v1/events", { headers, signal: controller.signal, cache: "no-store" });
      if (res.status === 401) {
        stopped = true;
        o.onUnauthorized();
        return;
      }
      if (res.status === 400 && lastId) {
        lastId = null;
        deliver("reset");
        next = 0;
      } else if (res.ok && res.body) {
        next = 0;
        const reader = res.body.getReader();
        const text = new TextDecoder();
        const decode = sseDecoder();
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          for (const frame of decode(text.decode(value, { stream: true }))) {
            if (frame.id) lastId = frame.id;
            let kind = frame.event ?? "message";
            try {
              kind = (JSON.parse(frame.data) as WireEvent).kind ?? kind;
            } catch {
              // A frame without JSON still says something changed.
            }
            deliver(kind);
          }
        }
      }
    } catch {
      // Network drop or abort: retried below unless stopped.
    }
    if (stopped) return;
    retryTimer = setTimeout(() => void run(next), backoff(Math.max(0, next - 1)));
  };
  void run(0);

  return {
    stop() {
      stopped = true;
      controller?.abort();
      if (flushTimer) clearTimeout(flushTimer);
      if (retryTimer) clearTimeout(retryTimer);
    },
  };
}
