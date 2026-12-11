import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon, CheckIcon, CloudSlashIcon, LinkSimpleIcon, PlugsIcon, SignOutIcon, KanbanIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { ITEMS, Page, useScreen, type ScreenId } from "../app"
import { Callout, H1, H2, Loading, Observed, Pill, plural } from "../ui"
import { EngineError, INVOICE_KIND, activatable, answerCard, closed, finishTask, finishable, getCard, listPendingCards, listTasks, logout, shown, type CardChoice, type EngineCard, type EngineTask } from "./api"
import { EngineWorkflows } from "./workflows"
import { EngineConversation } from "./conversation"

/** How often the page reads the engine again while it is open: the change stream is not served yet. */
export const POLL_MS = 30_000

type Data = { tasks: EngineTask[]; cards: EngineCard[]; at: Date }
type Load = { status: "loading" } | { status: "ready"; data: Data; error: string | null } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** The page on the engine host, for a paired browser: Today, Tasks and Workflows from engine data, the rest not wired yet. */
export function EngineApp({ onSignedOut }: { onSignedOut: () => void }) {
  const screen = useScreen()
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const [busy, setBusy] = useState(false)
  const main = useRef<HTMLElement>(null)
  const refresh = useCallback(async () => {
    setBusy(true)
    try {
      const [tasks, cards] = await Promise.all([listTasks(), listPendingCards()])
      setLoad({ status: "ready", data: { tasks, cards, at: new Date() }, error: null })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      // Keep what was read before, and say the last read failed.
      setLoad((l) => (l.status === "ready" ? { ...l, error: describe(e) } : { status: "error", error: describe(e) }))
    } finally { setBusy(false) }
  }, [onSignedOut])
  // Read again on every screen change too: a task the Coordinator just created shows when Tasks opens.
  useEffect(() => {
    void refresh()
    const timer = setInterval(() => void refresh(), POLL_MS)
    return () => clearInterval(timer)
  }, [refresh, screen])
  const label = ITEMS.find((i) => i.id === screen)!.label
  useEffect(() => { document.title = `${label} — Assistant WithNav` }, [label])
  const signOut = async () => {
    try { await logout() } catch { /* the cookie may already be gone; the probe decides */ }
    onSignedOut()
  }
  const open = load.status === "ready" ? load.data.tasks.filter((t) => !closed(t)).length : 0
  return (
    <div className="relative flex h-dvh overflow-hidden bg-background text-foreground">
      <nav aria-label="Écrans" className="flex w-56 shrink-0 flex-col gap-3 overflow-auto border-r bg-sidebar p-2.5 max-[760px]:hidden">
        <div className="px-2 pt-1"><Brand /></div>
        <NavList screen={screen} open={open} />
        <div className="mt-auto flex flex-col gap-1 border-t pt-2 text-meta text-muted-foreground">
          <Button variant="ghost" size="sm" className="w-full justify-start" onClick={() => void refresh()} disabled={busy}>
            <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} />{busy ? "Actualisation…" : "Actualiser"}
          </Button>
          <Button variant="ghost" size="sm" className="w-full justify-start" onClick={() => void signOut()}><SignOutIcon aria-hidden />Déconnecter ce navigateur</Button>
          {load.status === "ready" && load.error && <p role="status" className="m-0 px-2 text-destructive [overflow-wrap:anywhere]">Dernière lecture échouée : {load.error}. L’écran montre l’état lu avant.</p>}
        </div>
      </nav>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {/* Below 760 px the sidebar is hidden: its refresh and sign-out live here instead. */}
        <header aria-label="En-tête de l’écran étroit" className="hidden h-12 shrink-0 items-center gap-1 border-b bg-sidebar px-3 pt-[env(safe-area-inset-top)] max-[760px]:flex">
          <Brand />
          <span className="ml-auto" />
          <Button variant="ghost" size="sm" onClick={() => void refresh()} disabled={busy} aria-label="Actualiser">
            <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} />
          </Button>
          <Button variant="ghost" size="sm" onClick={() => void signOut()} aria-label="Déconnecter ce navigateur"><SignOutIcon aria-hidden /></Button>
        </header>
        <aside aria-label="Mode" className="shrink-0 border-b bg-tint/60 px-4 py-1.5 text-meta max-[760px]:px-3">
          <p className="m-0 leading-snug"><PlugsIcon aria-hidden className="mr-1.5 inline size-4 -translate-y-px text-accent-text" /><strong className="text-accent-text">Moteur.</strong> Tâches, cartes et workflows viennent de engine.db. Depuis cette page, vous pouvez terminer une tâche et répondre à une carte de nouveau workflow (Activer ou Refuser) ; les workflows ne se modifient pas ici, mais dans un foyer de démonstration une facture d’exemple (synthétique) envoyée depuis Workflows fait tourner ceux qui l’attendent. Les conversations avec les personas sont actives : choisissez le persona à côté de Nouvelle conversation ; il répond, et ses demandes d’autorisation se règlent ici.</p>
        </aside>
        <main id="contenu" ref={main} tabIndex={-1} aria-label={label} className="@container relative flex min-h-0 flex-1 flex-col overflow-auto outline-none">
          <Screen screen={screen} load={load} retry={() => void refresh()} onSignedOut={onSignedOut} />
        </main>
        <nav aria-label="Onglets" className="hidden shrink-0 border-t bg-sidebar pb-[env(safe-area-inset-bottom)] max-[760px]:block">
          <NavList screen={screen} open={open} tabs />
        </nav>
      </div>
    </div>
  )
}

