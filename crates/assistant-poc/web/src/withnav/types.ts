// The WithNav session wire types this page reads, copied from webui/src/api/types.ts. The Rust source
// of truth is crates/withnav-client-api (event.rs EventEnvelope, protocol.rs).

export interface Envelope {
  schema_version: number;
  event_id: string;
  seq: number;
  session_id: string;
  actor_id: string;
  kind: string;
  occurred_at: string;
  causation_id: string | null;
  correlation_id: string | null;
  // The payload differs per kind; the reducer reads it defensively.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  payload: any;
}

export interface ContextSnapshot {
  model: string;
  variant?: string | null;
  window: number;
  window_source: string;
  estimate_total: number;
  input_budget: number;
  percent: number;
  incarnation?: string;
  revision: number;
  breakdown: Record<string, number>;
  last_usage?: { prompt_tokens: number; completion_tokens: number } | null;
}

export interface ImageRef {
  attachment_id: string;
  media_type?: string;
  name?: string;
  size?: number;
  width?: number;
  height?: number;
}

export type ContentBlock =
  | { type: "text"; text: string }
  | { type: "skill"; name: string }
  | { type: "image"; attachment_id: string };
