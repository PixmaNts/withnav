import { Callout, Pill } from "../ui"
import type { RunItem } from "./api"
import { dateFr } from "./task-words"

/** Beside a run's state in a list: its detail was erased, so opening it shows only what is kept. */
export function ErasedPill({ run }: { run: RunItem }) {
  return run.detail_erased_at ? <Pill>détail effacé</Pill> : null
}

/** At the top of an erased run: what is gone, so that a path without results never reads as steps that did nothing. */
export function ErasedNotice({ run }: { run: RunItem }) {
  if (!run.detail_erased_at) return null
  return (
    <Callout title={<>Détail effacé le {dateFr(run.detail_erased_at)}</>}>
      L’événement reçu, les données et les résultats des étapes et les réponses des outils ont été effacés
      définitivement, selon la durée choisie dans <a className="text-info underline" href="#administration/reglages/conservation">Administration › Réglages</a>. Le chemin, les dates, l’état, les sorties
      déclarées et l’état des envois sont gardés.
    </Callout>
  )
}
