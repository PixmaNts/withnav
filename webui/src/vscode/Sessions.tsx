// The saved conversations of the workspace: nav web's rows, searched, filtered and walked with the keyboard.

import { useRef, useState, type KeyboardEvent } from "react";
import { useWaiting } from "../api/queries";
import type { SessionListEntry } from "../api/types";
import { rootSessions, subagentsOf } from "../components/SessionActions";
import { SessionRows } from "../components/SessionRows";
import { sessionTitle } from "../lib/compose";
import { ranked } from "../lib/search";
import { Dot, type Mark, type Status } from "./status";

const FILTERS = [["all", "All"], ["active", "Active"], ["waiting", "Waiting for you"], ["errors", "Errors"]] as const;
type Filter = (typeof FILTERS)[number][0];

export function Sessions({ rows, markOf, current, onOpen, onDelete }: {
  rows: SessionListEntry[];
  /** The mark of the tab that holds a conversation, if one does. */
  markOf: (id: string) => Status | null | undefined;
  current: string | null;
  onOpen: (id: string) => void;
  onDelete: (row: SessionListEntry) => void;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const search = useRef<HTMLInputElement>(null);
  // A conversation without a tab may still wait for an authorisation: nav tells.
  const waiting = new Set(useWaiting().data?.map((entry) => entry.session_id));
  const mark = (s: SessionListEntry): Mark => markOf(s.id) ?? (waiting.has(s.id) ? "waiting" : s.live ? "live" : "done");
  const matches: Record<Filter, (s: SessionListEntry) => boolean> = {
    all: () => true,
    active: (s) => mark(s) === "running" || mark(s) === "live",
    waiting: (s) => mark(s) === "waiting",
    errors: (s) => mark(s) === "error" || subagentsOf(rows, s.id).some((k) => k.child_status === "failed"),
  };
  const roots = rootSessions(rows).sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  const found = ranked(roots.filter(matches[filter]), query, (s) => sessionTitle(s.title), (s) => s.id);
  // Those waiting for the Captain first; each group keeps the order above.
  const shown = [...found.filter(matches.waiting), ...found.filter((s) => !matches.waiting(s))];

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Enter" && e.target === search.current) {
      e.preventDefault();
      if (shown[0]) onOpen(shown[0].id);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const all = [...e.currentTarget.querySelectorAll<HTMLElement>(".sess:not(.child)")];
      const at = all.indexOf(e.target as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1);
      (at < 0 ? search.current : all[Math.min(at, all.length - 1)])?.focus();
    }
  };

  return (
    <nav className="vsc-list" aria-label="Sessions" onKeyDown={onKeyDown}>
      <input ref={search} type="search" placeholder="Search sessions…" aria-label="Search sessions" value={query} onChange={(e) => setQuery(e.target.value)} />
      <div className="vsc-filters" role="group" aria-label="Filter sessions">
        {FILTERS.map(([id, label]) => (
          <button key={id} type="button" aria-pressed={filter === id} onClick={() => setFilter(id)}>
            {label} {roots.filter(matches[id]).length}
          </button>
        ))}
      </div>
      <SessionRows
        rows={shown}
        childrenOf={(id) => subagentsOf(rows, id)}
        selected={current}
        onOpen={onOpen}
        // A subagent has no screen of its own here: its conversation shows it.
        onOpenChild={(parent) => onOpen(parent)}
        onDelete={onDelete}
        marker={(s) => <Dot mark={mark(s)} />}
      />
      {!shown.length && <p className="muted">{roots.length ? "No matching session." : "No saved session yet."}</p>}
    </nav>
  );
}
