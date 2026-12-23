import { FrameCornersIcon, SquaresFourIcon, type Icon } from "@phosphor-icons/react"
import { Page, useHashArg } from "../app"
import { Loading } from "../ui"
import { useExtensions } from "../extensions/client"
import { ExtensionScreen } from "../extensions/screen"
import { useKept } from "./kept"
import { KeptPage } from "./kept-views"

/**
 * The owner's own pages, the ones he added to Bosco's screens. Whatever adds one joins this list and nothing else: the
 * bar of applications (`../apps`) only reads it, without knowing what a page holds. `proposed` is how its program would
 * have it look.
 */
export type OwnPage = { id: string; label: string; href: string; icon: Icon; proposed?: { icon?: string; color?: string } }
export const pageHref = (id: string) => `#page/${encodeURIComponent(id)}`

export function useOwnPages(): OwnPage[] {
  const kept = useKept().kept.filter((k) => k.place === "page").map((k) => ({ id: k.id, label: k.name, href: pageHref(k.id), icon: FrameCornersIcon }))
  const extensions = useExtensions() ?? []
  const views = extensions.filter((e) => e.state !== "proposed").flatMap((e) =>
    e.views.filter((v) => v.place === "bar").map((v) => {
      const id = `${e.id}/${v.name}`
      return { id, label: v.title, href: `#page/${id}`, icon: SquaresFourIcon, proposed: { ...(v.icon && { icon: v.icon }), ...(v.color && { color: v.color }) } }
    }))
  return [...kept, ...views]
}

/** The page the address names (`#page/<id>`). */
export function OwnPageScreen() {
  const id = useHashArg()
  const { kept, at, error } = useKept()
  if (id.includes("/")) return <ExtensionScreen />
  const found = kept.find((k) => k.id === id)
  if (found) return <KeptPage kept={found} />
  if (!at && !error) return <Page><Loading rows={2} label="Lecture de la page" /></Page>
  return (
    <Page>
      <p role="status" className="m-0">{error ? `Cette page n’a pas pu être lue (${error}).` : "Cette page n’existe plus."}</p>
      <a href="#aujourdhui" className="text-accent-text">Revenir à Aujourd’hui</a>
    </Page>
  )
}
