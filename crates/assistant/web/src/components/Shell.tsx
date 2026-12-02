import NumberFlow from "@number-flow/react";
import { CaretLeftIcon, ChatTextIcon, FlowArrowIcon, ListBulletsIcon, SignOutIcon, SunIcon, UsersIcon, type Icon as PIcon } from "@phosphor-icons/react";
import { useDecisions, useSources, useWorkflows } from "@/api/queries";
import { navigate, navScreen, useRoute, type Screen } from "@/lib/router";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { SectionLabel } from "./Chip";
import { useWorkflow } from "@/api/queries";
import { api } from "@/api/client";

const NAV: { id: Screen; label: string; short: string; icon: PIcon }[] = [
  { id: "today", label: "Today", short: "Today", icon: SunIcon },
  { id: "work", label: "Work", short: "Work", icon: ListBulletsIcon },
  { id: "workflows", label: "Workflows", short: "Workflows", icon: FlowArrowIcon },
  { id: "team", label: "Team & channels", short: "Team", icon: UsersIcon },
];

/** The two-circle mark of the prototype; the product name and mark are not decided yet. */
export function Mark({ size = 20 }: { size?: number }) {
  return (
    <svg viewBox="0 0 64 64" width={size} height={size} aria-hidden="true">
      <circle cx="32" cy="32" r="22" fill="none" stroke="var(--la)" strokeWidth="6" opacity=".55" />
      <circle cx="32" cy="32" r="9" fill="var(--la)" />
    </svg>
  );
}

function useBadges() {
  const decisions = useDecisions();
  const workflows = useWorkflows();
  const needs = decisions.data?.filter((d) => d.state === "open").length ?? 0;
  const failing = workflows.data?.filter((w) => w.state === "failing").length ?? 0;
  return { today: needs, workflows: failing } as Partial<Record<Screen, number>>;
}

function Badge({ id, n, className }: { id: Screen; n: number; className?: string }) {
  if (!n) return null;
  return (
    <span
      className={cn(
        "num min-w-4 rounded-lg px-[5px] text-center text-[10.5px] font-semibold",
        id === "workflows" ? "border border-bad leading-[15px] text-bad" : "bg-primary leading-4 text-primary-foreground",
        className,
      )}
      aria-label={id === "workflows" ? `${n} failing` : `${n} need you`}
    >
      <NumberFlow value={n} />
    </span>
  );
}

export function Sidebar() {
  const { route, from } = useRoute();
  const active = navScreen(route, from);
  const badges = useBadges();
  const sources = useSources();
  return (
    <nav aria-label="Main" className="scrolly flex min-h-0 flex-col gap-0.5 overflow-auto border-r border-border bg-sidebar px-2.5 py-3">
      <div className="flex items-center gap-2 px-2 pt-1 pb-4">
        <Mark />
        <span className="disp text-[15px] font-semibold">Assistant</span>
      </div>
      {NAV.map((n) => {
        const on = active === n.id;
        return (
          <button
            key={n.id}
            type="button"
            aria-current={on ? "page" : undefined}
            onClick={() => navigate({ screen: n.id })}
            className={cn(
              "flex min-h-[34px] w-full cursor-pointer items-center gap-[9px] rounded-md border-0 px-2.5 py-[7px] text-left text-[13px]",
              on ? "bg-tint font-medium text-at" : "bg-transparent text-foreground hover:bg-[color-mix(in_srgb,var(--tx)_6%,transparent)]",
            )}
          >
            <n.icon size={14} aria-hidden />
            <span className="flex-1">{n.label}</span>
            <Badge id={n.id} n={badges[n.id] ?? 0} />
          </button>
        );
      })}
      <SectionLabel className="mx-2.5 mt-5 mb-1.5">Sources</SectionLabel>
      {(sources.data ?? []).map((x) => (
        <div key={x.id} className="flex items-start gap-[9px] px-2.5 py-[5px] text-[12px]">
          <span
            className={cn("mt-1 flex-none rounded-full", x.state === "ok" ? "size-2 bg-ok opacity-80" : "size-[9px] border-2 border-warn")}
            aria-hidden
          />
          <div className="min-w-0">
            <div className="[overflow-wrap:anywhere]" title={x.address ?? x.label}>{x.label}</div>
            <div className={cn("text-[11.5px]", x.state === "ok" ? "text-muted-foreground" : "text-warn")}>
              {x.summary}
            </div>
          </div>
        </div>
      ))}
      <div className="mt-auto pt-4">
        <button
          type="button"
          onClick={() => navigate({ screen: "ask" })}
          className={cn(
            "flex min-h-[34px] w-full cursor-pointer items-center gap-[9px] rounded-md border border-border px-2.5 py-[7px] text-left text-[13px]",
            route.screen === "ask" ? "bg-tint text-at" : "bg-transparent text-foreground hover:bg-[color-mix(in_srgb,var(--tx)_6%,transparent)]",
          )}
        >
          <ChatTextIcon size={14} aria-hidden />
          Ask the Coordinator
        </button>
        {api.session && (
          <Button variant="ghost" size="compact" className="mt-2 w-full justify-start text-muted-foreground" onClick={() => void api.session!.logout()}>
            <SignOutIcon size={14} aria-hidden />
            Sign out this browser
          </Button>
        )}
      </div>
    </nav>
  );
}

