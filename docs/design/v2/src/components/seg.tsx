import { SegmentedControl, SegmentedControlIndicator, SegmentedControlItem } from "@ui-sdk/react/segmented-control"
import { cn } from "@/lib/utils"

type Option<T extends string> = { value: T; label: React.ReactNode; badge?: React.ReactNode }

// shadcn ships no segmented control yet: this styles UI SDK's own one with the theme. No sliding: it is switched often.
export function Seg<T extends string>({ label, value, onChange, options, size = "sm", className }: {
  label: string
  value: T
  onChange: (v: T) => void
  options: Option<T>[]
  size?: "sm" | "md"
  className?: string
}) {
  return (
    <SegmentedControl
      aria-label={label}
      value={value}
      onValueChange={(v) => v != null && onChange(v as T)}
      className={cn("relative isolate inline-flex max-w-full flex-wrap rounded-md border bg-background p-0.5", className)}
    >
      <SegmentedControlIndicator className="absolute z-[-1] hidden rounded-[5px] bg-tint data-visible:block [top:var(--segmented-control-indicator-top)] [left:var(--segmented-control-indicator-left)] [width:var(--segmented-control-indicator-width)] [height:var(--segmented-control-indicator-height)]" />
      {options.map((o) => (
        <SegmentedControlItem
          key={o.value}
          value={o.value}
          className={cn(
            "inline-flex cursor-pointer items-center gap-1.5 rounded-[5px] px-2.5 whitespace-nowrap text-muted-foreground outline-none select-none data-checked:font-medium data-checked:text-accent-text focus-visible:ring-2 focus-visible:ring-ring",
            size === "sm" ? "h-7 text-xs" : "h-9 text-sm",
          )}
        >
          {o.label}
          {o.badge}
        </SegmentedControlItem>
      ))}
    </SegmentedControl>
  )
}
