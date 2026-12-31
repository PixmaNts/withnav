/** What a conversation that asks for no permission, or cannot read its rules, says of itself. */
export function PermissionBadges({ yolo, unavailable }: { yolo?: boolean; unavailable?: string | null }) {
  if (yolo) return <span className="bypass-badge" title="YOLO: no permission control at all; set yolo to false in config.json to turn it off">⚠ YOLO</span>;
  return unavailable ? <span className="bypass-badge" title={unavailable}>⚠ Permission rules unavailable</span> : null;
}
