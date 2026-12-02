import { AnimatePresence, motion } from "motion/react";
import { toast } from "sonner";
import { useDecisions, useItemAction, useWorkItem } from "@/api/queries";
import type { Decision, WorkItem } from "@/api/types";
import { Chip, SectionLabel } from "@/components/Chip";
import { DecisionCard } from "@/components/DecisionCard";
import { useFoldMotion, useLingering } from "@/components/motion";
import { BackLink } from "@/components/Page";
import { PERSONA, Who } from "@/components/Who";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { IncidentBlock } from "@/components/work/IncidentBlock";
import { EvidenceList, HandoffList } from "@/components/work/ItemSide";
import { TONE_CLASS } from "@/components/work/status";
import { WatchBlock } from "@/components/work/WatchBlock";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

const isOpen = (d: Decision) => d.state === "open";

/** The detail of one work item; `inSheet` when shown in the phone's bottom sheet. */
export function WorkDetail({ id, inSheet }: { id: string; inSheet?: boolean }) {
  const { data: item, isPending, isError } = useWorkItem(id);

  if (isPending)
    return (
      <div className="flex flex-col gap-3">
        {!inSheet && <BackLink />}
        <Skeleton className="h-8 w-2/3" />
        <Skeleton className="h-4 w-1/2" />
        <Skeleton className="mt-2 h-28 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    );

  if (isError || !item)
    return (
      <div className="flex flex-col gap-2">
        {!inSheet && <BackLink />}
        <p className="m-0 leading-normal">This work item no longer exists.</p>
        <div>
          <Button variant="link" onClick={() => navigate({ screen: "work" })}>
            Back to Work
          </Button>
        </div>
      </div>
    );

  return <Detail item={item} inSheet={!!inSheet} />;
}

function Detail({ item: it, inSheet }: { item: WorkItem; inSheet: boolean }) {
  const { data: decisions } = useDecisions();
  const lingering = useLingering(decisions, isOpen);
  const action = useItemAction();
  const fold = useFoldMotion();

  // The incident proposal owns the open repair controls. Once it closes, the shared card
  // shows that decision's acknowledgement, just as it does for other decisions.
  const block = it.domain_block;
  const proposalId = block?.kind === "incident" ? block.proposal?.decision_id : undefined;

  // A "your move" decision is the item's own next move, already offered as the item's actions
  // above: only questions and approvals get their own card here.
  const tied = (decisions ?? []).filter(
    (d) => d.kind !== "your_move" && (d.item_id === it.id || d.related_item_ids.includes(it.id)) && (isOpen(d) ? d.id !== proposalId : lingering(d.id)),
  );
  const proposalDecision = proposalId ? decisions?.find((d) => d.id === proposalId) : undefined;

  const domain = it.domain === PERSONA[it.persona].name ? null : it.domain;

  return (
    <div className="flex flex-col gap-1.5">
      {!inSheet && <BackLink />}
      <div className="flex flex-wrap items-center gap-2.5">
        <h1 className={cn("disp m-0 min-w-0 font-semibold leading-[1.15] [overflow-wrap:anywhere]", inSheet ? "text-[22px]" : "text-[26px] max-sm:text-[22px]")}>{it.title}</h1>
        <Chip className={TONE_CLASS[it.tone]}>{it.status}</Chip>
      </div>
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 text-[12.5px] text-muted-foreground [overflow-wrap:anywhere]">
        <Who wrap persona={it.persona} />
        {domain && <span>{domain}</span>}
        <span>
          Workflow{" "}
          {it.workflow ? (
            <button
              type="button"
              className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline [overflow-wrap:anywhere]"
              onClick={() => navigate({ screen: "studio", id: it.workflow!.id })}
            >
              {it.workflow.name}
            </button>
          ) : (
            "none (one-off)"
          )}
        </span>
        <span>{it.created_label}</span>
      </div>

      <div className={cn("mt-3.5 flex items-start", inSheet ? "flex-col gap-[18px]" : "flex-wrap gap-[22px]")}>
        <div className={cn("flex min-w-0 flex-col", inSheet ? "w-full" : "flex-[999_1_440px]")}>
          {/* The three questions: next move, waiting for, why. */}
          <div className="ui-card px-4 py-3.5">
            <dl className="kv [overflow-wrap:anywhere]">
              <dt>Next move</dt>
              <dd>
                <Who wrap actor={it.next} label={it.next_label} className="text-[13px] font-medium text-foreground" />
              </dd>
              <dt>Waiting for</dt>
              <dd>{it.waiting}</dd>
              <dt>Why</dt>
              <dd>{it.why}</dd>
            </dl>
            {it.actions.length > 0 && (
              <div className="mt-3 flex flex-wrap gap-2 border-t border-border pt-3">
                {it.actions.map((a) => (
                  <Button
                    key={a.id}
                    variant={a.variant}
                    disabled={action.isPending}
                    onClick={() =>
                      action.mutate(
                        { id: it.id, actionId: a.id },
                        {
                          onSuccess: (r) => r.message && toast(r.message),
                          onError: () => toast("That didn’t reach the assistant. Try again."),
                        },
                      )
                    }
                  >
                    {a.label}
                  </Button>
                ))}
              </div>
            )}
          </div>

          {/* A pending decision about this item; it stays while its acknowledgement shows. */}
          <AnimatePresence initial={false}>
            {tied.map((d) => (
              <motion.div key={d.id} {...fold} style={{ overflow: "hidden" }}>
                <div className="pt-3.5">
                  <DecisionCard decision={d} variant="detail" />
                </div>
              </motion.div>
            ))}
          </AnimatePresence>

          <div className="ui-card mt-3.5 px-4 py-3.5">
            <SectionLabel className="mb-2.5">{it.facts_title}</SectionLabel>
            <dl className="kv">
              {it.facts.map((f) => (
                <FactRow key={f.key} k={f.key} v={f.value} highlight={f.highlight} />
              ))}
            </dl>
          </div>

          {block?.kind === "watch" && (
            <div className="mt-3.5">
              <WatchBlock block={block} />
            </div>
          )}
          {block?.kind === "incident" && <IncidentBlock block={block} decision={proposalDecision} />}
        </div>

        <div className={cn("flex min-w-0 flex-col gap-[18px]", inSheet ? "w-full" : "flex-[1_1_280px]")}>
          <EvidenceList evidence={it.evidence} />
          <HandoffList itemId={it.id} handoffs={it.handoffs} />
        </div>
      </div>
    </div>
  );
}

function FactRow({ k, v, highlight }: { k: string; v: string; highlight?: boolean }) {
  return (
    <>
      <dt>{k}</dt>
      <dd className={cn("[overflow-wrap:anywhere]", highlight && "font-medium text-at")}>{v}</dd>
    </>
  );
}
