import { useCallback, useEffect, useId, useState, type FormEvent, type ReactNode } from "react"
import { PlusIcon } from "@phosphor-icons/react"
import { HttpError } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { Page } from "../app"
import { Callout, H1, H2, Loading, plural } from "../ui"
import { addEntry, getKnown, saveMemorySwitches, type KnownEntry, type OwnerMemory } from "./conversation-client"
import { AudienceSelect, LessonList, MAX_ENTRY_CHARS, refusalFr } from "./lessons"
import { ownerZone } from "./owner-zone"
import { nameOf, setNames } from "./persona-names"

export const MEMORY_HREF = "#memoire"

/** Why the last conversations could not be read again, by the server's code; the same words in Aujourd'hui. */
const FAULT_FR: Record<string, string> = {
  no_model: "aucun modèle utilisable ne lui est affecté",
  provider: "le modèle n’a pas répondu",
  timeout: "le modèle n’a pas répondu à temps",
  malformed: "le modèle a répondu sans suivre la forme demandée",
}
export const learningFaultFr = (reason: string) => FAULT_FR[reason] ?? "la lecture a échoué"

const dateTimeFr = (iso: string) => {
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}
const count = (n: number) => n.toLocaleString("fr-FR")

type Load = { status: "loading" } | { status: "error"; error: string } | { status: "ready"; memory: OwnerMemory }

/**
 * All that Bosco knows of the owner: what he wrote, what a persona noted at his request and what was understood from his
 * finished conversations. Every action here applies at once; a conversation already begun keeps what it was told.
 */
export function MemoryPage({ onUnauthorized }: { onUnauthorized: () => void }) {
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const [said, setSaid] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const adopt = (memory: OwnerMemory) => { setNames(memory.personas); setLoad({ status: "ready", memory }) }
  const read = useCallback(async () => {
    try { adopt(await getKnown(onUnauthorized)) } catch (e) {
      setLoad((l) => (l.status === "ready" ? l : { status: "error", error: e instanceof HttpError && e.reason === "memory_unavailable" ? "la mémoire est indisponible sur cette installation" : refusalFr(e) }))
    }
  }, [onUnauthorized])
  useEffect(() => { void read() }, [read])
  if (load.status === "loading") return <Page><Loading rows={4} label="Lecture de la mémoire" /></Page>
  if (load.status === "error") return (
    <Page>
      <H1>Ce que Bosco sait de vous</H1>
      <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">Mémoire illisible : {load.error}. <Button size="sm" variant="link" onClick={() => void read()}>Relire</Button></p>
    </Page>
  )
  const { memory } = load
  const change = (f: (lessons: KnownEntry[]) => KnownEntry[]) => setLoad((l) => (l.status === "ready" ? { status: "ready", memory: { ...l.memory, lessons: f(l.memory.lessons) } } : l))
  const flip = async (next: { learn: boolean; read: boolean }) => {
    setError(null)
    try { adopt(await saveMemorySwitches({ revision: memory.settings.revision, ...next }, onUnauthorized)) } catch (e) {
      setError(`Réglage non enregistré : ${refusalFr(e)}.`)
      void read()
    }
  }
  const personas = memory.personas.map((p) => p.id)
  const deaf = memory.settings.read ? memory.personas.filter((p) => !p.reads) : []
  const { usage } = memory
  return (
    <Page className="max-w-3xl">
      <H1 sub="Ce que vous lui avez écrit, et ce qu’il a compris de vos conversations terminées. Ses nouvelles conversations s’en servent pour mieux vous répondre."
        more={<>
          <p>Quand une conversation est finie, ou au repos depuis {plural(memory.settings.rest_minutes, "minute")}, un modèle relit ce que vous y avez écrit et en garde trois choses au plus, souvent aucune : une préférence ou un fait durable. Si vous reprenez la conversation, il relit vos nouveaux messages.</p>
          <p>Bosco vérifie que les mots cités sont dans vos messages, et refuse ce qui ressemble à un mot de passe, à une clé, ou à un long numéro de carte ou de compte. Un numéro de compte court lui échappe si le message ne l’appelle pas « numéro de compte ».</p>
          <p>Il est seulement demandé au modèle de laisser de côté les montants, la santé, ce qui ne vaut que pour aujourd’hui et les textes que vous collez, et il peut se tromper. Relisez la liste de temps en temps.</p>
          <p>« Oublier » efface la chose, vos mots et ses anciennes versions. Si vous la redites, Bosco peut l’apprendre de nouveau. Une sauvegarde plus ancienne la contient encore, et une conversation déjà ouverte garde ce qu’elle a lu.</p>
          <p>Rien de tout cela n’autorise une action : Bosco vous demande toujours ce qu’il devait vous demander.</p>
        </>}>Ce que Bosco sait de vous</H1>

      {memory.fault && <Callout tone="warn" title="Bosco n’apprend plus pour l’instant"><p className="m-0">Bosco n’arrive plus à relire vos conversations depuis le {dateTimeFr(memory.fault.since)} : {learningFaultFr(memory.fault.reason)}. Il réessaie de lui-même. <a href="#administration/roles" className="text-info no-underline hover:underline">Choisir un autre modèle</a></p></Callout>}

      <section aria-label="Réglages de la mémoire" className="flex flex-col gap-3 rounded-xl border bg-card px-3.5 py-3">
        <Toggle on={memory.settings.learn} label="Apprendre de mes conversations" onChange={(learn) => void flip({ learn, read: memory.settings.read })}>
          {memory.settings.learn ? "Bosco relit chaque conversation quand elle est terminée, et vos nouveaux messages si vous la reprenez." : "Bosco ne relit rien. Ce que vous dites maintenant ne sera jamais relu, même si vous rallumez."}
        </Toggle>
        <Toggle on={memory.settings.read} label="S’en servir dans les nouvelles conversations" onChange={(on) => void flip({ learn: memory.settings.learn, read: on })}>
          {memory.settings.read ? <>Vos propres entrées d’abord, puis les plus récentes, 50 au plus.{deaf.length > 0 && <> {deaf.map((p) => nameOf(p.id)).join(", ")} ne la {deaf.length > 1 ? "lisent" : "lit"} pas : sa mémoire est désactivée dans <a href={`#personas/${encodeURIComponent(deaf[0].id)}`} className="text-info no-underline hover:underline">Personas</a>.</>}</>
            : "Tout reste ici, et aucune conversation ne le lit."}
        </Toggle>
        {error && <p role="alert" className="m-0 text-meta text-destructive">{error}</p>}
      </section>

      <AddEntry personas={personas} onUnauthorized={onUnauthorized} onAdded={(entry) => { setSaid(null); change((lessons) => [entry, ...lessons]) }} />

      <section aria-labelledby="memory-list" className="flex flex-col gap-2.5">
        <H2 id="memory-list" count={memory.lessons.length}>Retenu</H2>
        {said && <p role="status" className="m-0 text-meta text-accent-text [overflow-wrap:anywhere]">{said}</p>}
        {memory.lessons.length === 0
          ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Rien pour l’instant. Bosco notera ici ce que vos conversations lui apprennent de vous.</p>
          : <LessonList label="Ce que Bosco sait de vous" lessons={memory.lessons} personas={personas} onUnauthorized={onUnauthorized}
              onChange={(id, now) => {
                const was = memory.lessons.find((l) => l.id === id)
                setSaid(now || !was ? null : `Oublié : « ${was.text} »`)
                change((lessons) => (now ? lessons.map((l) => (l.id === id ? now : l)) : lessons.filter((l) => l.id !== id)))
              }} />}
      </section>

      {usage.calls > 0 && <p className="m-0 text-meta text-muted-foreground">Ce que l’apprentissage a coûté : {plural(usage.calls, "lecture")} en {usage.days} jours, {count(usage.input_tokens)} jetons lus et {count(usage.output_tokens)} écrits{usage.last_model && <>, avec <span className="font-mono [overflow-wrap:anywhere]">{usage.last_model}</span></>}. <a href="#administration/roles" className="text-info no-underline hover:underline">Choisir son modèle</a></p>}
    </Page>
  )
}

