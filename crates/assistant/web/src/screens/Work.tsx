import { useWorkItems } from "@/api/queries";
import type { WorkItem } from "@/api/types";
import { Icon } from "@/components/Icon";
import { PageTitle } from "@/components/Page";
import { Who } from "@/components/Who";
import { Skeleton } from "@/components/ui/skeleton";
import { GROUP_ORDER } from "@/components/work/status";
import { navigate, type WorkTab } from "@/lib/router";
import { useIsPhone } from "@/lib/useMedia";
import { cn } from "@/lib/utils";

const EMPTY: Record<WorkTab, string> = {
  open: "No open work. When a workflow or a conversation creates something that still matters later, it shows up here.",
  all: "No open work. When a workflow or a conversation creates something that still matters later, it shows up here.",
  done: "Nothing done yet.",
};

// Column widths shared by the header and the rows, so both line up when the row does not wrap.
const COL = {
  item: "flex-[2_1_240px]",
  next: "flex-[1_1_130px]",
  waiting: "flex-[2_1_200px]",
  when: "flex-[0_0_104px] text-right",
};

export function WorkScreen({ tab }: { tab: WorkTab }) {
  const phone = useIsPhone();
  const { data, isPending, isError } = useWorkItems();
  const all = data ?? [];
  // Counts come from the same query as the list: empty data shows 0, never a stale number.
  const openN = all.filter((i) => i.group !== "done").length;
  const doneN = all.length - openN;
  const rows = all
    .filter((i) => tab === "all" || (tab === "done" ? i.group === "done" : i.group !== "done"))
    .sort((a, b) => GROUP_ORDER[a.group] - GROUP_ORDER[b.group]);

  const tabs: [WorkTab, string][] = [
    ["open", `Open · ${openN}`],
    ["done", `Done · ${doneN}`],
    ["all", "All"],
  ];

  return (
    <div className="flex flex-col gap-3.5">
      <PageTitle inline lead="Things that still matter after a conversation ends. Each has a next move.">
        Work
      </PageTitle>

      <div role="group" aria-label="Show" className="flex w-max max-w-full flex-wrap overflow-hidden rounded-md border border-border">
        {tabs.map(([id, label]) => {
          const on = id === tab;
          return (
            <button
              key={id}
              type="button"
              aria-pressed={on}
              onClick={() => !on && navigate({ screen: "work", workTab: id })}
              className={cn(
                "num min-h-7 cursor-pointer select-none whitespace-nowrap border-0 px-2.5 py-1 text-[12px] max-sm:min-h-9",
                on ? "bg-tint font-medium text-at" : "bg-transparent text-muted-foreground hover:text-foreground",
              )}
            >
              {label}
            </button>
          );
        })}
      </div>

      <div className="ui-card overflow-hidden">
        {!phone && (
          <div className="flex gap-3 px-3 py-2 text-[11px] uppercase tracking-[0.05em] text-muted-foreground" aria-hidden>
            <span className={cn(COL.item, "min-w-0")}>Item</span>
            <span className={cn(COL.next, "min-w-0")}>Next move</span>
            <span className={cn(COL.waiting, "min-w-0")}>Waiting for</span>
            <span className={COL.when}>When</span>
          </div>
        )}
        {isPending ? (
          <div className={cn("flex flex-col gap-3 px-3 py-3", !phone && "border-t border-border")}>
            {[0, 1, 2, 3].map((i) => (
              <Skeleton key={i} className="h-9 w-full" />
            ))}
          </div>
        ) : isError ? (
          <div className={cn("px-4 py-7 text-center leading-normal text-muted-foreground", !phone && "border-t border-border")}>
            Work could not be loaded. It will refresh on its own when the assistant answers.
          </div>
        ) : rows.length === 0 ? (
          <div className={cn("px-4 py-7 text-center leading-normal text-muted-foreground", !phone && "border-t border-border")}>{EMPTY[tab]}</div>
        ) : (
          // The header is not a row: on desktop the first item keeps its top border under it.
          <div className={cn(!phone && "border-t border-border")}>
            {rows.map((it) => (
              <WorkRow key={it.id} item={it} />
            ))}
          </div>
        )}
      </div>

      <div className="text-[12px] leading-normal text-muted-foreground">
        Activities, such as a passing backup check or a sent digest, are not work: they stay in the timeline and the digest.
      </div>
    </div>
  );
}

function WorkRow({ item: it }: { item: WorkItem }) {
  const you = it.next.kind === "owner";
  return (
    <button
      type="button"
      className={cn("rowb [@media(max-width:640px)]:flex-wrap", it.group === "done" && "opacity-75")}
      onClick={() => navigate({ screen: "detail", id: it.id })}
    >
      <span className={cn(COL.item, "flex min-w-0 items-center gap-2.5")}>
        <Icon name={it.icon} className="text-muted-foreground" />
        <span className="min-w-0">
          <span className="block font-medium [overflow-wrap:anywhere]">{it.title}</span>
          <span className="text-[11.5px] text-muted-foreground [overflow-wrap:anywhere]">
            {it.domain} · {it.workflow?.name ?? "no workflow"}
          </span>
        </span>
      </span>
      <span className={cn(COL.next, "min-w-0")}>
        <Who wrap actor={it.next} label={it.next_label} className={cn(you && "font-medium text-at")} />
      </span>
      <span className={cn(COL.waiting, "min-w-0 text-[12.5px] leading-[1.4] text-muted-foreground [overflow-wrap:anywhere]")}>{it.waiting}</span>
      <span className={cn(COL.when, "num text-[12px] text-muted-foreground")}>{it.when_label}</span>
    </button>
  );
}
