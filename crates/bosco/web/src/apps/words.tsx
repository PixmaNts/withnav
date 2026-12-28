import { DownloadSimpleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { hourFr, ownerZone } from "../engine/owner-zone"

/** A program's own words end with its last line; the rest is for who writes apps, one click away. */
export function Reason({ text }: { text: string }) {
  const lines = text.trim().split("\n")
  const last = lines.filter((line) => !line.trim().startsWith("hint:")).at(-1) ?? ""
  return (
    <>
      <p className="m-0 [overflow-wrap:anywhere]">{last.replace(/^(ValueError|OSError|TimeoutError|PermissionError): /, "")}</p>
      {lines.length > 1 && <details className="text-meta text-muted-foreground"><summary>Détail</summary><pre className="m-0 mt-1 overflow-x-auto font-mono whitespace-pre-wrap">{text}</pre></details>}
    </>
  )
}

/** A download of one export: SQLite or CSV, wrapping a long table name where it is needed. */
export const Download = ({ href, children, wrap }: { href: string; children: string; wrap?: boolean }) => (
  <a href={href} download className={cn("inline-flex min-h-7 items-center gap-1.5 rounded-md border px-2.5 text-meta text-foreground no-underline hover:bg-muted pointer-coarse:min-h-11", wrap && "[overflow-wrap:anywhere]")}>
    <DownloadSimpleIcon aria-hidden className={cn("size-3.5", wrap && "shrink-0")} />{children}
  </a>
)

/** « 14:05 » today, « 23 décembre à 14:05 » another day, on the owner's clock. */
export function whenFr(iso?: string) {
  const at = new Date(iso ?? "")
  if (Number.isNaN(at.getTime())) return ""
  const timeZone = ownerZone()
  const day = (d: Date) => d.toLocaleDateString("fr-FR", { timeZone, day: "numeric", month: "long" })
  const hour = hourFr(at)
  return day(at) === day(new Date()) ? hour : `${day(at)} à ${hour}`
}