const TITLES: Record<Screen, string> = { today: "Today", work: "Work", detail: "Work item", workflows: "Workflows", studio: "Workflow", team: "Team", ask: "Coordinator" };

/** Phone header: Back on deeper screens, the title, and Ask (which leaves the tab bar). */
export function PhoneHeader() {
  const { route, from, back } = useRoute();
  // On a phone the work detail is a sheet over the screen it came from: the header stays that screen's.
  const shown = route.screen === "detail" ? navScreen(route, from) : route.screen;
  const wf = useWorkflow(route.screen === "studio" ? route.id : null);
  const hasBack = shown === "studio" || shown === "ask";
  return (
    <header className="flex flex-none items-center gap-1 border-b border-border bg-sidebar pr-1.5 pl-2.5" style={{ paddingTop: "env(safe-area-inset-top)", minHeight: "calc(56px + env(safe-area-inset-top))" }}>
      {hasBack && (
        <Button variant="ghost" size="icon" aria-label="Back" onClick={back}>
          <CaretLeftIcon size={18} />
        </Button>
      )}
      <div className="min-w-0 flex-1 truncate pl-1 text-[16px] font-semibold">{shown === "studio" ? wf.data?.name ?? TITLES.studio : TITLES[shown]}</div>
      <Button variant="ghost" size="icon" aria-label="Ask the Coordinator" onClick={() => navigate({ screen: "ask" })}>
        <ChatTextIcon size={18} />
      </Button>
    </header>
  );
}

export function TabBar() {
  const { route, from } = useRoute();
  const active = navScreen(route, from);
  const badges = useBadges();
  return (
    <nav aria-label="Main" className="flex flex-none border-t border-border bg-sidebar" style={{ paddingBottom: "max(6px, env(safe-area-inset-bottom))" }}>
      {NAV.map((n) => {
        const on = active === n.id;
        return (
          <button
            key={n.id}
            type="button"
            aria-current={on ? "page" : undefined}
            onClick={() => navigate({ screen: n.id })}
            className={cn("flex min-h-[60px] flex-1 cursor-pointer flex-col items-center justify-center gap-[3px] border-0 bg-transparent", on ? "text-at" : "text-muted-foreground")}
          >
            <span className="relative inline-flex">
              <n.icon size={20} aria-hidden />
              <Badge id={n.id} n={badges[n.id] ?? 0} className="absolute -top-1.5 -right-2.5" />
            </span>
            <span className="text-[11px]">{n.short}</span>
          </button>
        );
      })}
    </nav>
  );
}
