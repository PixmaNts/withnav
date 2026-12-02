import { CaretLeftIcon } from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import { useIsPhone } from "@/lib/useMedia";
import { useRoute } from "@/lib/router";
import { cn } from "@/lib/utils";

/** Screen heading: display face, 26px on desktop and 22px on a phone, with an optional lead. */
export function PageTitle({ children, lead, inline, className }: { children: React.ReactNode; lead?: React.ReactNode; inline?: boolean; className?: string }) {
  return (
    <div className={cn(inline ? "flex flex-wrap items-baseline gap-x-3 gap-y-1" : "flex flex-col gap-1", className)}>
      <h1 className="disp m-0 text-[26px] font-semibold leading-[1.15] max-sm:text-[22px]">{children}</h1>
      {lead != null && <div className={cn("text-muted-foreground", !inline && "text-[13.5px] leading-normal")}>{lead}</div>}
    </div>
  );
}

/** "‹ Work" above a detail screen on desktop; the phone header carries Back instead. */
export function BackLink() {
  const { back, backLabel } = useRoute();
  const phone = useIsPhone();
  if (phone) return null;
  return (
    <div>
      <Button variant="ghost" className="pl-1" onClick={back}>
        <CaretLeftIcon />
        {backLabel}
      </Button>
    </div>
  );
}

/** Marks a part of a screen the connected assistant can't serve yet, instead of faking it. */
export function NotConnected({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <div role="note" className={cn("rounded-lg border border-dashed border-border px-3.5 py-3 text-[12.5px] leading-normal text-muted-foreground", className)}>
      <span className="font-semibold text-foreground">Not connected yet.</span> {children}
    </div>
  );
}
