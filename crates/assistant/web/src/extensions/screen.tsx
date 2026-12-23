import { useCallback, useEffect, useState } from "react"
import { ChatsCircleIcon, DownloadSimpleIcon, PuzzlePieceIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Page, useHashArg } from "../app"
import { discuss } from "../engine/chat-route"
import type { With } from "../display/read"
import { visible } from "../display/values"
import { Callout, Loading, plural } from "../ui"
import { why } from "./ask"
import { Abilities } from "./card"
import { askBack, askRemoval, lookAgain, readDetail, refreshExtensions, useExtensions, type Detail, type ExtensionItem } from "./client"
import { Guard, ViewBox } from "./view"
import { Reason, whenFr } from "./words"

/** The extension, the view and the inputs that a `#page/…` address names. */
export function pageOf(arg: string): { id: string; view: string; given: With } {
  const cut = arg.indexOf("?")
  const [id = "", view = ""] = (cut < 0 ? arg : arg.slice(0, cut)).split("/")
  let given: With = {}
  if (cut >= 0) try { given = JSON.parse(arg.slice(cut + 1)) as With } catch { /* a broken link opens the page itself */ }
  return { id, view, given }
}

export function ExtensionScreen() {
  const all = useExtensions()
  const { id, view, given } = pageOf(useHashArg())
  if (!all) return <Page><Loading rows={3} /></Page>
  const of = all.find((e) => e.id === id && e.state !== "proposed")
  if (!of) return <Page><Callout title="Cette page n’est pas là">Son extension attend votre accord sur Aujourd’hui, ou elle a été retirée.</Callout></Page>
  const at = of.views.find((v) => v.name === view)?.name ?? (view || (of.views.find((v) => v.place === "bar") ?? of.views[0])?.name)
  return (
    <Page wide>
      {of.state === "suspended"
        ? <Callout tone="warn" title={`L’extension « ${of.title} » est suspendue`}><p className="m-0 [overflow-wrap:anywhere]">{of.reason}</p><p className="m-0">Ses données sont intactes. Regardez-la de nouveau, revenez à une version d’avant, ou demandez au Coordinateur de la réparer.</p></Callout>
        : at && <Guard key={`${id}/${at}/${JSON.stringify(given)}`}><ViewBox of={of} view={at} given={given} page /></Guard>}
      <Button variant="outline" size="sm" className="self-start" data-action="extension-discuss" onClick={() => discuss({ id: of.id, title: of.title })}>
        <ChatsCircleIcon aria-hidden />Modifier avec le Coordinateur
      </Button>
      <Manage of={of} open={of.state === "suspended"} />
    </Page>
  )
}

const STATE_FR: Record<string, string> = { approved: "approuvée", refused: "refusée", expired: "sans réponse", withdrawn: "remplacée", pending: "attend votre réponse" }

/** What he may do with an extension. Going back and removing go through a card, like every change. */
function Manage({ of, open }: { of: ExtensionItem; open: boolean }) {
  const [shown, setShown] = useState(open)
  const [detail, setDetail] = useState<Detail | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const read = useCallback(() => readDetail(of.id).then((d) => { setDetail(d); setError(null) }, (e) => setError(why(e))), [of.id])
  useEffect(() => { if (shown) void read() }, [shown, read, of.version, of.state, of.card_id])
  const ask = async (work: Promise<unknown>, then?: string) => {
    setBusy(true)
    try { await work; setError(null); await refreshExtensions(); if (then) location.hash = then } catch (e) { setError(why(e)) } finally { setBusy(false) }
  }
  const versions = detail?.versions.filter((v) => v.state !== "withdrawn") ?? []
  return (
    <details open={open} className="more border-t pt-3" data-section="extension-manage" onToggle={(e) => setShown(e.currentTarget.open)}>
      <summary className="inline-flex min-h-7 items-center gap-1 rounded text-meta text-accent-text underline-offset-4 hover:underline pointer-coarse:min-h-11"><PuzzlePieceIcon aria-hidden className="size-4" />Gérer cette extension</summary>
      <div className="flex max-w-prose flex-col gap-5 pt-3">
        <p className="m-0 text-muted-foreground">Pour la changer, dites-le au Coordinateur dans une conversation.</p>
        {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
        {!detail && !error && <Loading rows={2} />}
        {detail && <>
          <Abilities all={detail.abilities} />
          <section className="flex flex-col gap-1.5">
            <h3 className="m-0 font-medium">Ses données</h3>
            <p className="m-0 text-muted-foreground">{detail.copies.length ? `${plural(detail.copies.length, "copie gardée", "copies gardées")} avant un changement de version. ` : ""}Elles sont dans les sauvegardes de Bosco.</p>
            <span className="flex flex-wrap gap-2">
              <Download href={`/api/v1/extensions/${of.id}/export`}>Tout, en SQLite</Download>
              {detail.tables.map(([name, rows]) => <Download key={name} href={`/api/v1/extensions/${of.id}/export/${encodeURIComponent(name)}`}>{`${name}, en CSV (${plural(rows, "ligne")})`}</Download>)}
            </span>
          </section>
          <section className="flex flex-col gap-1.5">
            <h3 className="m-0 font-medium">Ses versions</h3>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{versions.map((v) => (
              <li key={v.version} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3.5 py-2">
                <span className="min-w-0 flex-1 basis-60 [overflow-wrap:anywhere]"><b className="font-medium">Version {v.version}</b> <span className="text-muted-foreground">{v.active ? "en service" : STATE_FR[v.state] ?? v.state}, {whenFr(v.at)}</span><br />{visible(v.sentence)}</span>
                {!v.active && v.state === "approved" && <Button size="sm" variant="outline" disabled={busy} onClick={() => void ask(askBack(of.id, v.version), "aujourdhui")}>Y revenir</Button>}
              </li>
            ))}</ul>
          </section>
        </>}
        <span className="flex flex-wrap gap-2">
          {of.state === "suspended" && <Button size="sm" disabled={busy} onClick={() => void ask(lookAgain(of.id))}>Regarder de nouveau</Button>}
          <Button size="sm" variant="outline" disabled={busy} onClick={() => void ask(askRemoval(of.id), "aujourdhui")}>Retirer cette extension</Button>
        </span>
        <p className="m-0 text-meta text-muted-foreground">Revenir ou retirer prépare une carte sur Aujourd’hui : rien ne change avant votre réponse.</p>
      </div>
    </details>
  )
}

const Download = ({ href, children }: { href: string; children: string }) => (
  <a href={href} download className="inline-flex min-h-7 items-center gap-1.5 rounded-md border px-2.5 text-meta text-foreground no-underline hover:bg-muted pointer-coarse:min-h-11"><DownloadSimpleIcon aria-hidden className="size-3.5" />{children}</a>
)
