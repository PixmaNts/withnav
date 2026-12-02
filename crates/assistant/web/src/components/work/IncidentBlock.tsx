import { CheckIcon, ClockIcon, InfoIcon, XIcon } from "@phosphor-icons/react";
import { useAnswerDecision, useClock } from "@/api/queries";
import type { Decision, DecisionOption, DomainBlock } from "@/api/types";
import { Chip, SectionLabel } from "@/components/Chip";
import { Fold } from "@/components/motion";
import { Button } from "@/components/ui/button";
import { fmtTime } from "@/lib/format";

type Incident = Extract<DomainBlock, { kind: "incident" }>;

// Used only when the decision record has not loaded yet; the record's own options win.
const FALLBACK_OPTIONS: DecisionOption[] = [
  { id: "approve", label: "Approve", variant: "primary" },
  { id: "decline", label: "Not now", variant: "default" },
];

/**
 * What Ops checked, then either the repair it proposes (answered through its decision record,
 * the same one Telegram › Tech shows) or the outcome. Spacing sits inside each fold, so a
 * proposal that leaves takes its gap with it.
 */
export function IncidentBlock({ block, decision }: { block: Incident; decision: Decision | undefined }) {
  const { data: clock } = useClock();
  const answer = useAnswerDecision();
  const p = block.proposal;
  const options = decision?.options.length ? decision.options : FALLBACK_OPTIONS;

  return (
    <>
      <div className="ui-card mt-3.5 px-4 py-3.5">
        <SectionLabel className="mb-1.5">What Ops checked</SectionLabel>
        {block.checks.map((c, i) => (
          <div key={`${c.text}-${i}`} className="grid grid-cols-[18px_minmax(0,1fr)_auto] items-start gap-2.5 border-t border-border py-[7px]">
            {c.ok === true ? (
              <CheckIcon size={14} aria-label="passed" className="mt-0.5 text-ok" />
            ) : c.ok === false ? (
              <XIcon size={14} aria-label="failed" className="mt-0.5 text-bad" />
            ) : (
              <InfoIcon size={14} aria-label="note" className="mt-0.5 text-muted-foreground" />
            )}
            <div className="min-w-0">
              <div className="[overflow-wrap:anywhere]">{c.text}</div>
              <div className="mt-0.5 font-mono text-[11.5px] text-muted-foreground [overflow-wrap:anywhere]">{c.sub}</div>
            </div>
            <span className="num font-mono text-[11px] whitespace-nowrap text-muted-foreground">{fmtTime(c.at, clock)}</span>
          </div>
        ))}
      </div>

      <Fold show={!!p}>
        {p && (
          <div className="pt-3.5">
            <div className="ui-card flex flex-col gap-2.5 px-4 py-3.5">
              <SectionLabel>Proposed repair · needs your approval</SectionLabel>
              <div className="rounded-md bg-panel px-2.5 py-2 font-mono text-[12px] [overflow-wrap:anywhere] whitespace-pre-wrap">{p.command}</div>
              <dl className="kv">
                <dt>Why</dt>
                <dd>{p.why}</dd>
                <dt>Mandate</dt>
                <dd>{p.mandate}</dd>
                <dt>Risk</dt>
                <dd>{p.risk}</dd>
              </dl>
              <div className="flex flex-wrap gap-2">
                {options.map((o) => (
                  <Button
                    key={o.id}
                    variant={o.variant === "primary" ? "primary" : "default"}
                    disabled={answer.isPending || (!!decision && decision.state !== "open")}
                    onClick={() => answer.mutate({ id: p.decision_id, optionId: o.id })}
                  >
                    {o.label}
                  </Button>
                ))}
              </div>
              {answer.isError && <div className="text-[12px] text-bad">That answer didn’t reach the assistant. Try again.</div>}
              <div className="text-[11.5px] text-muted-foreground">{p.footer}</div>
            </div>
          </div>
        )}
      </Fold>

      <Fold show={!!block.outcome}>
        {block.outcome && (
          <div className="pt-3.5">
            <div className="ui-card flex flex-col gap-2 px-4 py-3.5" role="status">
              <div className="flex items-start gap-2.5">
                {block.outcome.tone === "ok" ? (
                  <CheckIcon size={18} aria-hidden className="mt-px flex-none text-ok" />
                ) : (
                  <ClockIcon size={18} aria-hidden className="mt-px flex-none text-muted-foreground" />
                )}
                <span className="text-[15px] font-semibold">{block.outcome.title}</span>
              </div>
              <div className="leading-normal">{block.outcome.text}</div>
              {block.outcome.checks.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {block.outcome.checks.map((c) => (
                    <Chip key={c}>
                      <CheckIcon size={12} aria-hidden className="text-ok" />
                      {c}
                    </Chip>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </Fold>
    </>
  );
}
