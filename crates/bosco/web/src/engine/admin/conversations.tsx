import { useCallback, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading } from "../../ui"
import { EngineError, coded } from "../api"
import { getConversationSettings, writeConversationSettings, type ConversationSettingsState } from "../admin-api"
import { FieldError, Group, SELECT, useSetting } from "./parts"
import { describe } from "./shared"

/** `""` is a setting left at its default. */
type Draft = { review: string; compaction_writer: string; chunk_tokens: string }

const draftOf = (state: ConversationSettingsState): Draft => ({
  review: state.set.includes("review") ? state.review : "",
  compaction_writer: state.set.includes("compaction_writer") ? state.compaction_writer : "",
  chunk_tokens: state.set.includes("chunk_tokens") ? String(state.chunk_tokens) : "",
})

const REVIEW: Record<string, string> = {
  on: "Active : peut autoriser à votre place",
  shadow: "Essai : note son avis, vous répondez",
  off: "Désactivée : vous répondez seul",
}
const WRITER: Record<string, string> = {
  metacognition: "Le modèle de métacognition",
  session: "Le modèle de la conversation",
}
/** What a change of the review gives or takes away, said beside its confirmation. */
const REVIEW_CONSEQUENCE: Record<string, string> = {
  on: "Un second modèle pourra autoriser une fois une action ordinaire à votre place, pendant que la demande vous attend.",
  off: "Vous perdez le second avis : plus aucun modèle ne juge les demandes d’autorisation ni ne consigne son avis. Chaque demande attend votre réponse.",
}

/**
 * Conversations: the settings of `config.json` a conversation reads when it starts. A setting left
 * at its default is removed from the file. Turning the review on or off asks for a confirmation.
 */