function Brand() {
  return <span className="flex items-center gap-2"><span className="size-2.5 rounded-full bg-nav" aria-hidden /><span className="font-heading font-semibold">Assistant</span></span>
}

function NavList({ screen, open, tabs }: { screen: ScreenId; open: number; tabs?: boolean }) {
  return (
    <ul className={cn("m-0 list-none p-0", tabs ? "flex" : "flex flex-col gap-0.5")}>
      {ITEMS.map((it) => {
        const on = screen === it.id
        const badge = it.id === "taches" ? open : 0
        return (
          <li key={it.id} className={cn(tabs && "flex-1")}>
            <a href={`#${it.id}`} aria-current={on ? "page" : undefined}
              className={cn(tabs
                ? cn("flex min-h-14 flex-col items-center justify-center gap-0.5 px-0.5 text-center text-meta leading-tight no-underline", on ? "font-medium text-accent-text" : "text-muted-foreground")
                : cn("flex min-h-9 items-center gap-2.5 rounded-md px-2 text-muted-foreground no-underline hover:bg-muted hover:text-foreground", on && "bg-tint font-medium text-accent-text hover:bg-tint hover:text-accent-text"))}>
              <it.icon aria-hidden weight={on ? "fill" : "regular"} className={tabs ? "size-5" : "size-4 shrink-0"} />
              <span className={cn(!tabs && "flex-1")}>{tabs ? it.tab : it.label}</span>
              {!tabs && badge > 0 && <span className="num rounded-full bg-tint px-1.5 text-meta text-accent-text"><span aria-hidden>{badge}</span><span className="sr-only">, {badge} ouverte{badge > 1 ? "s" : ""}</span></span>}
            </a>
          </li>
        )
      })}
    </ul>
  )
}

