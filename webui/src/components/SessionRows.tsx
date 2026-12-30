// The rows of a conversation list: each root conversation, its subagents below it, and a delete
// button. Props only, so every product lists its conversations the same way; what a row opens and
// deletes is the caller's.

import { Trash } from "@phosphor-icons/react";
import type { ReactNode } from "react";
import type { SessionListEntry } from "../api/types";
import { sessionTitle } from "../lib/compose";
import { dayLabel, plural } from "../lib/format";
import { useChatLabels } from "../session/labels";
import { Crew } from "./Crew";

interface Props {
  rows: SessionListEntry[];
  /** The subagent sessions shown under a row; none when absent. */
  childrenOf?: (id: string) => SessionListEntry[];
  /** The open conversation, when its own transcript is shown. */
  selected: string | null;
  /** The open subagent and its parent, when a subagent's transcript is shown. */
  selectedChild?: { parent: string | null; child: string } | null;
  onOpen: (id: string) => void;
  onOpenChild?: (parent: string, child: string) => void;
  /** Without it, no row can be deleted. */
  onDelete?: (row: SessionListEntry) => void;
  /** Drawn after a row's title (nav: the waiting dot). */
  marker?: (row: SessionListEntry) => ReactNode;
}

export function SessionRows({ rows, childrenOf, selected, selectedChild, onOpen, onOpenChild, onDelete, marker }: Props) {
  return (
    <>
      {rows.map((s) => (
        <SessionRow key={s.id} s={s} kids={childrenOf?.(s.id) ?? []} selected={selected === s.id} selectedChild={selectedChild?.parent === s.id ? selectedChild.child : null}
          onOpen={onOpen} onOpenChild={onOpenChild} onDelete={onDelete} marker={marker} />
      ))}
    </>
  );
}

function SessionRow({ s, kids, selected, selectedChild, onOpen, onOpenChild, onDelete, marker }: { s: SessionListEntry; kids: SessionListEntry[]; selected: boolean; selectedChild: string | null } & Pick<Props, "onOpen" | "onOpenChild" | "onDelete" | "marker">) {
  const labels = useChatLabels();
  const title = sessionTitle(s.title, labels.untitled);
  const remove = onDelete && (() => onDelete(s));
  return (
    <>
      <div className="sess-item" data-selected={selected || undefined}>
        <button
          type="button"
          className="sess"
          aria-current={selected ? "page" : undefined}
          aria-keyshortcuts={remove ? "Delete" : undefined}
          onClick={() => onOpen(s.id)}
          onKeyDown={(e) => {
            if (remove && e.key === "Delete" && !e.altKey && !e.ctrlKey && !e.metaKey) {
              e.preventDefault();
              remove();
            }
          }}
          title={title}
        >
          <span className="title">{title}</span>
          {marker?.(s)}
          {s.yolo && <span className="bypass-badge">⚠ YOLO</span>}
          {!s.yolo && s.permissions_unavailable && <span className="bypass-badge" title={s.permissions_unavailable}>⚠ Permission rules unavailable</span>}
          {s.bypass && <span className="bypass-badge">⚠ bypass</span>}
          <span className="meta">
            {[dayLabel(s.updated_at), plural(s.message_count, "msg"), s.agent, s.model.split("/").pop()].filter(Boolean).join(" · ")}
          </span>
        </button>
        {remove && (
          <button type="button" className="icon-btn sess-del" aria-label={`${labels.deleteConversation} ${title}`} title={`${labels.deleteConversation} (Del)`} onClick={remove}>
            <Trash size={14} aria-hidden />
          </button>
        )}
      </div>
      {kids.map((k) => (
        <button
          key={k.id}
          type="button"
          className="sess child"
          aria-current={selectedChild === k.id ? "page" : undefined}
          onClick={() => onOpenChild?.(s.id, k.id)}
          title={k.title ?? undefined}
        >
          <span className="agent">└ <Crew id={k.agent} /></span>
          {k.yolo && <span className="bypass-badge">⚠ YOLO</span>}
          {!k.yolo && k.permissions_unavailable && <span className="bypass-badge" title={k.permissions_unavailable}>⚠ Permission rules unavailable</span>}
          {k.bypass && <span className="bypass-badge">⚠ bypass</span>}
          <span className="meta">{k.child_status ?? (k.live ? "running" : "")}</span>
        </button>
      ))}
    </>
  );
}
