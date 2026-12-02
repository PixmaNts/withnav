import { Badge } from "@/components/ui/badge";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { midTruncate } from "@/lib/format";
import { cn } from "@/lib/utils";

/** A small outlined pill: status, evidence, expiry, permission. */
export function Chip({ className, children, ...props }: React.ComponentProps<"span">) {
  return (
    <Badge
      variant="outline"
      className={cn(
        "h-auto min-w-0 max-w-full gap-[5px] rounded-pill border-border px-2 py-px text-[11.5px] font-normal leading-normal text-muted-foreground whitespace-nowrap",
        className,
      )}
      {...props}
    >
      {children}
    </Badge>
  );
}

/**
 * An evidence chip. File names truncate in the middle so the extension stays; the full value is
 * in a tooltip (and in full in the detail view).
 */
export function EvidenceChip({ text, icon, bad, max = 48 }: { text: string; icon?: React.ReactNode; bad?: boolean; max?: number }) {
  const short = midTruncate(text, max);
  const chip = (
    <Chip className={cn(bad && "text-bad")} aria-label={text}>
      {icon}
      <span className="min-w-0 overflow-hidden text-ellipsis">{short}</span>
    </Chip>
  );
  if (short === text) return chip;
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex min-w-0 max-w-full" tabIndex={0} />}>{chip}</TooltipTrigger>
      <TooltipContent className="max-w-[min(92vw,420px)] [overflow-wrap:anywhere]">{text}</TooltipContent>
    </Tooltip>
  );
}

/** Uppercase section label with an optional muted aside on the right. */
export function SectionLabel({ children, aside, className, style }: { children: React.ReactNode; aside?: React.ReactNode; className?: string; style?: React.CSSProperties }) {
  return (
    <div className={cn("lbl", className)} style={style}>
      {children}
      {aside != null && <span className="aside text-muted-foreground">{aside}</span>}
    </div>
  );
}
