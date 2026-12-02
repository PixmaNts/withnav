import { useClock } from "@/api/queries";
import type { EvidenceRef, Handoff } from "@/api/types";
import { SectionLabel } from "@/components/Chip";
import { Icon } from "@/components/Icon";
import { useArrivals } from "@/components/motion";
import { actorColor, actorName } from "@/components/Who";
import { Button } from "@/components/ui/button";
import { dayKey, fmtTime } from "@/lib/format";
import { navigate } from "@/lib/router";
import { cn } from "@/lib/utils";

/** Where the item came from: the mail, the file, the run or workflow that explains it. */
export function EvidenceList({ evidence }: { evidence: EvidenceRef[] }) {
  return (
    <section>
      <SectionLabel>Source and evidence</SectionLabel>
      <div className="mt-1.5">
        {evidence.length === 0 ? (
          <div className="border-t border-border py-2 text-[12.5px] text-muted-foreground">Nothing attached. Mails, files and runs about this item appear here.</div>
        ) : (
          evidence.map((e, i) => (
            <div key={`${e.title}-${i}`} className="flex items-start gap-2.5 border-t border-border py-2">
              <Icon name={e.icon} className="mt-0.5 text-muted-foreground" />
              <div className="min-w-0 text-[12.5px] leading-[1.45]">
                <div className="[overflow-wrap:anywhere]">{e.title}</div>
                <div className="text-muted-foreground [overflow-wrap:anywhere]">{e.sub}</div>
                {e.link && (
                  <Button
                    variant="link"
                    onClick={() =>
                      navigate(
                        e.link!.kind === "run"
                          ? { screen: "studio", id: e.link!.workflow_id, studioTab: "runs" }
                          : { screen: "studio", id: e.link!.workflow_id },
                      )
                    }
                  >
                    {e.link.label}
                  </Button>
                )}
              </div>
            </div>
          ))
        )}
      </div>
    </section>
  );
}

const handoffKey = (itemId: string, h: Handoff) => `${itemId}:${h.at ?? h.at_label ?? ""}:${h.text}`;

/** Who did what, and when; no transcript. Only handoffs that arrive while the owner looks rise in. */
export function HandoffList({ itemId, handoffs }: { itemId: string; handoffs: Handoff[] }) {
  const { data: clock } = useClock();
  const isNew = useArrivals(handoffs.map((h) => handoffKey(itemId, h)));

  return (
    <section>
      <SectionLabel aside="who did what, no transcript needed">Handoffs</SectionLabel>
      <div className="mt-1.5">
        {handoffs.length === 0 && <div className="py-[7px] text-[12.5px] text-muted-foreground">No handoff yet.</div>}
        {handoffs.map((h, i) => {
          const prev = handoffs[i - 1];
          let t = h.at_label ?? fmtTime(h.at, clock);
          // The day repeats on consecutive rows of the same day: keep only the time.
          if (!h.at_label && h.at && prev?.at && !prev.at_label && dayKey(h.at, clock) === dayKey(prev.at, clock)) t = t.slice(-5);
          const key = handoffKey(itemId, h);
          return (
            <div key={`${key}-${i}`} className={cn("grid grid-cols-[12px_minmax(0,1fr)] gap-2.5 py-[7px]", isNew(key) && "rise-in")}>
              <span className="mt-[5px] size-2 rounded-full" style={{ background: actorColor(h.actor) }} aria-hidden />
              <div className="min-w-0 text-[12.5px] leading-[1.45]">
                <div>
                  <span className="font-medium [overflow-wrap:anywhere]">{actorName(h.actor)}</span>{" "}
                  <span className="num font-mono text-[11px] whitespace-nowrap text-muted-foreground">{t}</span>
                </div>
                <div className="[overflow-wrap:anywhere]">{h.text}</div>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
