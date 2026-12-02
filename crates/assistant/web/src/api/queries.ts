import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { api } from "./client";
import type { Dataset, SimEvent } from "./types";

// Query keys in one place. Every mutation, and every change pushed by the server (the mock's
// listeners, the real API's event stream), invalidates everything: the state is shared, and one
// answer may change Today, Work, a workflow and a persona card at once.
export const keys = {
  clock: ["clock"] as const,
  today: ["today"] as const,
  decisions: ["decisions"] as const,
  workItems: ["work-items"] as const,
  workItem: (id: string) => ["work-item", id] as const,
  suggestions: ["suggestions"] as const,
  activities: ["activities"] as const,
  sources: ["sources"] as const,
  workflows: ["workflows"] as const,
  workflow: (id: string) => ["workflow", id] as const,
  runs: (id: string) => ["runs", id] as const,
  graph: (id: string) => ["graph", id] as const,
  editSuggestions: (id: string) => ["edit-suggestions", id] as const,
  workflowEdit: (id: string) => ["workflow-edit", id] as const,
  personas: ["personas"] as const,
  routes: ["routes"] as const,
  routed: ["routed"] as const,
  conversations: ["conversations"] as const,
  telegram: ["telegram"] as const,
  ask: ["ask"] as const,
  dev: ["dev"] as const,
};

export const invalidateAll = (qc: QueryClient) => qc.invalidateQueries();

// Which queries a server change kind can affect, by the first segment of the kind. Items feed the
// "your move" cards and persona counts as well as Work; every write also adds a timeline entry.
const ITEM: string[] = ["today", "decisions", "work-items", "work-item", "personas", "activities"];
const AFFECTS: Record<string, string[]> = {
  item: ITEM,
  evidence: ["work-item", "decisions"],
  handoff: ["work-item"],
  reminder: ["work-item", "work-items"],
  undo: ITEM,
  decision: ["today", "decisions", "work-item", "telegram"],
  suggestion: ["today", "suggestions", "work-item", "work-items"],
  activity: ["activities", "work-item", "work-items"],
  source: ["today", "sources", "workflows"],
  persona: ["personas", "routes", "workflows"],
  workflow: ["workflows", "workflow", "runs", "graph", "workflow-edit", "edit-suggestions", "personas"],
  workflow_version: ["workflows", "workflow", "workflow-edit"],
  workflow_edit: ["workflow-edit", "edit-suggestions"],
  workflow_observation: ["graph"],
  workflow_mandate: ["workflows", "workflow", "personas"],
  workflow_version_grant: ["workflows", "workflow", "workflow-edit"],
  run: ["workflows", "workflow", "runs", "graph", "work-item"],
  message: ["ask"],
};

/** The query roots a burst of change kinds touches; null means "refetch everything". */
export function affectedRoots(kinds: string[] | undefined): Set<string> | null {
  if (!kinds) return null;
  const roots = new Set<string>();
  for (const kind of kinds) {
    const hit = AFFECTS[kind.split(".")[0] ?? ""];
    if (!hit) return null;
    hit.forEach((r) => roots.add(r));
  }
  return roots;
}

/** Keeps every query in step with changes made elsewhere (another surface, a simulated event). */
export function useLiveUpdates() {
  const qc = useQueryClient();
  useEffect(
    () =>
      api.subscribe((kinds) => {
        const roots = affectedRoots(kinds);
        void (roots ? qc.invalidateQueries({ predicate: (q) => roots.has(String(q.queryKey[0])) }) : invalidateAll(qc));
      }),
    [qc],
  );
}

export const features = () => api.features;

export const useClock = () => useQuery({ queryKey: keys.clock, queryFn: api.clock });
export const useToday = () => useQuery({ queryKey: keys.today, queryFn: api.today });
export const useDecisions = () => useQuery({ queryKey: keys.decisions, queryFn: api.decisions });
export const useWorkItems = () => useQuery({ queryKey: keys.workItems, queryFn: api.workItems });
export const useWorkItem = (id: string | null) =>
  useQuery({ queryKey: keys.workItem(id ?? ""), queryFn: () => api.workItem(id!), enabled: !!id, retry: false });
