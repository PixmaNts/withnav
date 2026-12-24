import { useCallback, useEffect, useState } from "react"
import { DownloadSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { typo, visible } from "../display/values"
import { Loading, plural } from "../ui"
import { why } from "./ask"
import { askBack, askRestore, eraseAside, readAside, type Aside } from "./client"
import { Reason } from "./words"

/** « 40 Ko », « 1,2 Mo ». */
const weight = (bytes: number) => (bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} Ko` : `${(bytes / 1024 / 1024).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`)
/** The day of an instant Bosco already wrote on the owner's clock. */
const day = (at: string) => {
  const [y, m, d] = at.slice(0, 10).split("-").map(Number)
  const said = new Date(Date.UTC(y, m - 1, d, 12))
  return Number.isNaN(said.getTime()) ? at : `${said.toLocaleDateString("fr-FR", { timeZone: "UTC", day: "numeric", month: "long", year: "numeric" })} à ${at.slice(11, 19)}`
}

/** When it was set aside, numbered as its folder is when two fell in one second: nobody erases one for the other. */
const when = (item: Aside) => {
  const n = /T\d\dh\d\dh\d\d-(\d+)$/.exec(item.folder)?.[1]
  return `${day(item.at)}${n ? ` (n° ${n})` : ""}`
}

/** The data set aside by removals and returns: he takes it, erases it, or asks for it back. */
export function AsideScreen() {
  const [items, setItems] = useState<Aside[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [erasing, setErasing] = useState("")
  const [busy, setBusy] = useState(false)
  const read = useCallback(() => readAside().then(setItems, (e) => setError(why(e))), [])
  useEffect(() => { void read() }, [read])
  const ask = async (work: Promise<unknown>, then?: string) => {
    setBusy(true)
    try { await work; setError(null); setErasing(""); if (then) location.hash = then; else await read() } catch (e) { setError(why(e)) } finally { setBusy(false) }
  }
  return (
    <section className="flex max-w-prose flex-col gap-4" data-section="extensions-aside">
      <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Données de côté</h1>
      <p className="m-0 text-muted-foreground">{typo("Les données des extensions retirées, et celles qu’un retour a remplacées. Elles sont dans les sauvegardes de Bosco.")}</p>
      {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
      {!items && !error && <Loading rows={2} />}
      {items?.length === 0 && <p className="m-0">Aucune donnée de côté.</p>}
      <ul className="m-0 flex list-none flex-col gap-3 p-0">{items?.map((item) => (
        <li key={item.folder} className="flex min-w-0 flex-col gap-2 rounded-xl border bg-card px-3.5 py-3">
          <p className="m-0 [overflow-wrap:anywhere]"><b className="font-medium">{visible(item.title)}</b> <span className="text-muted-foreground">{typo(`Mises de côté le ${when(item)}, ${weight(item.size)}. ${item.version ? `Version ${item.version}.` : "Origine inconnue."}`)}</span></p>
          <span className="flex flex-wrap gap-2">
            <Download href={at(item, "/export")}>Tout, en SQLite</Download>
            {item.tables.map(([name, rows]) => <Download key={name} href={at(item, `/export/${encodeURIComponent(name)}`)}>{`${name}, en CSV (${plural(rows, "ligne")})`}</Download>)}
          </span>
          {item.state === "none" && <p className="m-0 text-meta">{typo(`Aucune extension « ${item.id} » n’est en service. Demandez au Coordinateur de la réécrire${item.back ? `, ou revenez à la version ${item.back}` : ""} ; vous pourrez ensuite remettre ces données.`)}</p>}
          {item.state === "suspended" && <p className="m-0 text-meta [overflow-wrap:anywhere]">{typo(`L’extension est suspendue. ${item.reason ?? ""}`)}</p>}
          <span className="flex flex-wrap gap-2">
            {item.state === "active" && <Button size="sm" disabled={busy} onClick={() => void ask(askRestore(item.folder), "aujourdhui")}>Remettre ces données</Button>}
            {item.state === "none" && !!item.back && <Button size="sm" variant="outline" disabled={busy} onClick={() => void ask(askBack(item.id, item.back!), "aujourdhui")}>Revenir à la version {item.back}</Button>}
            {erasing !== item.folder && <Button size="sm" variant="ghost" disabled={busy} onClick={() => setErasing(item.folder)}>Effacer pour de bon</Button>}
          </span>
          {erasing === item.folder && (
            <div role="group" aria-label="Confirmer l’effacement" className="flex flex-col gap-2 rounded-md bg-warn/10 px-3 py-2">
              <p className="m-0">{typo(`Effacer les données de « ${visible(item.title)} » mises de côté le ${when(item)} ? Bosco ne pourra plus les remettre ; seules les sauvegardes déjà faites les gardent.`)}</p>
              <span className="flex flex-wrap gap-2">
                <Button size="sm" variant="destructive" disabled={busy} onClick={() => void ask(eraseAside(item.folder))}>Oui, effacer</Button>
                <Button size="sm" variant="outline" disabled={busy} onClick={() => setErasing("")}>Annuler</Button>
              </span>
            </div>
          )}
        </li>
      ))}</ul>
      <p className="m-0 text-meta text-muted-foreground">{typo("Remettre des données prépare une carte sur Aujourd’hui : rien ne change avant votre réponse.")}</p>
    </section>
  )
}

const at = (item: Aside, what: string) => `/api/v1/extensions-aside/${encodeURIComponent(item.folder)}${what}`
const Download = ({ href, children }: { href: string; children: string }) => (
  <a href={href} download className="inline-flex min-h-7 items-center gap-1.5 rounded-md border px-2.5 text-meta text-foreground no-underline [overflow-wrap:anywhere] hover:bg-muted pointer-coarse:min-h-11"><DownloadSimpleIcon aria-hidden className="size-3.5 shrink-0" />{children}</a>
)
