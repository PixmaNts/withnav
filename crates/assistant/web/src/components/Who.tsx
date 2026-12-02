import type { Actor, PersonaId } from "@/api/types";
import { cn } from "@/lib/utils";

export const PERSONA: Record<PersonaId, { name: string; color: string; topic: string }> = {
  coord: { name: "Coordinator", color: "var(--nav)", topic: "General" },
  budget: { name: "Budget", color: "var(--lux)", topic: "Budget" },
  ops: { name: "Ops", color: "var(--vig)", topic: "Tech" },
  shop: { name: "Shopper", color: "var(--car)", topic: "Shopping" },
};

export function actorName(a: Actor): string {
  switch (a.kind) {
    case "persona":
      return PERSONA[a.id].name;
    case "owner":
      return "You";
    case "nobody":
      return "Nobody — done";
    default:
      return a.label;
  }
}

export function actorColor(a: Actor): string {
  switch (a.kind) {
    case "persona":
      return PERSONA[a.id].color;
    case "owner":
      return "var(--tx)";
    case "nobody":
      return "var(--gr)";
    default:
      return "var(--mu)";
  }
}

/** A persona or actor: a small square mark and the name. Names wrap, never truncate. */
export function Who({
  actor,
  persona,
  label,
  wrap,
  className,
  style,
}: {
  actor?: Actor;
  persona?: PersonaId;
  /** Overrides the name, e.g. "Budget asks". */
  label?: string;
  wrap?: boolean;
  className?: string;
  style?: React.CSSProperties;
}) {
  const a: Actor = actor ?? { kind: "persona", id: persona ?? "coord" };
  return (
    <span
      className={cn("inline-flex gap-[5px] text-[11.5px] text-muted-foreground", wrap ? "items-start whitespace-normal min-w-0" : "items-center whitespace-nowrap", className)}
      style={style}
    >
      <i className={cn("inline-block size-[7px] flex-none rounded-[2px]", wrap && "mt-[0.45em]")} style={{ background: actorColor(a) }} />
      <span className={cn(wrap && "min-w-0 [overflow-wrap:anywhere]")}>{label ?? actorName(a)}</span>
    </span>
  );
}