function Screen({ screen, load, retry, onSignedOut }: { screen: ScreenId; load: Load; retry: () => void; onSignedOut: () => void }) {
  if (screen === "conversation") return <EngineConversation onSignedOut={onSignedOut} />
  if (screen === "mails") return <NotWired screen={screen} />
  if (screen === "workflows") return <EngineWorkflows onSignedOut={onSignedOut} />
  if (load.status === "loading") return <Page><Loading rows={4} label="Lecture du moteur" /></Page>
  if (load.status === "error") return (
    <Page>
      <div role="alert" className="flex flex-col items-start gap-3 rounded-xl border border-destructive/50 bg-destructive/6 p-5">
        <CloudSlashIcon aria-hidden className="size-6 text-destructive" />
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Moteur illisible</h1>
        <p className="m-0 [overflow-wrap:anywhere]">{load.error}</p>
        <p className="m-0 text-muted-foreground">Rien n’est affiché tant que le moteur n’a pas été lu : cette page ne montre jamais de données inventées.</p>
        <Button onClick={retry}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
      </div>
    </Page>
  )
  return screen === "taches" ? <EngineTasks data={load.data} reread={retry} onSignedOut={onSignedOut} /> : <EngineToday data={load.data} reread={retry} onSignedOut={onSignedOut} />
}

const NOT_WIRED: Record<"mails", string> = {
  mails: "La lecture des mails",
}

/** An honest empty state: this screen has no engine data yet, so it shows none. */
function NotWired({ screen }: { screen: "mails" }) {
  return (
    <Page>
      <H1>{ITEMS.find((i) => i.id === screen)!.label}</H1>
      <Callout title="Pas encore branché sur le moteur">
        <p className="m-0">{NOT_WIRED[screen]} n’est pas encore servie par le moteur. Cet écran reste vide plutôt que d’afficher des données d’exemple.</p>
      </Callout>
    </Page>
  )
}

const STATE_FR: Record<string, string> = {
  todo: "À faire", running: "En cours", waiting: "En attente", blocked: "Bloquée", done: "Terminée", failure: "Échouée", cancelled: "Annulée",
}
const stateFr = (s: string) => STATE_FR[s] ?? s

const dateFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })
}

function assigneeFr(t: EngineTask) {
  if (t.assignee.kind === "owner") return "vous"
  if (t.assignee.kind === "unassigned") return "personne"
  return t.assignee.id ?? t.assignee.kind
}

/** Who created a task: you, a persona by its id, a workflow through its persona, or the engine itself. */
function creatorFr(t: EngineTask) {
  if (t.creator.kind === "owner") return "vous"
  if (t.creator.kind === "persona") return t.creator.id ?? "un persona"
  if (t.creator.kind === "workflow") return t.creator.id ? `un workflow (${t.creator.id})` : "un workflow"
  return "le moteur"
}

/** A title from outside data is quoted as an observation, never shown as an instruction. */
function Title({ task }: { task: EngineTask }) {
  if (task.provenance === "external") return <Observed label="Titre lu dans une source externe" compact>{task.title}</Observed>
  return <h3 className="m-0 font-medium [overflow-wrap:anywhere]">{task.title}</h3>
}

