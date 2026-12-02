import type {
  Activity, AskMessage, Clock, Conversation, Dataset, Decision, DecisionGraph, EditSuggestions, Persona,
  Route, Routed, Run, SimEvent, SimState, Source, Suggestion, TodaySummary, WorkItem, Workflow, WorkflowEdit,
} from "./types";
import { createHttpApi } from "./http";

/** What this assistant can do; a screen whose feature is off shows its fallback instead. */
export interface Features {
  /** The Ask conversation with the Coordinator. */
  ask: boolean;
  /** Changing a workflow with the Coordinator: clarify, diff, tests, activate. */
  workflowEdit: boolean;
  /** Telegram routing history on the Team screen. */
  channels: boolean;
}

/** This browser's sign-in to the assistant server. Absent on the mock, which needs none. */
export interface SessionApi {
  check(): Promise<"paired" | "unpaired">;
  /** Exchanges a single-use pairing code (or the whole pairing link) for a session cookie. */
  pair(code: string): Promise<void>;
  logout(): Promise<void>;
  /** Called when the server stops accepting this browser (expired or revoked session). */
  onUnauthorized(listener: () => void): () => void;
}

/**
 * Everything the screens can ask of the assistant. Screens never call it directly: they go
 * through the hooks of ./queries.ts; ./http.ts implements it over the server, ./mock over the
 * demo household.
 */
export interface AssistantApi {
  features: Features;
  session?: SessionApi;

  clock(): Promise<Clock>;
  today(): Promise<TodaySummary>;

  /** Every decision the UI may still show: open ones and those closed recently. */
  decisions(): Promise<Decision[]>;
  answerDecision(id: string, optionId: string): Promise<Decision>;
  undoDecision(id: string): Promise<Decision>;

  workItems(): Promise<WorkItem[]>;
  workItem(id: string): Promise<WorkItem>;
  /** An item action that is not a decision answer; may return a line to show. */
  itemAction(id: string, actionId: string): Promise<{ message: string | null }>;

  suggestions(): Promise<Suggestion[]>;
  dismissSuggestion(id: string): Promise<Suggestion>;
  restoreSuggestion(id: string): Promise<Suggestion>;

  activities(): Promise<Activity[]>;
  sources(): Promise<Source[]>;
  fixSource(id: string, fixId: string): Promise<Source>;

  workflows(): Promise<Workflow[]>;
  workflow(id: string): Promise<Workflow>;
  runs(workflowId: string): Promise<Run[]>;
  decisionGraph(workflowId: string): Promise<DecisionGraph | null>;
  editSuggestions(workflowId: string): Promise<EditSuggestions>;
  /** The edit in progress for a workflow, if any. */
  workflowEdit(workflowId: string): Promise<WorkflowEdit | null>;
  startEdit(workflowId: string, request: string): Promise<WorkflowEdit>;
  answerEdit(editId: string, optionId: string): Promise<WorkflowEdit>;
  activateEdit(editId: string, grant: boolean): Promise<WorkflowEdit>;
  revertEdit(editId: string): Promise<WorkflowEdit>;
  discardEdit(editId: string): Promise<void>;

  personas(): Promise<Persona[]>;
  routes(): Promise<Route[]>;
  routed(): Promise<Routed[]>;
  conversations(): Promise<Conversation[]>;
  telegram?(): Promise<TelegramChannel>;
  askThread(): Promise<AskMessage[]>;
  ask(text: string): Promise<AskMessage[]>;

  /**
   * Called whenever shared state changes, whoever changed it. The server's event stream passes
   * the change kinds it saw, so only the affected queries refetch; no kinds means "anything".
   */
  subscribe(listener: (kinds?: string[]) => void): () => void;

  /** Development controls of the mock: outside events and the data switch. Absent on the real API. */
  dev?: {
    state(): Promise<SimState>;
    simulate(event: SimEvent): Promise<{ narration: string }>;
    setDataset(dataset: Dataset): Promise<void>;
  };
}

export interface TelegramChannel {
  enabled: boolean;
  health: { status: string; error: string | null; last_poll_at: number | null; gap_at: number | null; retry_at: number | null; poll_scope: "unattributed"; ambiguous_sends: number | null; failed_deliveries: number | null; unattributed_repairs_omitted: boolean; repair_needed: { kind: string; topic_id: number | null; persona_id: string | null }[] };
  routes: { topic_id: number; persona_id: string }[];
  history: { id: number; topic_id: number; delivery_state: string; done_outcome: "sent" | "retired" | null; kind: "decision" | "notification"; decision_status: string | null; answered_via: string | null; persona_id: string | null; recorded_at: number | null }[];
}

// `npm run dev` and the tests run on the mock; a build, or `VITE_API=http`, talks to the server.
// The flag is a build-time constant, so a production bundle carries no mock data.
export const api: AssistantApi = __ASSISTANT_MOCK__ ? (await import("./mock/server")).createMockApi() : createHttpApi();