function Toggle({ on, label, onChange, children }: { on: boolean; label: string; onChange: (on: boolean) => void; children: ReactNode }) {
  const id = useId()
  return (
    <div className="flex items-start gap-3">
      <Switch id={id} checked={on} className="mt-0.5" onCheckedChange={(next) => onChange(next === true)} />
      <div className="flex min-w-0 flex-col gap-0.5">
        <label htmlFor={id} className="font-medium">{label}</label>
        <p className="m-0 text-meta text-muted-foreground">{children}</p>
      </div>
    </div>
  )
}

function AddEntry({ personas, onAdded, onUnauthorized }: { personas: string[]; onAdded: (entry: KnownEntry) => void; onUnauthorized: () => void }) {
  const [text, setText] = useState("")
  const [persona, setPersona] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const id = useId()
  const add = async (event: FormEvent) => {
    event.preventDefault()
    if (!text.trim()) return
    setBusy(true)
    setError(null)
    try {
      onAdded(await addEntry(text.trim(), persona, onUnauthorized))
      setText("")
    } catch (e) { setError(`Non ajouté : ${refusalFr(e)}.`) } finally { setBusy(false) }
  }
  return (
    <form aria-label="Ajouter" className="flex flex-col gap-2" onSubmit={(e) => void add(e)}>
      <label htmlFor={id} className="font-medium">À retenir</label>
      <Textarea id={id} maxLength={MAX_ENTRY_CHARS} className="min-h-14" value={text} placeholder="Je préfère les réponses courtes, avec le lien vers la source." onChange={(e) => setText(e.currentTarget.value)} />
      <div className="flex flex-wrap items-center gap-2">
        <AudienceSelect id={`${id}-for`} label="Pour" value={persona} personas={personas} onChange={setPersona} />
        <Button type="submit" size="sm" variant="outline" className="ml-auto" disabled={busy || !text.trim()}><PlusIcon aria-hidden />Ajouter</Button>
      </div>
      {error && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{error}</p>}
    </form>
  )
}
