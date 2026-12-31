import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { followSession, type StreamSignal } from "../api/sse";
import type { ContextSnapshot, Envelope } from "../api/types";
import { SessionClientContext, type SessionClient } from "./client";
import { emptyView, reduceAll, withContext, withExpired, type SessionView } from "./reducer";
import { useChatWords } from "./labels";

export type StreamStatus = "idle" | "connecting" | "live" | "reconnecting" | "ended" | "error";

export interface SessionStream {
  view: SessionView;
  status: StreamStatus;
  error: string | null;
  /** Opens the stream again from the last applied seq (after a resume). */
  reconnect: () => void;
  /** Drops the view and reads the whole stream again: a restarted server does not go on from our seq. */
  reload: () => void;
  /** A context snapshot read back: what the live-only events said while not connected. */
  seeContext: (sessionId: string, snapshot: ContextSnapshot) => void;
  expire: (requestId: string) => void;
}

/**
 * Follows one session's events into a {@link SessionView}. Envelopes are
 * batched per animation frame: a fast stream of `llm.delta` would otherwise
 * render once per token. `once` is for a conversation known to be stopped:
 * its replay ends and is not retried. The stream is opened by `client`, else
 * by the SessionClient provided above.
 */
export function useSessionStream(
  sessionId: string | null,
   options: { client?: SessionClient; once?: boolean; ready?: boolean; bypass?: boolean; bypassSeq?: number; onEnvelope?: (envelope: Envelope) => void } = {},
): SessionStream {
  const provided = useContext(SessionClientContext);
  const client = options.client ?? provided;
  // Read when a connection opens, not a dependency of it: a product that builds a new client
  // object on a render (nav's, per workspace) must not reopen the stream and replay its events.
  const words = useChatWords();
  const wordsRef = useRef(words);
  wordsRef.current = words;
  const clientRef = useRef(client);
  clientRef.current = client;
  const [view, setView] = useState<SessionView>(emptyView);
  const [status, setStatus] = useState<StreamStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const [generation, setGeneration] = useState(0);
  const viewRef = useRef(view);
  viewRef.current = view;
  const pending = useRef<Envelope[]>([]);
  const frame = useRef<number | null>(null);
  const connection = useRef<AbortController | null>(null);
  const onEnvelope = useRef(options.onEnvelope);
  onEnvelope.current = options.onEnvelope;
  const sessionRef = useRef(sessionId);
  const snapshot = useRef(options);
  snapshot.current = options;
  const seed = useCallback(() => ({ ...emptyView(), bypass: snapshot.current.bypass === true, bypassSeq: snapshot.current.bypassSeq ?? -1, bypassNotices: clientRef.current?.bypass ?? true, words: wordsRef.current.transcript }), []);
  useEffect(() => {
    setView((current) => (options.bypassSeq ?? -1) >= current.bypassSeq ? { ...current, bypass: options.bypass === true, bypassSeq: options.bypassSeq ?? -1 } : current);
  }, [options.bypass, options.bypassSeq]);

  // A different session starts from nothing.
  if (sessionRef.current !== sessionId) {
    sessionRef.current = sessionId;
    pending.current = [];
  }
  useLayoutEffect(() => {
    setView(seed());
    viewRef.current = seed();
    setStatus(sessionId ? "connecting" : "idle");
    setError(null);
  }, [sessionId]);

  const flush = useCallback(() => {
    frame.current = null;
    const batch = pending.current;
    pending.current = [];
    if (batch.length) setView((current) => reduceAll(current, batch));
  }, []);

  const ready = options.ready ?? true;
  const once = options.once ?? false;
  useEffect(() => {
    const opener = clientRef.current;
    if (!sessionId || !ready || !opener) return;
    const abort = new AbortController();
    connection.current = abort;
    const cursor = viewRef.current.lastSeq;
    setStatus("connecting");
    const onSignal = (signal: StreamSignal) => {
      if (abort.signal.aborted) return;
      switch (signal.type) {
        case "envelope":
          pending.current.push(signal.envelope);
          onEnvelope.current?.(signal.envelope);
          if (frame.current === null) frame.current = requestAnimationFrame(flush);
          break;
        case "connected":
          setStatus("live");
          setError(null);
          break;
        case "reconnecting":
          setStatus("reconnecting");
          break;
        case "resync":
          // The server no longer holds our cursor: drop the projection, the
          // replay that follows rebuilds it.
          pending.current = [];
           setView(seed());
           viewRef.current = seed();
          break;
        case "ended":
          flush();
          setStatus(signal.reason === "fatal" ? "error" : "ended");
          if (signal.message) setError(signal.message);
          break;
      }
    };
    const open = (lastSeq: number | null, signal: AbortSignal) => opener.events(sessionId, lastSeq, signal);
    void followSession(open, cursor, onSignal, abort.signal, { once, onUnauthorized: () => opener.onUnauthorized() });
    return () => {
      abort.abort();
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
      flush();
    };
  }, [sessionId, ready, once, generation, flush]);

  const reconnect = useCallback(() => setGeneration((g) => g + 1), []);
  const reload = useCallback(() => {
    // The connection lives until the next render: an event it delivered until then would land in the
    // emptied view, and the new stream would start after it, without the history.
    connection.current?.abort();
    pending.current = [];
    viewRef.current = seed();
    setView(viewRef.current);
    reconnect();
  }, [seed, reconnect]);
  const seeContext = useCallback((id: string, context: ContextSnapshot) => {
    if (sessionRef.current === id) setView((current) => withContext(current, context));
  }, []);
  const expire = useCallback((requestId: string) => setView((current) => withExpired(current, requestId)), []);
  return { view, status, error, reconnect, reload, seeContext, expire };
}
