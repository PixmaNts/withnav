import {
  ArrowsClockwiseIcon, BellIcon, LightningIcon, CalendarBlankIcon, ChatTextIcon, CheckIcon, ClockIcon, DiamondIcon,
  FileTextIcon, FlowArrowIcon, HourglassIcon, InfoIcon, ListBulletsIcon, ArrowSquareOutIcon, PaperPlaneTiltIcon,
  PlusSquareIcon, QuestionIcon, ReceiptIcon, RowsIcon, ShieldIcon, TagIcon, TrashIcon, UsersIcon, WarningIcon, XIcon,
  EnvelopeSimpleIcon, HardDrivesIcon, type Icon as PhosphorIcon, type IconProps,
} from "@phosphor-icons/react";
import type { IconName } from "@/api/types";

// The prototype's stroke icons, mapped to Phosphor (the brand book's icon set).
const MAP: Record<IconName, PhosphorIcon> = {
  check: CheckIcon, x: XIcon, clock: ClockIcon, alert: WarningIcon, question: QuestionIcon, info: InfoIcon,
  receipt: ReceiptIcon, tag: TagIcon, server: HardDrivesIcon, mail: EnvelopeSimpleIcon, calendar: CalendarBlankIcon,
  list: ListBulletsIcon, flow: FlowArrowIcon, users: UsersIcon, send: PaperPlaneTiltIcon, bolt: LightningIcon,
  diamond: DiamondIcon, wait: HourglassIcon, bell: BellIcon, plus: PlusSquareIcon, call: ArrowSquareOutIcon,
  trash: TrashIcon, shield: ShieldIcon, refresh: ArrowsClockwiseIcon, message: ChatTextIcon, doc: FileTextIcon,
  record: RowsIcon,
};

export function Icon({ name, size = 14, ...props }: { name: IconName } & IconProps) {
  const C = MAP[name] ?? InfoIcon;
  return <C size={size} aria-hidden="true" className={props.className} style={{ flex: "none", ...props.style }} weight={props.weight ?? "regular"} />;
}
