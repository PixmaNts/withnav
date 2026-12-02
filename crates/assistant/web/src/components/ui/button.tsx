import { Button as ButtonPrimitive } from "@base-ui/react/button";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

// shadcn's Button, restyled to the assistant's controls: 6px radius, 12.5px text, a 30px row on
// desktop that grows to 44px on a phone, press feedback (scale 0.97, 160ms) and hover only under
// a mouse (the `hover:` variant is gated in index.css).
const buttonVariants = cva(
  "press inline-flex shrink-0 items-center justify-center gap-1.5 rounded-md border text-[12.5px] leading-tight text-center cursor-pointer select-none outline-none transition-[transform,border-color,background-color,color,filter] duration-150 [transition-timing-function:var(--ease-out)] active:not-disabled:scale-[0.97] disabled:opacity-45 disabled:cursor-default [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-3.5",
  {
    variants: {
      variant: {
        default: "border-border bg-card text-foreground hover:not-disabled:border-muted-foreground",
        primary: "border-primary bg-primary text-primary-foreground font-medium hover:not-disabled:brightness-105",
        ghost: "border-transparent bg-transparent text-muted-foreground hover:text-foreground hover:border-border",
        /** One option among several, with an optional second line. */
        choice: "flex-col items-start gap-0.5 text-left border-border bg-card text-foreground hover:not-disabled:border-muted-foreground",
        link: "border-0 bg-transparent px-0.5 text-info hover:underline",
        destructive: "border-destructive bg-destructive text-white font-medium hover:not-disabled:brightness-105",
      },
      size: {
        default: "min-h-[30px] px-[11px] py-[5px] max-sm:min-h-11 max-sm:text-[14px] max-sm:flex-[1_1_140px]",
        compact: "min-h-[30px] px-[11px] py-[5px]",
        choice: "px-3 py-[7px] max-sm:min-h-11 max-sm:text-[14px] max-sm:flex-[1_1_140px]",
        link: "min-h-6 p-0",
        icon: "size-11 p-0",
      },
    },
    defaultVariants: { variant: "default", size: "default" },
  },
);

function Button({
  className,
  variant = "default",
  size,
  ...props
}: ButtonPrimitive.Props & VariantProps<typeof buttonVariants>) {
  const s = size ?? (variant === "choice" ? "choice" : variant === "link" ? "link" : "default");
  return <ButtonPrimitive data-slot="button" className={cn(buttonVariants({ variant, size: s, className }))} {...props} />;
}

export { Button, buttonVariants };
