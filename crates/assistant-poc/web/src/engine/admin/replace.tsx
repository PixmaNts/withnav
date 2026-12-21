import { useEffect, useRef, useState } from "react"
import { ArrowRightIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Field, FieldLabel } from "@/components/ui/field"
import { plural } from "../../ui"
import { EngineError } from "../api"
import { previewReplacement, type AdminState, type ReplacementDone, type ReplacementExclusion, type ReplacementPreview } from "../admin-api"
import { Banner, SELECT } from "./parts"
import { API_LABEL, describe, roleLabel } from "./shared"

/** The pending approval cards (a workflow proposal waits there) are decided from « Aujourd’hui », where every card is. */
const CARDS_HREF = "#aujourdhui"

type Phase = "preview" | "apply" | "undo"

/** One refused write's diagnostics: the engine's code and message, which the admin client joins as « code : message ». */
const diagnostics = (error: EngineError) => error.fields.map((field) => {
  const cut = field.message.indexOf(" : ")
  return cut < 0 ? { code: "", message: field.message } : { code: field.message.slice(0, cut), message: field.message.slice(cut + 3) }
})

/**
 * What a refused replacement, preview or undo means to the owner. A refusal of the engine (422) names its reason by
 * diagnostic code; a revision that moved (409 `settings_changed`) and an undo that no longer fits (409
 * `replacement_changed`) have a code of their own; an undo that is gone (404) has no body worth reading.
 */
export function replacementRefusal(error: unknown, phase: Phase): string {
  const nothing = phase === "undo" ? "Rien n’a été restauré." : phase === "apply" ? "Rien n’a été remplacé." : ""
  if (!(error instanceof EngineError)) return `${phase === "undo" ? "Annulation" : "Remplacement"} impossible : ${describe(error)}. ${nothing}`.trim()
  if (error.unknown) {
    return phase === "preview"
      ? "Aperçu impossible : la réponse s’est perdue. Choisissez le modèle à nouveau."
      : `Réponse perdue : on ne sait pas si ${phase === "undo" ? "l’annulation" : "le remplacement"} a abouti. L’écran relit l’état ; vérifiez-le avant de réessayer.`
  }
  if (error.status === 404 && phase === "undo") {
    return "L’annulation n’est plus possible : le délai de dix minutes est passé ou le service a redémarré. Réattribuez les usages à la main dans Rôles."
  }
  if (error.status === 409 && error.code === "replacement_changed") {
    return "Annulation impossible : un rôle ou une persona touché a été modifié depuis le remplacement. Rien n’a été restauré ; corrigez-les à la main."
  }
  if (error.status === 409 && error.code === "settings_changed") {
    return ["Les réglages ont changé ailleurs.", nothing, "L’écran les a relus : vérifiez, puis recommencez."].filter(Boolean).join(" ")
  }
  const found = diagnostics(error)
  const has = (code: string) => found.find((entry) => entry.code === code)
  if (phase === "undo" && error.status === 422) {
    return "Annulation impossible : l’ancien modèle n’est plus au catalogue. Rien n’a été restauré ; l’annulation reste possible jusqu’à la fin du délai."
  }
  const reason = has("wrong_api")
    ? "Ce modèle n’est pas du même type d’API que l’ancien : un rôle ne peut pas l’utiliser."
    : has("same_model")
      ? "Choisissez un autre modèle : on ne remplace pas un modèle par lui-même."
      : has("persona_refused")
        ? `Une persona refuse ce modèle${has("persona_refused")?.message ? ` : ${has("persona_refused")?.message}` : ""}.`
        : has("disabled_model")
          ? "Ce modèle est désactivé : activez-le d’abord."
          : has("unknown_model")
            ? "Ce modèle n’existe pas au catalogue."
            : `${phase === "undo" ? "Annulation" : "Remplacement"} refusé (${describe(error)}).`
  return `${reason} ${nothing}`.trim()
}

/** Why a workflow keeps its model, in the owner's words. */
export function exclusionText({ reason }: ReplacementExclusion): string {
  if (reason === "one_shot_past") return "exécution unique déjà passée : il n’a plus rien à exécuter, il garde son modèle."
  if (reason === "proposal_refused") return "proposition refusée : aucune carte n’a pu être créée, il garde son modèle. Modifiez-le à la main si besoin."
  return `gardé tel quel (${reason || "raison inconnue"}).`
}

type Plan = { status: "idle" } | { status: "loading" } | { status: "ready"; data: ReplacementPreview } | { status: "error"; text: string }

export const usagesOf = (usage: { roles: string[]; personas: string[]; workflows: string[] }) => usage.roles.length + usage.personas.length + usage.workflows.length

/**
 * Replace one model by another everywhere it is named. The dialog opens empty: the owner chooses, nothing is
 * suggested and nothing is pre-selected, because the replacement decides what every role, persona and workflow
 * calls from now on. Choosing loads a read-only preview; only « Remplacer » writes.
 */
