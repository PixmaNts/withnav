import { ownerZone } from "../engine/owner-zone"

/** A program's own words end with its last line; the rest is for who writes extensions, one click away. */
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

/** « 14:05 » today, « 23 décembre à 14:05 » another day, on the owner's clock. */
export function whenFr(iso?: string) {
  const at = new Date(iso ?? "")
  if (Number.isNaN(at.getTime())) return ""
  const timeZone = ownerZone()
  const day = (d: Date) => d.toLocaleDateString("fr-FR", { timeZone, day: "numeric", month: "long" })
  const hour = at.toLocaleTimeString("fr-FR", { timeZone, hour: "2-digit", minute: "2-digit" })
  return day(at) === day(new Date()) ? hour : `${day(at)} à ${hour}`
}
