// nav web's register lines: the shared lines (`TranscriptLines.tsx`) with undo bound to nav's memory
// register.

import { useQueryClient } from "@tanstack/react-query";
import { useMemo, type ReactNode } from "react";
import { api } from "../api/client";
import { registerChanged } from "../api/queries";
import type { Item } from "../session/reducer";
import { MemoryActionsContext, RememberedLine as Line, type MemoryActions } from "./TranscriptLines";

export { GoalNoteBlock } from "./TranscriptLines";

/** Undo and redo against nav's register; the lists that show the item are read again after. */
export function NavMemoryActions({ children }: { children: ReactNode }) {
  const qc = useQueryClient();
  const actions = useMemo<MemoryActions>(() => ({
    invalidate: (itemId, expectedVersion) => api.invalidateMemory(itemId, { expected_version: expectedVersion }),
    restore: (itemId, expectedVersion) => api.restoreMemory(itemId, { expected_version: expectedVersion }),
    changed: () => registerChanged(qc),
  }), [qc]);
  return <MemoryActionsContext.Provider value={actions}>{children}</MemoryActionsContext.Provider>;
}

type Remembered = Extract<Item, { kind: "remembered" }>;

/** The Remembered line with undo against nav's register. */
export function RememberedLine(props: { item: Remembered; readOnly?: boolean }) {
  return <NavMemoryActions><Line {...props} /></NavMemoryActions>;
}