export const useSuggestions = () => useQuery({ queryKey: keys.suggestions, queryFn: api.suggestions });
export const useActivities = () => useQuery({ queryKey: keys.activities, queryFn: api.activities });
export const useSources = () => useQuery({ queryKey: keys.sources, queryFn: api.sources });
export const useWorkflows = () => useQuery({ queryKey: keys.workflows, queryFn: api.workflows });
export const useWorkflow = (id: string | null) =>
  useQuery({ queryKey: keys.workflow(id ?? ""), queryFn: () => api.workflow(id!), enabled: !!id, retry: false });
export const useRuns = (id: string | null) =>
  useQuery({ queryKey: keys.runs(id ?? ""), queryFn: () => api.runs(id!), enabled: !!id });
export const useDecisionGraph = (id: string | null) =>
  useQuery({ queryKey: keys.graph(id ?? ""), queryFn: () => api.decisionGraph(id!), enabled: !!id });
export const useEditSuggestions = (id: string | null) =>
  useQuery({ queryKey: keys.editSuggestions(id ?? ""), queryFn: () => api.editSuggestions(id!), enabled: !!id });
export const useWorkflowEdit = (id: string | null) =>
  useQuery({ queryKey: keys.workflowEdit(id ?? ""), queryFn: () => api.workflowEdit(id!), enabled: !!id });
export const usePersonas = () => useQuery({ queryKey: keys.personas, queryFn: api.personas });
export const useRoutes = () => useQuery({ queryKey: keys.routes, queryFn: api.routes });
export const useRouted = () => useQuery({ queryKey: keys.routed, queryFn: api.routed });
export const useConversations = () => useQuery({ queryKey: keys.conversations, queryFn: api.conversations });
export const useTelegram = () => useQuery({ queryKey: keys.telegram, queryFn: () => api.telegram!(), enabled: !!api.telegram, refetchInterval: 30_000 });
export const useAskThread = () => useQuery({ queryKey: keys.ask, queryFn: api.askThread });

/** A mutation that refreshes every query once it settles. */
function useAct<A, R>(fn: (a: A) => Promise<R>) {
  const qc = useQueryClient();
  return useMutation({ mutationFn: fn, onSettled: () => invalidateAll(qc) });
}

export const useAnswerDecision = () => useAct((a: { id: string; optionId: string }) => api.answerDecision(a.id, a.optionId));
export const useUndoDecision = () => useAct((id: string) => api.undoDecision(id));
export const useItemAction = () => useAct((a: { id: string; actionId: string }) => api.itemAction(a.id, a.actionId));
export const useDismissSuggestion = () => useAct((id: string) => api.dismissSuggestion(id));
export const useRestoreSuggestion = () => useAct((id: string) => api.restoreSuggestion(id));
export const useFixSource = () => useAct((a: { id: string; fixId: string }) => api.fixSource(a.id, a.fixId));
export const useStartEdit = () => useAct((a: { workflowId: string; request: string }) => api.startEdit(a.workflowId, a.request));
export const useAnswerEdit = () => useAct((a: { editId: string; optionId: string }) => api.answerEdit(a.editId, a.optionId));
export const useActivateEdit = () => useAct((a: { editId: string; grant: boolean }) => api.activateEdit(a.editId, a.grant));
export const useRevertEdit = () => useAct((editId: string) => api.revertEdit(editId));
export const useDiscardEdit = () => useAct((editId: string) => api.discardEdit(editId));
export const useAsk = () => useAct((text: string) => api.ask(text));

// ---------- development only ----------

export const hasDevTools = () => !!api.dev;
export const useDevState = () => useQuery({ queryKey: keys.dev, queryFn: () => api.dev!.state(), enabled: !!api.dev });
export const useSimulate = () => useAct((e: SimEvent) => api.dev!.simulate(e));
export const useSetDataset = () => useAct((d: Dataset) => api.dev!.setDataset(d));
