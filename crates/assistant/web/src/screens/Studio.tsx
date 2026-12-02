import { CheckIcon, XIcon } from "@phosphor-icons/react";
import { useDecisionGraph, useWorkflow } from "@/api/queries";
import type { Workflow } from "@/api/types";
import { Chip } from "@/components/Chip";
import { BackLink, PageTitle } from "@/components/Page";
import { Who } from "@/components/Who";
import { Skeleton } from "@/components/ui/skeleton";
import { EditPanel } from "@/components/studio/EditPanel";
import { FlowCanvas } from "@/components/studio/FlowCanvas";
import { WorkflowLane } from "@/components/studio/Lane";
import { RunsTab } from "@/components/studio/RunsTab";
import { Seg } from "@/components/studio/Seg";
import { navigate, type StudioTab } from "@/lib/router";
import { useIsPhone } from "@/lib/useMedia";
import { cn } from "@/lib/utils";

const STATE_LABEL: Record<Workflow["state"], string> = { active: "Active", failing: "Failing", draft: "Draft", paused: "Paused" };
const TABS: { id: StudioTab; label: string }[] = [
  { id: "workflow", label: "Workflow" },
  { id: "flow", label: "Decision flow" },
  { id: "runs", label: "Runs" },
];

function Header({ wf }: { wf: Workflow }) {
  return (
    <>
      <div className="flex flex-wrap items-center gap-2.5">
        <PageTitle className="min-w-0 [overflow-wrap:anywhere]">{wf.name}</PageTitle>
        <Chip className={cn(wf.state === "failing" && "text-bad", wf.state === "active" && "text-ok")}>{STATE_LABEL[wf.state]}</Chip>
        <Chip className="font-mono">{wf.version}</Chip>
        <Who persona={wf.persona} />
      </div>
      <div className="text-[12.5px] text-muted-foreground">{wf.trigger}</div>
      <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
        <span className="text-[11.5px] text-muted-foreground">May:</span>
        {wf.permissions.may.map((c) => (
          <Chip key={c.text} className={cn("whitespace-normal", c.new && "border-warn text-foreground")} title={c.new ? "Newly granted" : undefined}>
            <CheckIcon size={11} className="flex-none text-ok" aria-hidden />
            {c.text}
            {c.new && <span className="sr-only"> (newly granted)</span>}
          </Chip>
        ))}
        {wf.permissions.never.length > 0 && (
          <>
            <span className="ml-1.5 text-[11.5px] text-muted-foreground">Never:</span>
            {wf.permissions.never.map((c) => (
              <Chip key={c} className="whitespace-normal">
                <XIcon size={11} className="flex-none" aria-hidden />
                {c}
              </Chip>
            ))}
          </>
        )}
      </div>
    </>
  );
}

function FlowTab({ wf }: { wf: Workflow }) {
  const graph = useDecisionGraph(wf.has_graph ? wf.id : null);
  if (!wf.has_graph) {
    return <div className="ui-card mt-3 px-4 py-3.5 leading-normal text-muted-foreground">{wf.no_graph_text ?? "This workflow has no decision flow."}</div>;
  }
  if (graph.isPending) return <Skeleton className="mt-3 h-[406px] w-full" />;
  if (!graph.data) return <div className="ui-card mt-3 px-4 py-3.5 leading-normal text-muted-foreground">{wf.no_graph_text ?? "The decision flow couldn’t be loaded."}</div>;
  return <FlowCanvas key={wf.id} graph={graph.data} />;
}

export default function StudioScreen({ id, tab }: { id: string; tab: StudioTab }) {
  const wf = useWorkflow(id);
  const phone = useIsPhone();
  const go = (t: StudioTab) => navigate({ screen: "studio", id, studioTab: t });

  if (wf.isPending) {
    return (
      <div className="flex flex-col gap-3">
        <BackLink />
        <Skeleton className="h-8 w-64 max-w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    );
  }
  if (!wf.data) {
    return (
      <div className="flex flex-col gap-3">
        <BackLink />
        <div className="ui-card px-4 py-3.5 leading-normal text-muted-foreground">This workflow doesn’t exist any more, or it couldn’t be loaded.</div>
      </div>
    );
  }

  const w = wf.data;
  // On the flow tab the graph takes the full width on desktop; the panel wraps below it.
  const wide = tab === "flow" && !phone;

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <BackLink />
      <Header wf={w} />
      <div className="mt-3.5 flex flex-wrap items-start gap-[22px]">
        <div className={cn("min-w-0", wide ? "flex-[1_1_100%]" : "flex-[999_1_440px]")}>
          <Seg label="Workflow views" current="page" value={tab} options={TABS} onChange={go} />
          {tab === "workflow" && <WorkflowLane wf={w} onInspect={() => go("flow")} />}
          {tab === "flow" && <FlowTab wf={w} />}
          {tab === "runs" && <RunsTab workflowId={w.id} />}
        </div>
        <EditPanel workflowId={w.id} />
      </div>
    </div>
  );
}