export function ConversationSettings({ onDirty }: { onDirty: (dirty: boolean) => void }) {
  const [confirmed, setConfirmed] = useState(false)
  const [note, setNote] = useState<{ bad: boolean; text: string } | null>(null)
  const [errors, setErrors] = useState<Record<string, string>>({})
  const adopted = useCallback((next: ConversationSettingsState) => {
    setConfirmed(false)
    setErrors(Object.fromEntries(next.problems.map((problem) => [problem.path.slice(1), problem.message])))
  }, [])
  const { state, draft, setDraft, show, read, readError, conflict: moved, setConflict, busy, dirty, write } = useSetting(getConversationSettings, draftOf, onDirty, adopted)
  const reload = () => { setNote(null); void read() }
  const said = note ?? (readError === null ? null : { bad: true, text: `Lecture impossible : ${readError}` })

  if (!state || !draft) {
    return (
      <Group title="Conversations" data-section="admin-conversations">
        <div className="flex flex-col gap-2 px-4 py-3">
          {said ? <><p role="alert" className="m-0 text-destructive">{said.text}</p>
            <div><Button size="sm" variant="outline" onClick={reload}>Réessayer</Button></div></> : <Loading rows={2} label="Conversations" />}
        </div>
      </Group>
    )
  }

  const review = draft.review || state.defaults.review
  const needsConfirm = review !== state.review && review !== "shadow"
  // A value under the floor is only kept when the file already holds it.
  const chunk = draft.chunk_tokens.trim() ? Number(draft.chunk_tokens) : null
  const heldChunk = draftOf(state).chunk_tokens
  const tooSmall = chunk !== null && chunk < state.chunk_tokens_min && draft.chunk_tokens !== heldChunk
  const update = (patch: Partial<Draft>) => {
    setErrors({})
    setNote(null)
    setConfirmed(false)
    setDraft({ ...draft, ...patch })
  }
  const save = () => {
    setNote(null)
    return write(async () => {
      show(await writeConversationSettings({
        revision: state.revision,
        review: draft.review || null,
        compaction_writer: draft.compaction_writer || null,
        chunk_tokens: chunk,
        confirm_review: needsConfirm && confirmed,
      }))
      setNote({ bad: false, text: "Enregistré. S’applique aux conversations ouvertes ou reprises à partir de maintenant." })
    }, (error, changed) => {
      if (error instanceof EngineError && error.unknown) {
        setConflict(true)
        setNote({ bad: true, text: "Issue inconnue : la réponse s’est perdue, l’enregistrement a peut-être eu lieu. Rechargez pour voir la valeur en place." })
      } else if (changed) {
        setNote({ bad: true, text: "Rien n’a été enregistré : la configuration a changé depuis votre lecture." })
      } else {
        if (error instanceof EngineError) setErrors(Object.fromEntries(error.fields.map((f) => [f.path.slice(1), coded(f)])))
        setNote({ bad: true, text: `Rien n’a été enregistré : ${describe(error)}` })
      }
    })
  }

  const problem = (key: keyof Draft) => errors[key] && <FieldError id={`conversation-${key}-error`}>{errors[key]}</FieldError>
  const help = (text: string) => <p className="m-0 text-meta text-muted-foreground">{text}</p>
  const select = (key: "review" | "compaction_writer", words: Record<string, string>) => (
    <select id={`conversation-${key}`} className={SELECT} value={draft[key]} onChange={(event) => update({ [key]: event.target.value })}>
      <option value="">Par défaut ({words[state.defaults[key]] ?? state.defaults[key]})</option>
      {Object.entries(words).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
    </select>
  )

  return (
    <Group title="Conversations" help="Appliqué aux conversations ouvertes ou reprises après l’enregistrement, sans redémarrage." data-section="admin-conversations">
      <Field className="px-4 py-3">
        <FieldLabel htmlFor="conversation-review">Relecture des autorisations</FieldLabel>
        {select("review", REVIEW)}
        {help("Ce que fait le second modèle quand une action demande votre accord.")}
        {problem("review")}
        {needsConfirm && (
          <div data-confirm-review className="flex flex-col gap-1 rounded-lg border border-warn/50 bg-warn/6 p-3">
            <p className="m-0 text-sm">{REVIEW_CONSEQUENCE[review]}</p>
            <label className="flex items-center gap-2 text-sm pointer-coarse:min-h-11">
              <input type="checkbox" checked={confirmed} onChange={(event) => setConfirmed(event.target.checked)} />
              Je confirme ce changement.
            </label>
          </div>
        )}
      </Field>
      <Field className="px-4 py-3">
        <FieldLabel htmlFor="conversation-compaction_writer">Rédaction des résumés</FieldLabel>
        {select("compaction_writer", WRITER)}
        {help("Qui résume une conversation devenue trop longue. Si le modèle de métacognition ne répond pas, celui de la conversation prend le relais.")}
        {problem("compaction_writer")}
      </Field>
      <Field className="px-4 py-3">
        <FieldLabel htmlFor="conversation-chunk_tokens">Taille des morceaux à résumer (tokens)</FieldLabel>
        <Input id="conversation-chunk_tokens" type="number" min={state.chunk_tokens_min} aria-invalid={tooSmall || undefined} value={draft.chunk_tokens} placeholder={String(state.defaults.chunk_tokens)}
          onChange={(event: { target: { value: string } }) => update({ chunk_tokens: event.target.value })} />
        {help(`Taille maximale de chaque morceau d’une longue conversation donné au résumé ; plus petit, plus d’appels au modèle. Au moins ${state.chunk_tokens_min}, pour contenir un résultat d’outil entier. Vide : valeur par défaut, ${state.defaults.chunk_tokens}.`)}
        {tooSmall && <FieldError id="conversation-chunk_tokens-floor">Au moins {state.chunk_tokens_min}.</FieldError>}
        {state.chunk_tokens < state.chunk_tokens_min && (
          <p data-chunk-warning className="m-0 text-meta text-warn">
            Le fichier indique {state.chunk_tokens}, sous le minimum : les longues conversations peuvent ne plus pouvoir être résumées.
          </p>
        )}
        {problem("chunk_tokens")}
        {draft.chunk_tokens && <div><Button size="sm" variant="outline" onClick={() => update({ chunk_tokens: "" })}>Revenir à {state.defaults.chunk_tokens}</Button></div>}
      </Field>
      <div className="flex flex-col gap-2 px-4 py-3">
        {!state.metacognition_assigned && (
          <p className="m-0 text-meta">
            Aucun modèle de métacognition n’est choisi : la relecture n’a pas lieu et les résumés sont rédigés par le modèle de la conversation.{" "}
            <a className="text-info" href="#administration/roles">Choisir dans Rôles</a>
          </p>
        )}
        {said && <p role={said.bad ? "alert" : "status"} className={said.bad ? "m-0 text-destructive" : "m-0"}>{said.text}</p>}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" disabled={!dirty || busy || tooSmall || (needsConfirm && !confirmed)} onClick={() => void save()}>Enregistrer les conversations</Button>
          {moved && <Button size="sm" variant="outline" onClick={reload}>Recharger (abandonne la saisie)</Button>}
        </div>
      </div>
    </Group>
  )
}
