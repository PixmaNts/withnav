// Adapted from webui/src/session/useSessionStream.ts: the same batching and resync handling, following
// the injected Connection instead of a session id resolved by webui's own client. The bypass options
// are dropped (the Coordinator chat does not offer bypass).
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Connection } from "./connection";
import { followSession, type StreamSignal } from "./sse";
import type { Envelope } from "./types";
import { emptyView, reduceAll, type SessionView } from "./reducer";

export type StreamStatus = "idle" | "connecting" | "live" | "reconnecting" | "ended" | "error";

export interface SessionStream {
  view: SessionView;
  status: StreamStatus;
  error: string | null;
  /** The HTTP status of a refused stream (401/403: the credential was not accepted). */
  errorStatus: number | null;
  /** Opens the stream again from the last applied seq. */
  reconnect: () => void;
}

/**
 * Follows one session's events into a {@link SessionView}. Envelopes are
 * batched per animation frame: a fast stream of `llm.delta` would otherwise
 * render once per token.
 */
export function useSessionStream(connection: Connection | null): SessionStream {
  const [view, setView] = useState<SessionView>(emptyView);
  const [status, setStatus] = useState<StreamStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const [errorStatus, setErrorStatus] = useState<number | null>(null);
  const [generation, setGeneration] = useState(0);
  const viewRef = useRef(view);
  viewRef.current = view;
  const pending = useRef<Envelope[]>([]);
  const frame = useRef<number | null>(null);

  // A different session starts from nothing.
  useLayoutEffect(() => {
    pending.current = [];
    setView(emptyView());
    viewRef.current = emptyView();
    setStatus(connection ? "connecting" : "idle");
    setError(null);
  }, [connection]);

  const flush = useCallback(() => {
    frame.current = null;
    const batch = pending.current;
    pending.current = [];
    if (batch.length) setView((current) => reduceAll(current, batch));
  }, []);

  useEffect(() => {
    if (!connection) return;
    const abort = new AbortController();
    const cursor = viewRef.current.lastSeq;
    setStatus("connecting");
    const onSignal = (signal: StreamSignal) => {
      if (abort.signal.aborted) return;
      switch (signal.type) {
        case "envelope":
          pending.current.push(signal.envelope);
          if (frame.current === null) frame.current = requestAnimationFrame(flush);
          break;
        case "connected":
          setStatus("live");
          setError(null);
          setErrorStatus(null);
          break;
        case "reconnecting":
          setStatus("reconnecting");
          break;
        case "resync":
          // The server no longer holds our cursor: drop the projection, the
          // replay that follows rebuilds it.
          pending.current = [];
          setView(emptyView());
          viewRef.current = emptyView();
          break;
        case "ended":
          flush();
          setStatus(signal.reason === "fatal" ? "error" : "ended");
          if (signal.message) setError(signal.message);
          setErrorStatus(signal.status ?? null);
          break;
      }
    };
    void followSession(connection, cursor, onSignal, abort.signal);
    return () => {
      abort.abort();
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
      flush();
    };
  }, [connection, generation, flush]);

  const reconnect = useCallback(() => setGeneration((g) => g + 1), []);
  return { view, status, error, errorStatus, reconnect };
}
