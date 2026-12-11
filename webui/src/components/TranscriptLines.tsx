// The transcript's register lines: what `/remember` stored and what a goal check observed. The
// register is nav's; its undo is given through MemoryActionsContext, and a chat without it shows
// the line without undo.

import { Target } from "@phosphor-icons/react";
import { createContext, useContext, useState } from "react";
import { ago } from "../lib/format";
import type { Item } from "../session/reducer";

type Remembered = Extract<Item, { kind: "remembered" }>;
type GoalNote = Extract<Item, { kind: "goal-note" }>;

/** Undo and redo of a remembered item, each answering the item's new version; `changed` runs after either. */
export interface MemoryActions {
  invalidate: (itemId: string, expectedVersion: number) => Promise<{ current_version: number }>;
  restore: (itemId: string, expectedVersion: number) => Promise<{ current_version: number }>;
  changed?: () => Promise<unknown>;
}

export const MemoryActionsContext = createContext<MemoryActions | null>(null);

/**
 * `Remembered: "<title>" · <scope> · undo`. Undo invalidates the item at the version `/remember`
 * stored; the line then offers to restore it. A version the register has moved past is refused by
 * the server, and the line says so instead of undoing something newer.
 */
export function RememberedLine({ item, readOnly }: { item: Remembered; readOnly?: boolean }) {
  const actions = useContext(MemoryActionsContext);
  // The version the next undo or redo names: each change of the item raises it by one.
  const [version, setVersion] = useState(item.version);
  const [removed, setRemoved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function toggle() {
    setBusy(true);
    setError(null);
    try {
      if (!actions) return;
      const next = removed ? await actions.restore(item.itemId, version) : await actions.invalidate(item.itemId, version);
      setVersion(next.current_version);
      setRemoved(!removed);
      await actions.changed?.();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="remembered">
      <span>{removed ? "Removed from memory" : "Remembered"}: “{item.title}”</span>
      <span className="muted"> · {item.scope}</span>
      {!readOnly && actions && (
        <>
          <span className="muted"> · </span>
          <button type="button" className="link-btn" disabled={busy} onClick={() => void toggle()}>
            {removed ? "redo" : "undo"}
          </button>
        </>
      )}
      {item.notice && <div className="muted">{item.notice}</div>}
      {error && <div className="remembered-error" role="alert">{error}</div>}
    </div>
  );
}

/** What a goal check told the agent: marked as an automatic observation, never a Captain message. */
export function GoalNoteBlock({ item }: { item: GoalNote }) {
  const at = Date.parse(item.at);
  return (
    <div className="goal-note">
      <div className="goal-note-head">
        <Target size={13} aria-hidden />
        Goal note
        <span className="muted">· automatic observation, not a Captain message</span>
        {!Number.isNaN(at) && <span className="right muted" title={new Date(at).toLocaleString()}>{ago(at)}</span>}
      </div>
      <div className="goal-note-text">{item.text}</div>
    </div>
  );
}
