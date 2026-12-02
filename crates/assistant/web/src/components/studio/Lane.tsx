import type { IconName, StepKind, Workflow } from "@/api/types";
import { Chip } from "@/components/Chip";
import { Icon } from "@/components/Icon";
import { useArrivals } from "@/components/motion";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const KIND: Record<StepKind, [string, IconName]> = {
  event: ["On event", "bolt"],
  flow: ["Decision flow", "diamond"],
  create: ["Create", "plus"],
  schedule: ["Schedule", "clock"],
  wait: ["Wait", "wait"],
  call: ["Call workflow", "call"],
  act: ["Act", "record"],
  record: ["Record activity", "list"],
  ask: ["Ask", "question"],
};

/**
 * The long-lived agreement: a vertical lane of typed steps. The connector into a Wait is dashed,
 * since a run can sit there for days; a step changed by a recent version is tinted with its tag.
 */
export function WorkflowLane({ wf, onInspect }: { wf: Workflow; onInspect: () => void }) {
  const keyOf = (title: string) => `${wf.id}:${title}`;
  const fresh = useArrivals(wf.steps.map((s) => keyOf(s.title)));

  if (!wf.steps.length) {
    return <div className="ui-card mt-3 px-4 py-3.5 leading-normal text-muted-foreground">No steps yet. The steps this workflow runs, from its trigger to what it records, will show here.</div>;
  }

  return (
    <>
      <p className="mt-3 mb-2.5 text-[12.5px] leading-normal text-muted-foreground">
        A run moves through these steps over days or weeks: it can wait for an event, schedule a reminder or call another workflow. A decision flow is one step inside it.
      </p>
      <ol className="m-0 flex list-none flex-col p-0">
        {wf.steps.map((st, i) => {
          const [kind, icon] = KIND[st.kind] ?? KIND.act;
          const next = wf.steps[i + 1];
          const last = !next;
          return (
            <li key={`${i}:${st.title}`} className="grid grid-cols-[32px_minmax(0,1fr)] gap-3">
              <div className="flex flex-col items-center">
                <span
                  className={cn(
                    "inline-flex size-[30px] flex-none items-center justify-center border",
                    st.kind === "flow" ? "rounded-md text-at" : "rounded-full text-foreground",
                    st.tag ? "border-[var(--ac)]" : "border-border",
                    st.kind === "wait" || st.kind === "schedule" ? "bg-panel" : "bg-card",
                  )}
                >
                  <Icon name={icon} size={14} />
                </span>
                <span
                  aria-hidden
                  className={cn("flex-1", !last && "min-h-3.5 w-0 border-l-[1.5px]", !last && (next.kind === "wait" ? "border-dashed border-[var(--mu)]" : "border-solid border-border"))}
                />
              </div>
              <div
                className={cn("min-w-0 rounded-md px-2.5 pt-1 pb-4 transition-[background-color] duration-300", st.tag && "bg-tint", fresh(keyOf(st.title)) && "rise-in")}
              >
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-mono text-[10.5px] tracking-[0.06em] text-muted-foreground uppercase">{kind}</span>
                  {st.tag && (
                    <Chip
                      className={cn(
                        "whitespace-normal",
                        st.tag.tone === "warn" ? "border-warn text-warn" : "border-[color-mix(in_srgb,var(--ac)_50%,transparent)] text-at",
                      )}
                    >
                      {st.tag.text}
                    </Chip>
                  )}
                </div>
                <div className="mt-0.5 font-medium [overflow-wrap:anywhere]">{st.title}</div>
                {st.sub && <div className="mt-0.5 text-[12.5px] leading-[1.45] text-muted-foreground [overflow-wrap:anywhere]">{st.sub}</div>}
                {st.link === "decision-flow" && (
                  <Button variant="link" className="text-[12px]" onClick={onInspect}>
                    Inspect the graph
                  </Button>
                )}
              </div>
            </li>
          );
        })}
      </ol>
    </>
  );
}
