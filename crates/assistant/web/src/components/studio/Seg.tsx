import { cn } from "@/lib/utils";

/**
 * A segmented control: Studio tabs and Replay samples. Switching never animates (high frequency).
 * `current` marks the chosen segment as the page (tabs that navigate) or as pressed (local state).
 */
export function Seg<T extends string>({
  value,
  options,
  onChange,
  label,
  current = "pressed",
}: {
  value: T;
  options: { id: T; label: string }[];
  onChange: (v: T) => void;
  label: string;
  current?: "page" | "pressed";
}) {
  return (
    <div role="group" aria-label={label} className="flex w-max max-w-full flex-wrap overflow-hidden rounded-md border border-border">
      {options.map((o) => {
        const on = o.id === value;
        return (
          <button
            key={o.id}
            type="button"
            aria-pressed={current === "pressed" ? on : undefined}
            aria-current={current === "page" && on ? "page" : undefined}
            onClick={() => onChange(o.id)}
            className={cn(
              "min-h-7 cursor-pointer border-0 px-2.5 py-1 text-[12px] whitespace-nowrap max-sm:min-h-9",
              on ? "bg-tint font-medium text-at" : "bg-transparent text-muted-foreground",
            )}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}
