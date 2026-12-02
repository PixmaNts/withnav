// Hash routes, so the `assistant` binary can serve one `index.html` with no fallback rule.
//
//   #/today
//   #/work?tab=open|done|all
//   #/work/<item id>
//   #/workflows
//   #/workflows/<workflow id>?tab=workflow|flow|runs
//   #/team
//   #/ask

import { useCallback, useSyncExternalStore } from "react";

export type Screen = "today" | "work" | "detail" | "workflows" | "studio" | "team" | "ask";
export type WorkTab = "open" | "done" | "all";
export type StudioTab = "workflow" | "flow" | "runs";

export interface Route {
  screen: Screen;
  id: string | null;
  workTab: WorkTab;
  studioTab: StudioTab;
}

export function parseRoute(hash: string): Route {
  const [path = "", query = ""] = hash.replace(/^#/, "").split("?");
  const q = new URLSearchParams(query);
  const seg = path.split("/").filter(Boolean);
  const tab = q.get("tab");
  const base: Route = { screen: "today", id: null, workTab: "open", studioTab: "workflow" };
  switch (seg[0]) {
    case "work":
      return seg[1]
        ? { ...base, screen: "detail", id: decodeURIComponent(seg[1]) }
        : { ...base, screen: "work", workTab: tab === "done" || tab === "all" ? tab : "open" };
    case "workflows":
      return seg[1]
        ? { ...base, screen: "studio", id: decodeURIComponent(seg[1]), studioTab: tab === "flow" || tab === "runs" ? tab : "workflow" }
        : { ...base, screen: "workflows" };
    case "team":
      return { ...base, screen: "team" };
    case "ask":
      return { ...base, screen: "ask" };
    default:
      return base;
  }
}

export function formatRoute(r: Partial<Route> & { screen: Screen }): string {
  switch (r.screen) {
    case "work":
      return r.workTab && r.workTab !== "open" ? `#/work?tab=${r.workTab}` : "#/work";
    case "detail":
      return `#/work/${encodeURIComponent(r.id ?? "")}`;
    case "workflows":
      return "#/workflows";
    case "studio":
      return `#/workflows/${encodeURIComponent(r.id ?? "")}${r.studioTab && r.studioTab !== "workflow" ? `?tab=${r.studioTab}` : ""}`;
    case "team":
      return "#/team";
    case "ask":
      return "#/ask";
    default:
      return "#/today";
  }
}

// Where Back goes from a detail screen: the screen the owner came from.
let previous: Route | null = null;
let current: Route = typeof location !== "undefined" ? parseRoute(location.hash) : parseRoute("");

function subscribe(cb: () => void) {
  const on = () => {
    const next = parseRoute(location.hash);
    if (next.screen !== current.screen || next.id !== current.id) previous = current;
    current = next;
    cb();
  };
  window.addEventListener("hashchange", on);
  return () => window.removeEventListener("hashchange", on);
}

const snapshot = () => location.hash;

export function navigate(to: Partial<Route> & { screen: Screen }, opts?: { replace?: boolean }) {
  const hash = formatRoute(to);
  if (opts?.replace) {
    history.replaceState(null, "", hash);
    window.dispatchEvent(new HashChangeEvent("hashchange"));
  } else location.hash = hash;
}

const BACK_LABEL: Record<Screen, string> = { today: "Today", work: "Work", detail: "Work item", workflows: "Workflows", studio: "Workflow", team: "Team", ask: "Ask" };

export function useRoute() {
  const hash = useSyncExternalStore(subscribe, snapshot, () => "");
  const route = parseRoute(hash);
  const from = previous && !(previous.screen === route.screen && previous.id === route.id) ? previous : null;
  const fallback: Screen = route.screen === "studio" ? "workflows" : route.screen === "detail" ? "work" : "today";
  const back = useCallback(() => {
    if (from) navigate(from);
    else navigate({ screen: fallback });
  }, [from, fallback]);
  return { route, from: from?.screen ?? null, back, backLabel: BACK_LABEL[from?.screen ?? fallback] };
}

/** The tab a screen belongs to, for the sidebar and the phone tab bar. */
export function navScreen(route: Route, from: Screen | null): Screen {
  if (route.screen === "detail") return from && ["work", "today", "team", "ask", "workflows"].includes(from) ? from : "work";
  if (route.screen === "studio") return "workflows";
  return route.screen;
}
