import { useRuns } from "@/api/queries";
import type { Run } from "@/api/types";
import { Chip } from "@/components/Chip";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

const STATUS_TONE: Record<Run["status"], string> = { waiting: "text-at", failed: "text-bad", completed: "text-ok", passed: "text-ok" };

/** One row per execution, with the path it took; the work item it created is what you act on. */
export function RunsTab({ workflowId }: { workflowId: string }) {
  const runs = useRuns(workflowId);
  return (
    <>
      <p className="mt-3 mb-2.5 text-[12.5px] leading-normal text-muted-foreground">A run explains one execution. The work item it created is what you act on.</p>
      {runs.isPending ? (
        <Skeleton className="h-24 w-full" />
      ) : !runs.data?.length ? (
        <div className="ui-card px-4 py-3.5 leading-normal text-muted-foreground">No runs yet. Each time this workflow runs, the run shows here with the path it took.</div>
      ) : (
        <div className="ui-card overflow-hidden">
          {runs.data.map((r, i) => (
            <div key={r.id} className={cn("flex flex-wrap items-baseline gap-x-3 gap-y-2 px-3 py-2.5", i > 0 && "border-t border-border")}>
              <span className="flex-[0_0_46px] font-mono font-medium">{r.id}</span>
              <span className="num flex-[0_0_130px] text-[12px] text-muted-foreground">{r.when_label}</span>
              <span className="min-w-0 flex-[1_1_260px]">
                <span className="block text-[12.5px] [overflow-wrap:anywhere]">{r.title}</span>
                <span className="mt-0.5 block font-mono text-[11.5px] leading-normal text-muted-foreground [overflow-wrap:anywhere]">{r.path}</span>
              </span>
              <Chip className={STATUS_TONE[r.status]}>{r.status}</Chip>
              {r.item_id && (
                <Button variant="link" className="text-[12px]" onClick={() => navigate({ screen: "detail", id: r.item_id })}>
                  Work item
                </Button>
              )}
            </div>
          ))}
        </div>
      )}
    </>
  );
}
