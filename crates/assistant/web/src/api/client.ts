import type {
  Activity, AskMessage, Clock, Conversation, Dataset, Decision, DecisionGraph, EditSuggestions, Persona,
  Route, Routed, Run, SimEvent, SimState, Source, Suggestion, TodaySummary, WorkItem, Workflow, WorkflowEdit,
} from "./types";
import { createMockApi } from "./mock/server";

/**
 * Everything the screens can ask of the assistant. Screens never call it directly: they go
 * through the hooks of ./queries.ts, so swapping the mock for the HTTP API of `crates/assistant`
 * changes this module only.
 */
export interface AssistantApi {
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
  askThread(): Promise<AskMessage[]>;
  ask(text: string): Promise<AskMessage[]>;

  /** Called whenever shared state changes, whoever changed it (the SSE stream of the real API). */
  subscribe(listener: () => void): () => void;

  /** Development controls of the mock: outside events and the data switch. Absent on the real API. */
  dev?: {
    state(): Promise<SimState>;
    simulate(event: SimEvent): Promise<{ narration: string }>;
    setDataset(dataset: Dataset): Promise<void>;
  };
}

export const api: AssistantApi = createMockApi();
