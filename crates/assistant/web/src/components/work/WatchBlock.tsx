import type { DomainBlock } from "@/api/types";
import { Chip, SectionLabel } from "@/components/Chip";
import { cn } from "@/lib/utils";

type Watch = Extract<DomainBlock, { kind: "watch" }>;

// The chart: bars stand on a 20px date row (16px label + 4px gap) and the tallest reaches 107px,
// as in the prototype. The scale starts below the lowest value so a small drop still reads.
const BASE_PX = 20;
const MAX_BAR = 107;

const OFFER_TONE: Record<Watch["offers"][number]["state"], string> = {
  active: "text-at",
  expired: "",
  dismissed: "",
};

/** Price checks against the target, then the suggestions this watch made. */
export function WatchBlock({ block }: { block: Watch }) {
  const prices = block.history.map((h) => h.price);
  const lo = Math.min(block.target, ...prices);
  const hi = Math.max(block.target, ...prices);
  const floor = hi === lo ? lo * 0.8 : Math.max(0, lo - (hi - lo) * 0.5);
  const scale = hi === floor ? 0 : MAX_BAR / (hi - floor);
  const px = (v: number) => Math.round((v - floor) * scale);
  const money = (v: number) => `${block.currency}${v.toLocaleString("en-GB")}`;

  return (
    <div className="ui-card px-4 py-3.5">
      <SectionLabel aside="dashed line: your target">Price checks</SectionLabel>
      {block.history.length === 0 ? (
        <div className="mt-2.5 text-[12.5px] text-muted-foreground">No price check yet. The first one runs at the next scheduled check.</div>
      ) : (
        <div className="relative mt-2.5 flex h-[150px] items-end gap-2.5" role="img" aria-label={`Prices: ${block.history.map((h) => `${h.label} ${money(h.price)}`).join(", ")}. Target ${money(block.target)}.`}>
          <div className="pointer-events-none absolute inset-x-0 border-t border-dashed border-muted-foreground" style={{ bottom: BASE_PX + px(block.target) }} />
          {block.history.map((h, i) => (
            <div key={`${h.label}-${i}`} className="relative flex min-w-0 flex-1 flex-col items-center gap-1">
              <span className="num font-mono text-[11px] whitespace-nowrap">{money(h.price)}</span>
              <div
                className="w-7 max-w-full rounded-t"
                style={{
                  height: px(h.price),
                  background: h.price < block.target ? "var(--ac)" : "color-mix(in srgb, var(--mu) 35%, transparent)",
                }}
              />
              <span className="h-4 text-[11px] whitespace-nowrap text-muted-foreground">{h.label}</span>
            </div>
          ))}
        </div>
      )}

      <SectionLabel className="mt-4 mb-2">Suggestions from this watch</SectionLabel>
      {block.offers.length === 0 ? (
        <div className="border-t border-border py-2 text-[12.5px] text-muted-foreground">No suggestion yet. One appears when a shop goes under the target.</div>
      ) : (
        block.offers.map((o, i) => (
          <div key={`${o.title}-${i}`} className="flex flex-wrap items-center gap-2.5 border-t border-border py-2">
            <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{o.title}</span>
            <Chip className={cn(OFFER_TONE[o.state])}>{o.state_label}</Chip>
            <span className="text-[12.5px] text-muted-foreground">{o.sub}</span>
          </div>
        ))
      )}
    </div>
  );
}
