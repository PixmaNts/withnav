"use client"

import * as React from "react"
import {
  CheckboxIndicator,
  Checkbox as CheckboxPrimitive,
} from "@ui-sdk/react/checkbox"
import { cn } from "cn"

import { IconPlaceholder } from "@/components/icon-placeholder"

function Checkbox({
  className,
  ...props
}: React.ComponentProps<typeof CheckboxPrimitive>) {
  return (
    <CheckboxPrimitive
      className={cn(
        "cn-checkbox group/checkbox peer relative data-indeterminate:border-warn data-indeterminate:text-warn shrink-0 outline-none after:absolute after:-inset-x-3 after:-inset-y-2 disabled:cursor-not-allowed disabled:opacity-50",
        className
      )}
      {...props}
    >
      <CheckboxIndicator className="cn-checkbox-indicator grid place-content-center text-current transition-none">
        <IconPlaceholder
          lucide="CheckIcon"
          tabler="IconCheck"
          hugeicons="Tick02Icon"
          phosphor="CheckIcon"
          remixicon="RiCheckLine"
          className="group-data-indeterminate/checkbox:hidden"
        />
        {/* A partial selection shows a dash, not a tick: "some of these", never "all of these". */}
        <IconPlaceholder
          lucide="MinusIcon"
          tabler="IconMinus"
          hugeicons="MinusSignIcon"
          phosphor="MinusIcon"
          remixicon="RiSubtractLine"
          className="hidden group-data-indeterminate/checkbox:block"
        />
      </CheckboxIndicator>
    </CheckboxPrimitive>
  )
}

export { Checkbox }