function EngineTaskCard({ task, onFinish }: { task: EngineTask; onFinish?: (task: EngineTask) => void }) {
  const due = dateFr(task.due_at)
  return (
    <article aria-label={task.title} className="flex flex-col gap-1.5 rounded-xl border bg-card p-3">
      <div className="flex flex-wrap items-center gap-1.5">
        <Pill tone={closed(task) ? "muted" : "accent"}>{stateFr(task.state)}</Pill>
        {task.category && <Pill>{task.category}</Pill>}
        {task.source_label && <Pill tone="warn">{task.source_label}</Pill>}
      </div>
      <Title task={task} />
      {task.description && <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">{task.description}</p>}
      <p className="m-0 text-meta text-muted-foreground">Pour {assigneeFr(task)} · créée par {creatorFr(task)}{due && <> · échéance {due}</>}</p>
      {onFinish && finishable(task) && (
        <Button variant="outline" size="sm" className="self-start" aria-label={`Terminer « ${task.title} »`} onClick={() => onFinish(task)}>
          <CheckIcon aria-hidden />Terminer
        </Button>
      )}
    </article>
  )
}

/** What a refused answer means to the owner, by the problem's code. */
const ANSWER_REFUSED: Record<string, string> = {
  card_changed: "la carte a changé depuis la dernière lecture : relisez-la avant de répondre",
  card_withdrawn: "une proposition plus récente l’a remplacée",
  card_not_pending: "elle a déjà reçu une réponse ou son échéance est passée",
  stale_base: "le workflow a changé depuis la proposition ; la carte est retirée et rien n’a été activé",
  change_invalid: "la version proposée n’est plus valide ; la carte est retirée et rien n’a été activé",
}

const CARD_STATE_FR: Record<string, string> = { pending: "en attente", approved: "approuvée", refused: "refusée", expired: "expirée", withdrawn: "retirée" }
const SURFACE_FR: Record<string, string> = { web: "depuis le web", telegram: "depuis Telegram" }
const WITHDRAWAL_FR: Record<string, string> = {
  replaced: "remplacée par une proposition plus récente", stale_base: "le workflow a changé depuis la proposition",
  invalidated: "la version proposée n’est plus valide", run_cancelled: "son exécution a été annulée",
}

/** A card's actual state in words: who answered and how, or why it was withdrawn. */
function cardStateFr(c: EngineCard) {
  const state = CARD_STATE_FR[c.state] ?? c.state
  const details = [c.answer, c.surface && (SURFACE_FR[c.surface] ?? c.surface), c.withdrawal && (WITHDRAWAL_FR[c.withdrawal] ?? c.withdrawal)].filter(Boolean)
  return details.length > 0 ? `${state} (${details.join(", ")})` : state
}

/** The proposed definition, every line an addition: a new workflow has no previous version to compare with. */
function Additions({ text }: { text: string }) {
  return (
    <pre aria-label="Définition proposée (ajouts)" className="m-0 max-h-80 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug">
      {text.split("\n").map((line, i) => <span key={i} className="block text-ok [overflow-wrap:anywhere] whitespace-pre-wrap">+ {line}</span>)}
    </pre>
  )
}

function rightsFr(c: NonNullable<EngineCard["change"]>) {
  if (!c.rights_delta) return "inconnus"
  const { added, removed } = c.rights_delta
  if (added.length === 0 && removed.length === 0) return "aucun"
  return [added.length > 0 && `ajoute ${added.join(", ")}`, removed.length > 0 && `retire ${removed.join(", ")}`].filter(Boolean).join(" ; ")
}

function CardView({ card, onAnswer }: { card: EngineCard; onAnswer: (card: EngineCard, choice: CardChoice) => Promise<void> }) {
  const late = new Date(card.expires_at).getTime() < Date.now()
  const [sending, setSending] = useState(false)
  const change = card.change
  const answer = async (choice: CardChoice) => {
    setSending(true)
    try { await onAnswer(card, choice) } finally { setSending(false) }
  }
  return (
    <article aria-label="Carte à décider" className="flex flex-col gap-2 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone="accent">{card.subject.kind === "change" ? "Changement à approuver" : "Étape à confirmer"}</Pill>
        {change && <Pill>nouveau workflow {change.target_id} · version {change.version}</Pill>}
        {card.urgent && <Pill tone="bad">Urgent</Pill>}
      </div>
      {change ? (
        <>
          <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{change.sentence}</p>
          <Additions text={change.definition} />
          <p className="m-0">Droits demandés : {rightsFr(change)}</p>
          <p className="m-0 text-meta text-muted-foreground">Autres workflows affectés : {change.affected_readers.length === 0 ? "aucun" : change.affected_readers.join(", ")}</p>
          <p className="m-0 text-meta text-muted-foreground">Empreinte de la version : <code className="font-mono">{card.binding.slice(0, 8)}</code></p>
        </>
      ) : <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{shown(card)}</p>}
      <p className="m-0 text-meta text-muted-foreground">{late ? `Échéance passée (${dateFr(card.expires_at)}) : sans réponse, la carte compte comme refusée.` : `Réponse attendue avant ${dateFr(card.expires_at)}.`}</p>
      {activatable(card) ? (
        <div className="flex flex-wrap gap-2">
          <Button size="sm" disabled={sending} aria-label={`Activer ${change!.target_id} version ${change!.version}`} onClick={() => void answer("approve")}><CheckIcon aria-hidden />Activer</Button>
          <Button size="sm" variant="outline" disabled={sending} aria-label={`Refuser ${change!.target_id} version ${change!.version}`} onClick={() => void answer("refuse")}>Refuser</Button>
        </div>
      ) : <p className="m-0 text-meta text-muted-foreground">Cette carte ne se règle pas encore depuis cette page.</p>}
    </article>
  )
}

function EngineToday({ data, reread, onSignedOut }: { data: Data; reread: () => void; onSignedOut: () => void }) {
  const pending = data.cards.filter((c) => c.state === "pending")
  const open = data.tasks.filter((t) => !closed(t))
  const needYou = pending.length + open.length
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const answer = async (card: EngineCard, choice: CardChoice) => {
    const name = card.change ? `« ${card.change.target_id} » version ${card.change.version}` : "la carte"
    try {
      const answered = await answerCard(card, choice)
      setNotice(answered.state === "approved" && card.change
        ? { text: card.change.definition.includes(`"${INVOICE_KIND.kind}@${INVOICE_KIND.version}"`)
          ? `${name} est activé : il tournera à chaque facture d’exemple envoyée depuis Workflows.`
          : `${name} est activé, aucune exécution automatique pour l’instant.`, bad: false }
        : answered.state === "refused" ? { text: `${name} est refusé : rien n’a été activé.`, bad: false }
          : { text: `${name} : ${cardStateFr(answered)}.`, bad: false })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      if (e instanceof EngineError && e.unknown) {
        // The answer may have been recorded: never call it refused. Read the card again by its id.
        let now: string
        try {
          const read = await getCard(card.id)
          now = read ? `relue : ${cardStateFr(read)}` : "la carte n’existe plus"
        } catch { now = "la carte n’a pas pu être relue ; actualisez pour voir son état" }
        const sent = e.status === null ? "réponse envoyée sans retour du serveur" : `réponse envoyée, retour illisible (HTTP ${e.status})`
        setNotice({ text: `Résultat inconnu pour ${name} : ${sent} ; ${now}.`, bad: true })
      } else {
        const why = e instanceof EngineError && e.code ? ANSWER_REFUSED[e.code] : undefined
        const now = e instanceof EngineError && e.card ? ` La carte est maintenant ${cardStateFr(e.card)}.` : ""
        setNotice({ text: `Réponse non prise en compte pour ${name} : ${why ?? describe(e)}.${now}`, bad: true })
      }
    }
    reread()
  }
  return (
    <Page wide>
      <H1 sub={`Lu dans le moteur à ${data.at.toLocaleTimeString("fr-FR")}.`}>
        {needYou === 0 ? "Rien ne vous attend." : `${plural(needYou, "chose")} ${needYou === 1 ? "vous attend" : "vous attendent"}.`}
      </H1>
      {notice && <p role="status" className={cn("m-0 [overflow-wrap:anywhere]", notice.bad ? "text-destructive" : "text-muted-foreground")}>{notice.text}</p>}
      <section aria-labelledby="e-cards" className="flex flex-col gap-3">
        <H2 id="e-cards" count={pending.length}>À décider</H2>
        {pending.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune carte en attente.</p>
          : pending.map((c) => <CardView key={c.id} card={c} onAnswer={answer} />)}
      </section>
      <section aria-labelledby="e-open" className="flex flex-col gap-3">
        <H2 id="e-open" count={open.length}>Tâches ouvertes</H2>
        {open.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune tâche ouverte.</p>
          : <ul className="m-0 flex list-none flex-col gap-2 p-0">{open.map((t) => <li key={t.id}><EngineTaskCard task={t} /></li>)}</ul>}
      </section>
    </Page>
  )
}

function EngineTasks({ data, reread, onSignedOut }: { data: Data; reread: () => void; onSignedOut: () => void }) {
  const open = data.tasks.filter((t) => !closed(t))
  const done = data.tasks.filter(closed)
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const finish = async (task: EngineTask) => {
    try {
      await finishTask(task)
      setNotice({ text: `« ${task.title} » est terminée.`, bad: false })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setNotice(e instanceof EngineError && e.code === "task_changed"
        ? { text: `« ${task.title} » a changé depuis la dernière lecture : le tableau a été relu, vérifiez-la avant de la terminer.`, bad: true }
        : { text: `« ${task.title} » n’a pas pu être terminée : ${describe(e)}.`, bad: true })
    }
    reread()
  }
  return (
    <Page wide>
      <H1 sub="Le tableau des tâches du moteur, de la plus récente à la plus ancienne. Terminer une tâche la ferme pour tout le monde.">Tâches</H1>
      {notice && <p role="status" className={cn("m-0 [overflow-wrap:anywhere]", notice.bad ? "text-destructive" : "text-muted-foreground")}>{notice.text}</p>}
      {data.tasks.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyMedia variant="icon"><KanbanIcon /></EmptyMedia>
            <EmptyTitle>Aucune tâche</EmptyTitle>
            <EmptyDescription>Le moteur n’a encore aucune tâche.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <div className="grid items-start gap-4 @3xl:grid-cols-2">
          <Column id="e-col-open" title="Ouvertes" tasks={open} onFinish={(t) => void finish(t)} />
          <Column id="e-col-done" title="Closes" tasks={done} />
        </div>
      )}
    </Page>
  )
}

