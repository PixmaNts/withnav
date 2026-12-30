// The panel: the open conversations as tabs, kept mounted, and the host's saved copy of them.

import { X } from "@phosphor-icons/react";
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { useSessions } from "../api/queries";
import { sessionTitle } from "../lib/compose";
import { plural } from "../lib/format";
import { vscode } from "./bridge";
import { Conversation } from "./Conversation";
import { Dot, type Status } from "./status";

/** One conversation of the strip. A tab started anew is another one: what its predecessor still awaits does not reach it. */
interface Tab {
  key: number;
  /** Absent until the first message creates the conversation. */
  id: string | null;
  /** The agent `/new <agent>` asked for. */
  agent?: string;
}

/** The tabs as the host keeps them: an empty one has no id. */
interface Saved {
  sessions: (string | null)[];
  active: number;
}

interface State {
  workspace: string | null;
  tabs: Tab[];
  active: number;
}

export function Panel() {
  const qc = useQueryClient();
  const [panel, setPanel] = useState<State | null>(null);
  const [restarts, setRestarts] = useState(0);
  /** What to give the keyboard to once rendered; only a gesture in the panel asks, never a load. */
  const [focus, setFocus] = useState<{ selector: string } | null>(null);
  /** The shown conversation draws its own controls there. */
  const [aside, setAside] = useState<HTMLElement | null>(null);
  const keys = useRef(0);
  const make = (id: string | null, agent?: string): Tab => ({ key: ++keys.current, id, agent });
  /** By tab key: what each tab says of its conversation. */
  const [marks, setMarks] = useState<Record<number, Status | null>>({});
  const rows = useSessions(panel?.workspace ?? null).data ?? [];
  // Once nav is back, what the page asks for is asked again once, whatever the number of tabs.
  const asked = useRef(-1);
  const askAgain = (restart: number) => {
    if (asked.current === restart) return;
    asked.current = restart;
    void qc.invalidateQueries();
  };
  const toPrompt = () => setFocus({ selector: ".vsc-tab[data-shown] textarea" });

  const activate = (key: number) => {
    setPanel((p) => p && { ...p, active: p.tabs.findIndex((t) => t.key === key) });
    toPrompt();
  };
  const change = (key: number, next: (tab: Tab) => Tab) => setPanel((p) => p && { ...p, tabs: p.tabs.map((t) => (t.key === key ? next(t) : t)) });
  const add = (id: string | null) => {
    setPanel((p) => p && { ...p, tabs: [...p.tabs, make(id)], active: p.tabs.length });
    toPrompt();
  };
  /** Closes the tabs `gone` picks; the last one leaves an empty tab. */
  const close = (gone: (tab: Tab) => boolean) => {
    setPanel((p) => {
      if (!p) return p;
      const kept = p.tabs.filter((t) => !gone(t));
      if (!kept.length) return { ...p, tabs: [make(null)], active: 0 };
      const at = kept.indexOf(p.tabs[p.active]!);
      return { ...p, tabs: kept, active: at >= 0 ? at : Math.min(p.active, kept.length - 1) };
    });
  };

  // The page tells the host it is ready once; what the host then says is handled with the latest state.
  const onHost = useRef<(data: any) => void>(() => {});
  onHost.current = (data) => {
    if (data?.type === "init") {
      const saved: Saved | undefined = data.tabs;
      const tabs = (saved?.sessions?.length ? saved.sessions : [null]).map((id) => make(id));
      setPanel({ workspace: data.workspace, tabs, active: saved && tabs[saved.active] ? saved.active : 0 });
    } else if (data?.type === "newSession") add(null);
    else if (data?.type === "restarted") {
      // A tab with a conversation says when nav answers again; without one, ask at once.
      if (!panel?.tabs.some((t) => t.id)) askAgain(restarts + 1);
      setRestarts((n) => n + 1);
    }
  };
  useEffect(() => {
    const onMessage = ({ data }: MessageEvent) => onHost.current(data);
    window.addEventListener("message", onMessage);
    vscode.postMessage({ type: "ready" });
    return () => window.removeEventListener("message", onMessage);
  }, []);

  useEffect(() => {
    if (panel) vscode.postMessage({ type: "tabs", tabs: { sessions: panel.tabs.map((t) => t.id), active: panel.active } satisfies Saved });
  }, [panel?.tabs, panel?.active]);
  useEffect(() => {
    if (focus) document.querySelector<HTMLElement>(focus.selector)?.focus();
  }, [focus]);

  if (!panel) return null;
  const shown = panel.tabs[panel.active]!;
  const row = rows.find((r) => r.id === shown.id);
  return (
    <div className="vsc-panel">
      <div className="vsc-strip">
        <div className="vsc-tabs">
          {panel.tabs.map((tab) => {
            const title = tab.id ? sessionTitle(rows.find((r) => r.id === tab.id)?.title) : "New session";
            const drop = () => close((t) => t.key === tab.key);
            return (
              <div key={tab.key} className="vsc-tabitem" data-active={tab === shown || undefined}>
                <button
                  type="button"
                  data-tab
                  aria-current={tab === shown ? "page" : undefined}
                  title={title}
                  onClick={() => activate(tab.key)}
                  // A middle click closes, and does not start Chromium's scrolling.
                  onMouseDown={(e) => e.button === 1 && e.preventDefault()}
                  onAuxClick={(e) => e.button === 1 && drop()}
                  onKeyDown={(e) => e.key === "Delete" && drop()}
                >
                  {marks[tab.key] && <Dot mark={marks[tab.key]!} />}
                  <span>{title}</span>
                </button>
                <button type="button" className="icon-btn" aria-label={`Close ${title}`} title="Close" onClick={drop}>
                  <X size={12} aria-hidden />
                </button>
              </div>
            );
          })}
        </div>
        {row && <span className="vsc-count">{plural(row.message_count, "msg")}</span>}
        <span className="vsc-aside" ref={setAside} />
      </div>
      <div className="vsc-body">
        <div className="vsc-stack">
          {panel.tabs.map((tab) => (
            // Every tab stays mounted: its draft, images, scroll and stream stay as they are.
            <div key={tab.key} className="vsc-tab" data-shown={tab === shown || undefined}>
              <Conversation
                workspace={panel.workspace}
                session={tab.id}
                agent={tab.agent}
                shown={tab === shown}
                aside={aside}
                restarts={restarts}
                onSession={(id) => change(tab.key, (t) => ({ ...t, id }))}
                onStatus={(status) => setMarks((m) => ({ ...m, [tab.key]: status }))}
                onAnswered={askAgain}
                onNew={(agent) => {
                  change(tab.key, () => make(null, agent));
                  toPrompt();
                }}
              />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
