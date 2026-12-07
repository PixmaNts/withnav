import {
  CheckIcon, XIcon, ClockIcon, WarningIcon, QuestionIcon, InfoIcon, ReceiptIcon, TagIcon, HardDrivesIcon, EnvelopeSimpleIcon,
  CalendarBlankIcon, FileTextIcon, FlowArrowIcon, PaperPlaneTiltIcon, BellIcon, ShieldCheckIcon, ArrowClockwiseIcon,
  ChatCircleIcon, ArrowCounterClockwiseIcon, PlusIcon, ArrowBendDownRightIcon, HourglassIcon, ListBulletsIcon, DiamondIcon, LightningIcon,
  type Icon as PhIcon,
} from "@phosphor-icons/react"
import type { Icon } from "./model"
import { cn } from "@/lib/utils"

const MAP: Record<Icon, PhIcon> = {
  check: CheckIcon, x: XIcon, clock: ClockIcon, alert: WarningIcon, q: QuestionIcon, info: InfoIcon, receipt: ReceiptIcon, tag: TagIcon,
  server: HardDrivesIcon, mail: EnvelopeSimpleIcon, cal: CalendarBlankIcon, doc: FileTextIcon, flow: FlowArrowIcon, send: PaperPlaneTiltIcon,
  bell: BellIcon, shield: ShieldCheckIcon, refresh: ArrowClockwiseIcon, msg: ChatCircleIcon, undo: ArrowCounterClockwiseIcon, plus: PlusIcon,
  call: ArrowBendDownRightIcon, wait: HourglassIcon, list: ListBulletsIcon, diamond: DiamondIcon, bolt: LightningIcon,
}

export function Glyph({ icon, className, weight }: { icon: Icon; className?: string; weight?: "regular" | "bold" | "fill" }) {
  const C = MAP[icon]
  return <C aria-hidden className={cn("size-4 shrink-0", className)} weight={weight} />
}
