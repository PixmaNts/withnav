import { useState } from "react";
import { toast } from "sonner";
import { CaretDownIcon, CaretUpIcon, FastForwardIcon, ArrowCounterClockwiseIcon, ArrowsClockwiseIcon, PaperPlaneTiltIcon, QuestionIcon, ReceiptIcon, type Icon as PIcon } from "@phosphor-icons/react";
import type { Dataset, SimEvent } from "@/api/types";
import { useDevState, useSetDataset, useSimulate } from "@/api/queries";
import { FAMILIES, type Family } from "@/theme/theme";
import { useTheme } from "@/theme/ThemeProvider";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const SIMS: { id: SimEvent; label: string; icon: PIcon }[] = [
  { id: "receipt_clear", label: "Receipt arrives", icon: ReceiptIcon },
  { id: "receipt_ambiguous", label: "Ambiguous receipt arrives", icon: QuestionIcon },
  { id: "service_recovers", label: "photo-sync recovers", icon: ArrowsClockwiseIcon },
  { id: "telegram_answer", label: "Answer in Telegram", icon: PaperPlaneTiltIcon },
  { id: "advance_days", label: "+3 days", icon: FastForwardIcon },
  { id: "reset", label: "Reset", icon: ArrowCounterClockwiseIcon },
];

function Seg<T extends string>({ value, options, onChange, label }: { value: T; options: [T, string][]; onChange: (v: T) => void; label: string }) {
  return (
    <div role="group" aria-label={label} className="flex w-max max-w-full flex-wrap overflow-hidden rounded-md border border-border">
      {options.map(([v, l]) => (
        <button
          key={v}
          type="button"
          aria-pressed={value === v}
          onClick={() => onChange(v)}
          className={cn("min-h-7 cursor-pointer border-0 px-2.5 py-1 text-[12px] whitespace-nowrap max-sm:min-h-9", value === v ? "bg-tint font-medium text-at" : "bg-transparent text-muted-foreground")}
        >
          {l}
        </button>
      ))}
    </div>
  );
}

/**
 * Development only, not product UI: injects events from outside (a receipt, a recovery, an answer
 * given in Telegram, three days passing) so shared state visibly changes, and switches the data
 * to worst-case or empty values and the theme.
 */
export function DevBar({ onDatasetSwitch }: { onDatasetSwitch: () => void }) {
  const dev = useDevState();
  const sim = useSimulate();
  const setData = useSetDataset();
  const { choice, mode, setChoice } = useTheme();
  // Collapsed by default on a phone, where it would push the app below the fold.
  const [open, setOpen] = useState(() => {
    const saved = typeof localStorage !== "undefined" ? localStorage.getItem("assistant.devbar") : null;
    return saved ? saved === "open" : !window.matchMedia("(max-width: 640px)").matches;
  });
  const toggle = () => {
    setOpen(!open);
    try {
      localStorage.setItem("assistant.devbar", open ? "closed" : "open");
    } catch {
      /* ignore */
    }
  };
  const s = dev.data;
  return (
    <div className="flex-none border-b border-dashed border-border bg-background px-3 py-1.5 text-[12px]" data-testid="devbar">
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" onClick={toggle} aria-expanded={open} className="lbl min-h-7 cursor-pointer border-0 bg-transparent p-0">
          Simulate {open ? <CaretUpIcon size={11} /> : <CaretDownIcon size={11} />}
        </button>
        <span className="num rounded bg-panel px-2 py-0.5 font-mono text-[12px]">{s?.clock_label}</span>
        {open && (
          <>
            {SIMS.map((x) => (
              <Button
                key={x.id}
                size="compact"
                disabled={!s?.available[x.id] || sim.isPending}
                onClick={() => sim.mutate(x.id, { onSuccess: (r) => toast(r.narration) })}
              >
                <x.icon />
                {x.id === "advance_days" && s && !s.available.advance_days ? "Now Friday 4 Dec" : x.label}
              </Button>
            ))}
            {s?.hint && <span className="text-muted-foreground">{s.hint}</span>}
            <span className="ml-auto flex flex-wrap items-center gap-2">
              <span className="lbl">Data</span>
              <Seg
                label="Data"
                value={s?.dataset ?? "demo"}
                options={[["demo", "Demo"], ["worst", "Worst case"], ["empty", "Empty"]] as [Dataset, string][]}
                onChange={(d) => {
                  onDatasetSwitch();
                  setData.mutate(d);
                }}
              />
              <span className="lbl">Theme</span>
              <Seg label="Theme" value={choice.family} options={Object.entries(FAMILIES).map(([k, v]) => [k as Family, v.label])} onChange={(f) => setChoice({ ...choice, family: f })} />
              <Seg label="Mode" value={mode} options={[["light", "Light"], ["dark", "Dark"]]} onChange={(m) => setChoice({ ...choice, mode: m })} />
            </span>
          </>
        )}
      </div>
    </div>
  );
}
