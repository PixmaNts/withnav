import {
  ArrowDownIcon, CaretDownIcon, CaretLeftIcon, CaretRightIcon, CaretUpIcon, CheckCircleIcon, CheckIcon, CopyIcon,
  DotsThreeIcon, InfoIcon, MagnifyingGlassIcon, MinusIcon, SidebarIcon, SpinnerIcon, WarningIcon, XCircleIcon, XIcon,
  type IconProps,
} from "@phosphor-icons/react"
import type { ComponentType } from "react"

// shadcn's registry ships one placeholder per icon library; this design uses Phosphor, the WithNav icon set.
const ICONS: Record<string, ComponentType<IconProps>> = {
  ArrowDownIcon, CaretDownIcon, CaretLeftIcon, CaretRightIcon, CaretUpIcon, CheckCircleIcon, CheckIcon, CopyIcon,
  DotsThreeIcon, InfoIcon, MagnifyingGlassIcon, MinusIcon, SidebarIcon, SpinnerIcon, WarningIcon, XCircleIcon, XIcon,
}

type Props = IconProps & { phosphor: string; lucide?: string; tabler?: string; hugeicons?: string; remixicon?: string }

export function IconPlaceholder({ phosphor, lucide: _l, tabler: _t, hugeicons: _h, remixicon: _r, ...props }: Props) {
  const Icon = ICONS[phosphor] ?? InfoIcon
  return <Icon data-slot="icon" aria-hidden="true" {...props} />
}