export function ReplaceDialog({ alias, state, busy, blocked, onClose, onApply, onSignedOut }: {
  alias: string
  state: AdminState
  busy: boolean
  /** Assignments the owner edited and did not save: a replacement rewrites them, so it waits. */
  blocked: boolean
  onClose: () => void
  /** Resolves to the refusal to show, or `null` once the replacement is written (the caller closes the dialog). */
  onApply: (to: string, variant: string | null) => Promise<string | null>
  onSignedOut: () => void
}) {
  const source = state.models.find((model) => model.alias === alias)
  // Same API kind only: a role of one kind cannot call a model of another. Disabled models and models of a disabled
  // connection cannot serve a call either, and the model itself is no replacement.
  const candidates = state.models.filter((model) => source !== undefined && model.api === source.api && model.enabled && model.provider_enabled && model.alias !== alias)
  const [to, setTo] = useState("")
  const [variant, setVariant] = useState("")
  const [plan, setPlan] = useState<Plan>({ status: "idle" })
  const [applying, setApplying] = useState(false)
  const [refusal, setRefusal] = useState<string | null>(null)
  const signedOut = useRef(onSignedOut)
  signedOut.current = onSignedOut
  const target = candidates.find((model) => model.alias === to)
  const variants = Object.keys(target?.variants ?? {})

  useEffect(() => {
    setRefusal(null)
    if (!to) {
      setPlan({ status: "idle" })
      return
    }
    let live = true
    setPlan({ status: "loading" })
    previewReplacement(alias, to, variant || null).then(
      (data) => { if (live) setPlan({ status: "ready", data }) },
      (error: unknown) => {
        if (!live) return
        if (error instanceof EngineError && error.status === 401) {
          signedOut.current()
          return
        }
        setPlan({ status: "error", text: replacementRefusal(error, "preview") })
      },
    )
    return () => { live = false }
  }, [alias, to, variant])

  const count = plan.status === "ready" ? usagesOf(plan.data) : 0
  const ready = plan.status === "ready" && count > 0 && !blocked && !busy && !applying
  const apply = async () => {
    setApplying(true)
    setRefusal(null)
    const text = await onApply(to, variant || null)
    // On success the caller closes this dialog; a refusal stays here, next to the choice that caused it.
    setApplying(false)
    if (text) setRefusal(text)
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !applying) onClose() }}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] w-[calc(100vw-1.5rem)] max-w-lg overflow-y-auto" data-section="replace-dialog">
        <DialogHeader>
          <DialogTitle className="[overflow-wrap:anywhere]">Remplacer {alias}</DialogTitle>
          <DialogDescription>Choisissez un modèle, vérifiez qui change, puis remplacez. Rien ne bouge avant de confirmer.</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3">
          <Field>
            <FieldLabel htmlFor="replace-to">Remplacer par</FieldLabel>
            <select id="replace-to" className={SELECT} value={to} disabled={applying}
              onChange={(event) => { setTo(event.target.value); setVariant("") }}>
              <option value="">— choisir un modèle</option>
              {candidates.map((model) => <option key={model.alias} value={model.alias}>{model.alias}</option>)}
            </select>
          </Field>
          {candidates.length === 0 && (
            <p className="m-0 text-meta text-muted-foreground">
              Aucun autre modèle activé de même type ({API_LABEL[(source?.api ?? "chat") as keyof typeof API_LABEL] ?? source?.api}) : déclarez-en ou activez-en un d’abord.
            </p>
          )}
          {to && variants.length > 0 && (
            <Field>
              <FieldLabel htmlFor="replace-variant">Variante (facultatif)</FieldLabel>
              <select id="replace-variant" className={SELECT} value={variant} disabled={applying} onChange={(event) => setVariant(event.target.value)}>
                <option value="">— aucune variante</option>
                {variants.map((name) => <option key={name} value={name}>{name}</option>)}
              </select>
            </Field>
          )}
          {plan.status === "loading" && <p role="status" className="m-0 text-muted-foreground">Lecture de l’aperçu…</p>}
          {plan.status === "error" && <p role="alert" className="m-0 text-destructive">{plan.text}</p>}
          {plan.status === "ready" && <Preview from={alias} to={to} variant={variant} data={plan.data} />}
          {blocked && (
            <p className="m-0 text-warn" data-section="replace-blocked">
              Enregistrez ou annulez vos modifications des rôles avant de remplacer : le remplacement réécrit les rôles et vos changements non enregistrés se perdraient.
            </p>
          )}
          {refusal && <p role="alert" className="m-0 text-destructive" data-section="replace-refusal">{refusal}</p>}
        </div>
        <DialogFooter>
          <Button variant="ghost" onClick={onClose} disabled={applying}>Ne pas remplacer</Button>
          <Button data-action="replace-apply" disabled={!ready} onClick={() => void apply()}>
            {applying ? "Remplacement…" : plan.status === "ready" && count > 0 ? `Remplacer dans ${plural(count, "usage")}` : "Remplacer"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function Preview({ from, to, variant, data }: { from: string; to: string; variant: string; data: ReplacementPreview }) {
  const changes = [
    ...data.roles.map((role) => ({ label: roleLabel(role), note: "" })),
    ...data.personas.map((persona) => ({ label: `Persona ${persona}`, note: "" })),
    ...data.workflows.map((workflow) => ({ label: `Workflow ${workflow}`, note: "une carte d’approbation sera créée" })),
  ]
  return (
    <div className="flex flex-col gap-3" data-section="replace-preview">
      <p className="m-0 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 font-mono text-meta [overflow-wrap:anywhere]">
        <s className="text-destructive">{from}</s><ArrowRightIcon aria-hidden className="size-3.5 shrink-0" /><span className="text-ok">{to}{variant ? ` (${variant})` : ""}</span>
      </p>
      <section className="flex flex-col gap-1.5">
        <h3 className="m-0 text-sm font-medium">Ce qui change</h3>
        {changes.length === 0
          ? <p className="m-0 text-muted-foreground">Aucun rôle, persona ni workflow ne nomme ce modèle : il n’y a rien à remplacer.</p>
          : (
            <ul aria-label="Ce qui change" className="m-0 flex list-none flex-col gap-1.5 p-0">
              {changes.map((change) => (
                <li key={change.label} className="flex flex-col rounded-md bg-muted/50 px-2.5 py-1.5 [overflow-wrap:anywhere]">
                  <span className="font-medium">{change.label}</span>
                  {change.note && <span className="text-meta text-muted-foreground">{change.note}</span>}
                </li>
              ))}
            </ul>
          )}
      </section>
      <section className="flex flex-col gap-1.5">
        <h3 className="m-0 text-sm font-medium">Ce qui ne change pas</h3>
        <ul aria-label="Ce qui ne change pas" className="m-0 flex list-none flex-col gap-1 p-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
          {data.not_changed.map((entry) => <li key={entry.workflow}><span className="font-medium text-foreground">Workflow {entry.workflow}</span> : {exclusionText(entry)}</li>)}
          <li>Les conversations déjà ouvertes ({data.conversations}) et les exécutions en cours gardent leur modèle.</li>
        </ul>
      </section>
    </div>
  )
}

/** What the page remembers of a replacement, so its undo, its cards and what it left alone outlive the toast. */
export type Receipt =
  | { kind: "applied"; from: string; to: string; done: ReplacementDone; undoable: boolean }
  | { kind: "undone"; from: string; failed: string[] }

/** The standing result of the last replacement (or of its undo): cards to decide, workflows left alone, and the undo. */
export function ReceiptBanner({ receipt, busy, onUndo, onClose }: { receipt: Receipt; busy: boolean; onUndo: () => void; onClose: () => void }) {
  const cards = (
    <a href={CARDS_HREF} className="inline-flex items-center text-info underline-offset-4 hover:underline pointer-coarse:min-h-11">Voir les cartes</a>
  )
  if (receipt.kind === "undone") {
    const count = receipt.failed.length
    return (
      <Banner tone="warn" role="status" data-section="replacement-result"
        title={`Annulation terminée : ${count === 1 ? "1 carte n’a pas pu être retirée" : `${count} cartes n’ont pas pu être retirées`}.`}
        actions={<>{cards}<Button size="sm" variant="ghost" onClick={onClose}>Fermer</Button></>}>
        {count === 1 ? "Elle" : "Elles"} reste{count === 1 ? "" : "nt"} à décider : refusez-{count === 1 ? "la" : "les"} depuis Aujourd’hui (<span className="font-mono">{receipt.failed.join(", ")}</span>).
      </Banner>
    )
  }
  const { done } = receipt
  const used = usagesOf(done.changed)
  return (
    <Banner tone="ok" role="status" data-section="replacement-result"
      title={`Remplacement appliqué : ${plural(used, "usage")} de ${receipt.from} passent à ${receipt.to}.`}
      actions={<>
        {done.card_ids.length > 0 && cards}
        {receipt.undoable && <Button size="sm" variant="outline" disabled={busy} onClick={onUndo}>Annuler le remplacement</Button>}
        <Button size="sm" variant="ghost" onClick={onClose}>Fermer</Button>
      </>}>
      {done.card_ids.length > 0 && `${plural(done.card_ids.length, "carte d’approbation", "cartes d’approbation")} à décider : un workflow ne change de modèle que lorsque vous approuvez sa carte. `}
      {receipt.undoable ? "L’annulation reste possible dix minutes." : "Délai d’annulation écoulé."}
      {done.not_changed.length > 0 && (
        <ul aria-label="Workflows laissés tels quels" className="m-0 mt-1.5 flex list-none flex-col gap-0.5 p-0">
          {done.not_changed.map((entry) => <li key={entry.workflow}><span className="font-medium text-foreground">Workflow {entry.workflow}</span> : {exclusionText(entry)}</li>)}
        </ul>
      )}
    </Banner>
  )
}