function Column({ id, title, tasks, onFinish }: { id: string; title: string; tasks: EngineTask[]; onFinish?: (task: EngineTask) => void }) {
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-2 rounded-xl bg-muted/50 p-2">
      <h2 id={id} className="m-0 flex items-baseline gap-2 px-1.5 pt-1 font-heading font-semibold">{title}<span className="num text-meta font-normal text-muted-foreground">{tasks.length}</span></h2>
      {tasks.length === 0 ? <p className="m-0 rounded-lg border border-dashed px-3 py-4 text-center text-meta text-muted-foreground">Aucune.</p>
        : <ul className="m-0 flex list-none flex-col gap-2 p-0">{tasks.map((t) => <li key={t.id}><EngineTaskCard task={t} onFinish={onFinish} /></li>)}</ul>}
    </section>
  )
}

/** Unpaired: how to pair, never a way to obtain a code from the page itself. */
export function PairingPrompt({ problem }: { problem: string | null }) {
  const url = location.origin
  useEffect(() => { document.title = "Appairer — Assistant WithNav" }, [])
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background p-4 text-foreground">
      <Page className="max-w-xl">
        <H1 sub="Ce navigateur n’est pas encore appairé avec l’assistant.">Appairer ce navigateur</H1>
        {problem && <Callout tone="bad" title="Appairage refusé"><p className="m-0">{problem}</p></Callout>}
        <ol className="m-0 flex flex-col gap-2 pl-5">
          <li>Sur la machine de l’assistant, lancez :<Code>assistant pair --url {url}</Code></li>
          <li>Ouvrez le lien qu’elle affiche (<LinkSimpleIcon aria-hidden className="inline size-4" /> <code>{url}/#pair=…</code>) dans ce navigateur, dans les cinq minutes.</li>
        </ol>
        <p className="m-0 text-meta text-muted-foreground">Le code ne sert qu’une fois. Aucune page ne peut en créer : seule la ligne de commande de la machine le peut.</p>
      </Page>
    </div>
  )
}

function Code({ children }: { children: ReactNode }) {
  return <pre className="mt-1 mb-0 overflow-x-auto rounded-md bg-muted px-3 py-2 font-mono text-meta"><code>{children}</code></pre>
}
