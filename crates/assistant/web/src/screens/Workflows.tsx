import { CaretRightIcon } from "@phosphor-icons/react";
import { useWorkflows } from "@/api/queries";
import type { Workflow, WorkflowState } from "@/api/types";
import { Chip, SectionLabel } from "@/components/Chip";
import { PageTitle } from "@/components/Page";
import { Who } from "@/components/Who";
import { Skeleton } from "@/components/ui/skeleton";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

const GROUPS: [WorkflowState, string, string][] = [
  ["failing", "Needs attention", "It couldn’t run; the reason is the source, not you"],
  ["active", "Active", "Running within their permissions"],
  ["draft", "Draft", "Tested, not running"],
  ["paused", "Paused", "Kept, not running"],
];

/** Failing red, active green, draft a dashed blue ring, paused a grey ring. */
export function StateDot({ state }: { state: WorkflowState }) {
  return (
    <span
      aria-hidden
      className={cn(
        "inline-block size-2 flex-none rounded-full",
        state === "failing" && "bg-bad",
        state === "active" && "bg-ok",
        state === "draft" && "border-[1.5px] border-dashed border-info",
        state === "paused" && "border-[1.5px] border-solid border-[var(--mu)]",
      )}
    />
  );
}

function Row({ w }: { w: Workflow }) {
  return (
    <button type="button" className="rowb flex-wrap" onClick={() => navigate({ screen: "studio", id: w.id })}>
      <span className="min-w-0 flex-[2_1_260px]">
        <span className="flex items-center gap-2">
          <StateDot state={w.state} />
          <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{w.name}</span>
          <span className="font-mono text-[11px] text-muted-foreground">{w.version}</span>
        </span>
        <span className="mt-0.5 block pl-4 text-[12px] text-muted-foreground">{w.trigger}</span>
      </span>
      <span className="flex-[0_0_100px]">
        <Who persona={w.persona} />
      </span>
      <span className={cn("min-w-0 flex-[2_1_220px] text-[12.5px]", w.state === "failing" ? "text-bad" : "text-muted-foreground")}>{w.last_run}</span>
      <CaretRightIcon size={14} aria-hidden className="flex-none text-muted-foreground" />
    </button>
  );
}

export function WorkflowsScreen() {
  const wfs = useWorkflows();
  const groups = GROUPS.map(([state, label, aside]) => ({ state, label, aside, rows: (wfs.data ?? []).filter((w) => w.state === state) })).filter((g) => g.rows.length);

  return (
    <div className="flex flex-col gap-1.5">
      <PageTitle inline lead="Recurring agreements: what happens, when, and with which permissions.">
        Workflows
      </PageTitle>
      {wfs.isPending ? (
        <Skeleton className="mt-4 h-40 w-full" />
      ) : wfs.isError ? (
        <div className="ui-card mt-4 px-4 py-3.5 text-bad">The workflows couldn’t be loaded. Try again in a moment.</div>
      ) : !groups.length ? (
        <div className="ui-card mt-4 px-4 py-3.5 leading-normal text-muted-foreground">
          No workflows yet. When you agree a recurring job with the Coordinator, such as paying a bill or watching a price, it shows here.
        </div>
      ) : (
        groups.map((g) => (
          <section key={g.state} aria-label={g.label}>
            <SectionLabel className="mt-4 mb-1.5" aside={g.aside}>
              {g.label} <Chip className="num">{g.rows.length}</Chip>
            </SectionLabel>
            <div className="ui-card overflow-hidden">
              {g.rows.map((w) => (
                <Row key={w.id} w={w} />
              ))}
            </div>
          </section>
        ))
      )}
    </div>
  );
}
