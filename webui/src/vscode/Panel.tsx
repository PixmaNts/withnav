// The panel: which conversation is on screen, as the host hands it over and saves it.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import { vscode } from "./bridge";
import { Conversation } from "./Conversation";

/** The open conversations (an empty one has no id) and the one on screen. */
interface Tabs {
  sessions: (string | null)[];
  active: number;
}

function savedTabs(saved: Tabs | undefined): Tabs {
  const sessions = saved?.sessions?.length ? saved.sessions : [null];
  return { sessions, active: saved && saved.active >= 0 && saved.active < sessions.length ? saved.active : 0 };
}

export function Panel() {
  const qc = useQueryClient();
  const [panel, setPanel] = useState<{ workspace: string | null; tabs: Tabs } | null>(null);
  const [restarts, setRestarts] = useState(0);
  /** Counts the conversations started anew: each gets a screen of its own, so no draft or file follows. */
  const [started, setStarted] = useState<{ count: number; agent?: string }>({ count: 0 });
  /** Puts `id` in the tab on screen. */
  const open = useCallback((id: string | null) => {
    setPanel((p) => p && { ...p, tabs: { ...p.tabs, sessions: p.tabs.sessions.map((s, i) => (i === p.tabs.active ? id : s)) } });
  }, []);
  /** The count of the screen mounted now, readable by an answer that comes later. */
  const onScreen = useRef(0);
  const startNew = useCallback((agent?: string) => {
    onScreen.current += 1;
    setStarted({ count: onScreen.current, agent });
    open(null);
  }, [open]);
  /** A conversation created by a screen since left is not put back on the new one. */
  const created = useCallback((id: string) => {
    if (onScreen.current === started.count) open(id);
  }, [open, started.count]);

  useEffect(() => {
    const onMessage = ({ data }: MessageEvent) => {
      if (data?.type === "init") setPanel({ workspace: data.workspace, tabs: savedTabs(data.tabs) });
      else if (data?.type === "newSession") startNew();
      else if (data?.type === "restarted") {
        void qc.invalidateQueries();
        setRestarts((n) => n + 1);
      }
    };
    window.addEventListener("message", onMessage);
    vscode.postMessage({ type: "ready" });
    return () => window.removeEventListener("message", onMessage);
  }, [startNew, qc]);

  const tabs = panel?.tabs;
  useEffect(() => {
    if (tabs) vscode.postMessage({ type: "tabs", tabs });
  }, [tabs]);

  if (!panel) return null;
  const session = panel.tabs.sessions[panel.tabs.active] ?? null;
  return <Conversation key={started.count} agent={started.agent} workspace={panel.workspace} session={session} restarts={restarts} onSession={created} onNew={startNew} />;
}
