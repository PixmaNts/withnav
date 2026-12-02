import { CaretRightIcon, CheckIcon, InfoIcon } from "@phosphor-icons/react";
import { AnimatePresence, motion } from "motion/react";
import type { Decision, DecisionKind } from "@/api/types";
import { useAnswerDecision, useUndoDecision } from "@/api/queries";
import { Button } from "@/components/ui/button";
import { EvidenceChip, Chip } from "./Chip";
import { Icon } from "./Icon";
import { useFoldMotion } from "./motion";
import { PERSONA, Who } from "./Who";
import { cn } from "@/lib/utils";

const KIND: Record<DecisionKind, string> = { your_move: "Your move", question: "Question", approval: "Approval" };

export function decisionLabel(d: Decision): string {
  if (d.state === "open") return KIND[d.kind];
  if (d.state === "withdrawn") return "Withdrawn";
  return d.kind === "your_move" ? "Done" : "Answered";
}

/**
 * One decision, answered in one gesture. Once answered (here, in Telegram, or withdrawn because
 * it became moot) the options fold away and an acknowledgement line takes their place, in the
 * card; the list around it decides when the card itself leaves.
 */
export function DecisionCard({
  decision: d,
  variant = "home",
  onOpen,
}: {
  decision: Decision;
  variant?: "home" | "detail";
  onOpen?: () => void;
}) {
  const answer = useAnswerDecision();
  const undo = useUndoDecision();
  const fold = useFoldMotion();
  const open = d.state === "open";
  const busy = answer.isPending || undo.isPending;
  const domain = d.domain === PERSONA[d.asker].name ? null : d.domain;

  return (
    <div
      className={cn(
        "ui-card flex flex-col gap-2 px-4 py-3.5",
        variant === "detail" && open && "border-[color-mix(in_srgb,var(--ac)_55%,var(--bd))]",
      )}
      data-testid={`decision-${d.id}`}
    >
      {variant === "home" ? (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <span className={cn("text-[11px] font-semibold tracking-[0.02em]", open || d.state === "answered" ? "text-at" : "text-muted-foreground")}>{decisionLabel(d)}</span>
            <Who persona={d.asker} />
            {domain && <span className="text-[11.5px] text-muted-foreground">· {domain}</span>}
            <span className="num ml-auto text-[11.5px] text-muted-foreground">{d.when_label}</span>
          </div>
          <div>
            <button
              type="button"
              onClick={onOpen}
              className="group inline cursor-pointer border-0 bg-transparent p-0 text-left text-[15.5px] font-semibold leading-[1.35] text-foreground [text-wrap:balance]"
            >
              {d.title}
              {/* The chevron sits after the last word, so a two-line title keeps it close. */}
              <CaretRightIcon size={14} aria-hidden className="ml-1 inline-block align-[-2px] opacity-45 transition-[opacity,transform] duration-150 group-hover:translate-x-0.5 group-hover:opacity-100 motion-reduce:group-hover:translate-x-0" />
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <Chip className={open ? "text-at" : undefined}>{decisionLabel(d)}</Chip>
            <Who persona={d.asker} label={`${PERSONA[d.asker].name} asks`} />
          </div>
          <div className="text-[14px] font-medium">{d.title}</div>
        </>
      )}

      <AnimatePresence initial={false}>
        {open ? (
          <motion.div key="body" {...fold} style={{ overflow: "hidden" }}>
            <div className="flex flex-col gap-[9px]">
              <p className="m-0 max-w-[640px] leading-normal">{d.context}</p>
              {d.evidence.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {d.evidence.map((e) => (
                    <EvidenceChip key={e.text} text={e.text} bad={e.bad} icon={<Icon name={e.icon} size={12} />} />
                  ))}
                </div>
              )}
              <div className="mt-0.5 flex flex-wrap items-stretch gap-2">
                {d.options.map((o) => (
                  <Button
                    key={o.id}
                    variant={o.variant}
                    disabled={busy}
                    onClick={() => answer.mutate({ id: d.id, optionId: o.id })}
                  >
                    <span className="font-medium">{o.label}</span>
                    {o.sub && <span className="text-[11.5px] font-normal text-muted-foreground">{o.sub}</span>}
                  </Button>
                ))}
              </div>
              {answer.isError && <div className="text-[12px] text-bad">That answer didn’t reach the assistant. Try again.</div>}
              <div className="flex items-center gap-1.5 text-[11.5px] text-muted-foreground">
                <Icon name={d.footer_icon} size={12} />
                {d.footer}
              </div>
            </div>
          </motion.div>
        ) : (
          d.outcome && (
            <motion.div key="ack" {...fold} style={{ overflow: "hidden" }}>
              <div className="flex items-start gap-2.5 pt-0.5" role="status">
                {d.outcome.tone === "muted" ? (
                  <InfoIcon size={18} aria-hidden className="mt-px flex-none text-muted-foreground" />
                ) : (
                  <CheckIcon size={18} aria-hidden className="mt-px flex-none text-ok" />
                )}
                <div className="min-w-0 flex-1 leading-[1.45]">
                  <div className="font-medium">{d.outcome.text}</div>
                  <div className="text-[12.5px] text-muted-foreground">{d.outcome.sub}</div>
                </div>
                {d.undoable && (
                  <Button variant="link" disabled={busy} onClick={() => undo.mutate(d.id)}>
                    Undo
                  </Button>
                )}
              </div>
            </motion.div>
          )
        )}
      </AnimatePresence>
    </div>
  );
}
