// The panel: the open conversations as tabs, kept mounted, and the host's saved copy of them.

import { X } from "@phosphor-icons/react";
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { keys as queryKeys } from "../api/keys";
import { useSessions } from "../api/queries";
import { CommandPalette } from "../components/CommandPalette";
import { DeleteSessionDialog, rootSessions, type DeleteSessionRequest } from "../components/SessionActions";
import { sessionTitle } from "../lib/compose";
import { useMediaQuery } from "../lib/drawer";
import { FavoritesContext, type Favorites } from "../lib/favorites";
import { plural } from "../lib/format";
import { keep, vscode } from "./bridge";
import { Conversation } from "./Conversation";
import { Sessions } from "./Sessions";
import { Dot, type Status } from "./status";

/** One conversation of the strip. A tab started anew is another one: what its predecessor still awaits does not reach it. */
interface Tab {
  key: number;
  /** Absent until the first message creates the conversation. */
  id: string | null;
  /** The agent `/new <agent>` asked for. */
  agent?: string;
  /** The subagent shown over the conversation; not saved. */
  child?: string;
  /** A bypass toggle asked of the closed panel, for this conversation: not taken up yet. */
  bypassAsked?: boolean;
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

const keepTabInView = () => {
  document.querySelector(".vsc-tabitem[data-active]")?.scrollIntoView({ block: "nearest", inline: "nearest" });
};

export function Panel() {
  const qc = useQueryClient();
  const [panel, setPanel] = useState<State | null>(null);
  const [restarts, setRestarts] = useState(0);
  /** What to give the keyboard to once rendered; only a gesture in the panel asks, never a load. */
  const [focus, setFocus] = useState<{ selector: string } | null>(null);
  /** The shown conversation draws its own controls there. */
  const [aside, setAside] = useState<HTMLElement | null>(null);
  const keys = useRef(0);
  const confirmed = useRef(new Set<string>()).current;
  const make = (id: string | null, agent?: string): Tab => ({ key: ++keys.current, id, agent });
  /** By tab key: what each tab says of its conversation. */
  const [marks, setMarks] = useState<Record<number, Status | null>>({});
  const sessions = useSessions(panel?.workspace ?? null).data;
  const rows = sessions ?? [];
  // Once nav is back, what the page asks for is asked again once, whatever the number of tabs.
  const asked = useRef(-1);
  const askAgain = (restart: number) => {
    if (asked.current === restart) return;
    asked.current = restart;
    void qc.invalidateQueries();
  };
  // A wide panel keeps the list beside the conversation unless hidden; a narrow one shows it over it, when asked.
  const wide = useMediaQuery("(min-width: 900px)");
  const [column, setColumn] = useState(() => vscode.getState()?.list !== false);
  const [over, setOver] = useState(false);
  const listed = wide ? column : over;
  const toggleList = () => {
    if (wide) {
      setColumn(!column);
      keep({ list: !column });
    } else setOver(!over);
    if (listed) return;
    void qc.invalidateQueries({ queryKey: queryKeys.sessions(panel?.workspace ?? "") });
    setFocus({ selector: ".vsc-list input" });
  };
  /** The block that says what the editor shows now, and whether messages take it along. */
  const [editor, setEditor] = useState<string>();
  const [attach, setAttach] = useState(() => vscode.getState()?.attach !== false);
  /** The stars the host keeps, for every project. */
  const [starred, setStarred] = useState<Pick<Favorites, "models" | "agents">>({ models: [], agents: [] });
  const favorites: Favorites = { ...starred, toggle: (kind, name) => vscode.postMessage({ type: "toggleFavorite", kind, name }) };
  const [picking, setPicking] = useState(false);
  const [deleting, setDeleting] = useState<DeleteSessionRequest | null>(null);
  const askToDelete = (id: string, title: string | null) => panel?.workspace && setDeleting({ workspace: panel.workspace, id, title });
  /** Back to the conversation on screen. */
  const toPrompt = () => {
    setOver(false);
    setFocus({ selector: ".vsc-tab[data-shown] textarea" });
  };

  const activate = (key: number) => {
    setPanel((p) => p && { ...p, active: p.tabs.findIndex((t) => t.key === key) });
    toPrompt();
  };
  const change = (key: number, next: (tab: Tab) => Tab) => setPanel((p) => p && { ...p, tabs: p.tabs.map((t) => (t.key === key ? next(t) : t)) });
  const add = (id: string | null, child?: string) => {
    setPanel((p) => p && { ...p, tabs: [...p.tabs, { ...make(id), child }], active: p.tabs.length });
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

  /** Shows the conversation's tab, on the conversation itself or on its subagent `child`. */
  const openSession = (id: string, child?: string) => {
    const tab = panel?.tabs.find((t) => t.id === id);
    if (!tab) return add(id, child);
    change(tab.key, (t) => ({ ...t, child }));
    activate(tab.key);
  };

  // The page tells the host it is ready once; what the host then says is handled with the latest state.
  const onHost = useRef<(data: any) => void>(() => {});
  onHost.current = (data) => {
    if (data?.type === "init") {
      const saved: Saved | undefined = data.tabs;
      const tabs = (saved?.sessions?.length ? saved.sessions : [null]).map((id) => make(id));
      setPanel({ workspace: data.workspace, tabs, active: saved && tabs[saved.active] ? saved.active : 0 });
    } else if (data?.type === "editor") setEditor(data.block);
    else if (data?.type === "favorites") setStarred({ models: data.models, agents: data.agents });
    else if (data?.type === "appearance") document.documentElement.style.setProperty("--zoom", String(data.fontSize / 14));
    else if (data?.type === "newSession") add(null);
    // `opening`: the command found the panel closed. It then shows the list, and never hides it.
    else if (data?.type === "showSessions") {
      if (!data.opening || !listed) toggleList();
    } else if (data?.type === "toggleBypass") {
      // A panel on screen: its conversation listens itself.
      // With the tab on screen now: it may have changed once the conversation is taken up.
      if (data.opening) setPanel((p) => p && { ...p, tabs: p.tabs.map((t, i) => (i === p.active ? { ...t, bypassAsked: true } : t)) });
    }
    else if (data?.type === "deleteConversation") setPicking(true);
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
  // The strip scrolls: the tab on screen stays in it, also once its title has arrived and widened it.
  const titleOf = (id: string | null) => (id ? sessionTitle(rows.find((r) => r.id === id)?.title) : "New session");
  const strip = panel?.tabs.map((t) => titleOf(t.id)).join("\n");
  useLayoutEffect(keepTabInView, [panel?.active, strip]);
  // A narrower panel, a wider count or new badges shrink the strip without any of those changing.
  const watchStrip = useCallback((box: HTMLDivElement | null) => {
    if (!box) return;
    const resized = new ResizeObserver(keepTabInView);
    resized.observe(box);
    return () => resized.disconnect();
  }, []);

  if (!panel) return null;
  const shown = panel.tabs[panel.active]!;
  const row = rows.find((r) => r.id === shown.id);
  // The strip may show one tab only: a conversation that waits behind it is told beside it.
  const waiting = panel.tabs.filter((t) => t !== shown && marks[t.key] === "waiting");
  const waitingText = `${plural(waiting.length, "conversation")} waiting for you`;
  return (
    <FavoritesContext.Provider value={favorites}>
    <div className="vsc-panel">
      <div className="vsc-strip">
        <div className="vsc-tabs" ref={watchStrip}>
          {panel.tabs.map((tab) => {
            const title = titleOf(tab.id);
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
        {waiting.length > 0 && (
          <button type="button" className="vsc-waiting" aria-label={waitingText} title={waitingText} onClick={() => activate(waiting[0]!.key)}>
            <Dot mark="waiting" />{waiting.length}
          </button>
        )}
        {row && <span className="vsc-count">{plural(row.message_count, "msg")}</span>}
        <span className="vsc-aside" ref={setAside} />
      </div>
      <div className="vsc-body">
        {listed && (
          <div className="vsc-side" onKeyDown={(e) => e.key === "Escape" && toPrompt()}>
            <Sessions rows={rows} markOf={(id) => { const tab = panel.tabs.find((t) => t.id === id); return tab && marks[tab.key]; }} current={shown.id} onOpen={openSession} onDelete={(s) => askToDelete(s.id, s.title)} />
          </div>
        )}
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
                confirmed={confirmed}
                editor={editor}
                attach={attach}
                bypassAsked={!!tab.bypassAsked}
                onBypassAsked={() => change(tab.key, (t) => ({ ...t, bypassAsked: false }))}
                onAttach={(value) => {
                  setAttach(value);
                  keep({ attach: value });
                }}
                restarts={restarts}
                child={tab.child}
                onChild={(child) => change(tab.key, (t) => ({ ...t, child }))}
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
      {picking && sessions && (
        <CommandPalette
          onClose={() => setPicking(false)}
          root={{
            title: "Delete conversation",
            placeholder: "Choose the conversation to delete…",
            empty: "No saved conversation.",
            items: rootSessions(sessions).map((s) => ({ id: s.id, group: s.agent, label: sessionTitle(s.title), description: plural(s.message_count, "msg"), run: () => askToDelete(s.id, s.title) })),
          }}
        />
      )}
      {deleting && <DeleteSessionDialog request={deleting} onClose={() => setDeleting(null)} onDeleted={(gone) => close((t) => !!t.id && gone.has(t.id))} />}
    </div>
    </FavoritesContext.Provider>
  );
}
