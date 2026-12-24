import { useEffect, useMemo, useRef, useState } from "react"
import { CaretDownIcon, CaretLeftIcon, CaretRightIcon, CheckIcon, InfoIcon, MagnifyingGlassIcon, SpinnerGapIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Brand, Mark } from "../mark"
import { Callout, Loading, Pill, plural } from "../../ui"
import { EngineError } from "../api"
import { DEFAULT_PERSONA } from "../persona"
import { threadHref } from "../chat-route"
import {
  clearAdminKey, discoverModels, getAdmin, getPresets, storeAdminKey, testConnection, writeAssignments, writeCatalogue,
  type AdminAssignment, type AdminConnectionTest, type AdminDiscovery, type AdminPreset, type AdminState, type ProviderDraft,
} from "../admin-api"
import { ReadError } from "./parts"
import { BLANK, PROTOCOL, draftOfPreset } from "./providers"
import { GROUP_LIMIT, announcedLine } from "./discover"
import {
  CONTEXT_HELP, MIN_CONTEXT, aliasFor, assignmentsOf, catalogueOf, declareDiscovered, draftOf, explain, modelDraftOf, modelProblem, needsFirstRun, prefixOf, providerOf, reachable, testFailureFr, thousands, tokensTyped, withCapability,
} from "./shared"

/**
 * The first run: one connection, one chat model and the Coordinator, so the owner can talk before configuring anything
 * else. The steps only call what Administration already calls (catalogue save, key, connection test, model listing,
 * assignments save), in that order, and every one of them is saved as soon as it is done: leaving halfway keeps
 * it, and the flow reopens on the first step that is still missing. The decision layer is never a step.
 */

type Step = 1 | 2 | 3

const STEPS = ["Fournisseur", "Modèle", "Coordinateur"]
const TITLE: Record<Step, string> = { 1: "Connectez un fournisseur", 2: "Choisissez un modèle", 3: "Parlez au Coordinateur" }
const LEAD: Record<Step, string> = {
  1: "Choisissez un préréglage, collez la clé, testez. C’est tout ce qu’il faut pour commencer.",
  2: "Celui avec lequel le Coordinateur vous répondra. Un seul suffit.",
  3: "Il connaît Bosco : il vous aidera à ajouter le reste, à votre rythme.",
}

/** The connection the flow works with: the first one a conversation can reach, with a key or, for a keyless server, a model. */
const connectedProvider = (state: AdminState) =>
  state.providers.find((provider) => reachable(provider) && (provider.credential !== "missing" || provider.models > 0))

/** The first step the saved state does not satisfy yet. */
const firstMissing = (state: AdminState): Step => (!connectedProvider(state) ? 1 : needsFirstRun(state) ? 2 : 3)

export function FirstRun({ onSignedOut, onDone }: { onSignedOut: () => void; onDone: () => void }) {
  const [state, setState] = useState<AdminState | null>(null)
  const [failure, setFailure] = useState<string | null>(null)
  const [step, setStep] = useState<Step | null>(null)
  // The connection a test just passed, which may not show in the state yet (a keyless server has no credential).
  const [provider, setProvider] = useState<string | null>(null)
  // Whether the page opened on a home whose connection was already in place: only then may step one be skipped untested.
  const [opened, setOpened] = useState(false)
  const [attempt, setAttempt] = useState(0)
  const opening = useRef(false)

  useEffect(() => {
    let live = true
    setFailure(null)
    void getAdmin().then((read) => {
      if (!live) return
      setState(read)
      // Later reads (a retry) refresh the state but never move the owner off the step they are on.
      if (!opening.current) {
        opening.current = true
        setOpened(connectedProvider(read) !== undefined)
        setStep(firstMissing(read))
      }
    }, (error: unknown) => {
      if (!live) return
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else setFailure(explain(error).text)
    })
    return () => { live = false }
  }, [attempt, onSignedOut])

  const providerId = provider ?? (state ? connectedProvider(state)?.id : undefined) ?? null
  const ready = state !== null && step !== null

  return (
    <div data-screen="first-run" className="@container min-h-dvh min-w-0 bg-background text-foreground [overflow-wrap:anywhere]">
      <header className="flex min-h-13 flex-wrap items-center gap-x-2.5 gap-y-1 border-b bg-sidebar px-4.5 py-2">
        <Brand />
        <span className="text-meta text-muted-foreground">· premier lancement</span>
        <a href="#administration" className="ml-auto text-meta text-info hover:underline pointer-coarse:py-3">Ouvrir l’Administration</a>
      </header>
      <main className="mx-auto flex w-full max-w-180 min-w-0 flex-col gap-4.5 p-4 pb-16 @sm:px-6 @sm:pt-9">
        {failure !== null && <ReadError detail={failure} onRetry={() => setAttempt((n) => n + 1)} />}
        {failure === null && !ready && <Loading rows={3} label="Lecture de la configuration" />}
        {failure === null && ready && (
          <>
            <div className="flex flex-col gap-1.5">
              <Mark size={48} className="mb-2" />
              <p className="m-0 text-meta font-medium tracking-wide text-muted-foreground uppercase">Premier lancement · 3 étapes, puis le Coordinateur prend le relais</p>
              <h1 className="m-0 font-heading text-title font-semibold tracking-tight @sm:text-3xl">{TITLE[step]}</h1>
              <p className="m-0 text-muted-foreground">{LEAD[step]}</p>
            </div>
            <ol aria-label="Étapes" className="m-0 flex list-none flex-wrap gap-2 p-0">
              {STEPS.map((label, index) => {
                const number = index + 1
                const at = number === step ? "cur" : number < step ? "done" : "todo"
                return (
                  <li key={label} data-step={at} aria-current={at === "cur" ? "step" : undefined}
                    className={cn("flex items-center gap-2 rounded-full border bg-card py-1 pr-3 pl-1 text-muted-foreground", at === "cur" && "border-primary font-medium text-foreground")}>
                    <span className={cn("grid size-5.5 place-items-center rounded-full bg-muted text-meta font-semibold", at === "cur" && "bg-primary text-primary-foreground", at === "done" && "bg-ok/20 text-ok")}>
                      {at === "done" ? <CheckIcon aria-hidden className="size-3.5" /> : number}
                    </span>
                    <span>{label}</span>
                  </li>
                )
              })}
            </ol>
            {step === 1 && (
              <ProviderStep state={state} onState={setState} connected={opened || provider !== null} onTested={setProvider} onSignedOut={onSignedOut} onNext={() => setStep(2)} />
            )}
            {step === 2 && providerId && (
              <ModelStep key={providerId} state={state} providerId={providerId} onState={setState} onSignedOut={onSignedOut} onBack={() => setStep(1)} onNext={() => setStep(3)} />
            )}
            {step === 2 && !providerId && <Callout tone="warn" title="Aucun fournisseur connecté"><p className="m-0">Revenez à l’étape précédente pour en connecter un.</p><Button size="sm" variant="outline" className="mt-2" onClick={() => setStep(1)}>Retour</Button></Callout>}
            {step === 3 && <CoordinatorStep state={state} onBack={() => setStep(2)} onDone={onDone} />}
          </>
        )}
      </main>
    </div>
  )
}

type Write = { state: AdminState; onState: (next: AdminState) => void; onSignedOut: () => void }

/** What a refused or failed call means for the page: a lost session leaves, a moved revision is read again, the rest is said. */
function useRefusal({ onState, onSignedOut }: Pick<Write, "onState" | "onSignedOut">) {
  const [problem, setProblem] = useState<string | null>(null)
  const fail = async (error: unknown) => {
    if (error instanceof EngineError && error.status === 401) {
      onSignedOut()
      return
    }
    if (error instanceof EngineError && (error.unknown || (error.status === 409 && error.code === "settings_changed"))) {
      // What is stored now is the only thing to trust: read it again before any retry.
      try { onState(await getAdmin()) } catch { /* the message below already says nothing was confirmed */ }
    }
    setProblem(explain(error).text)
  }
  return { problem, setProblem, fail }
}

function ProviderStep({ state, onState, onSignedOut, connected, onTested, onNext }: Write & { connected: boolean; onTested: (id: string) => void; onNext: () => void }) {
  const [presets, setPresets] = useState<{ status: "loading" | "ready" | "failed"; list: AdminPreset[] }>({ status: "loading", list: [] })
  const [picked, setPicked] = useState<AdminPreset | null>(null)
  const [draft, setDraft] = useState<ProviderDraft | null>(null)
  const [key, setKey] = useState("")
  const [consent, setConsent] = useState(false)
  const [consentAsked, setConsentAsked] = useState(false)
  const [running, setRunning] = useState(false)
  const [result, setResult] = useState<AdminConnectionTest | null>(null)
  // Whether the last test had a key to send.
  const [keySent, setKeySent] = useState(false)
  const { problem, setProblem, fail } = useRefusal({ onState, onSignedOut })

  useEffect(() => {
    let live = true
    void getPresets().then(
      (list) => { if (live) setPresets({ status: "ready", list }) },
      (error: unknown) => {
        if (!live) return
        if (error instanceof EngineError && error.status === 401) onSignedOut()
        else setPresets({ status: "failed", list: [] })
      },
    )
    return () => { live = false }
  }, [onSignedOut])

  // A saved connection that holds no key yet is the one an earlier visit left half-done: the preset reuses its id.
  const taken = useMemo(() => new Set(state.providers.filter((entry) => entry.credential !== "missing").map((entry) => entry.id)), [state.providers])
  const blank = (preset: AdminPreset | null) => preset === null || preset.id === "custom"
  const pick = (preset: AdminPreset | null) => {
    setPicked(preset)
    setDraft(preset ? draftOfPreset(preset, taken) : { ...BLANK })
    setKey("")
    setResult(null)
    setProblem(null)
    setConsentAsked(false)
    setConsent(false)
  }

  const id = draft?.id.trim() ?? ""
  const saved = state.providers.find((entry) => entry.id === id)
  const needsKey = draft !== null && Boolean(draft.api_key_env) && (!saved || saved.credential === "missing")
  const keyField = draft !== null && (Boolean(draft.api_key_env) || blank(picked))
  const local = picked !== null && !picked.api_key_env && picked.id !== "custom"
  const addressEditable = picked !== null && !picked.base_url
  const complete = draft !== null && id !== "" && draft.base_url.trim() !== "" && (!needsKey || key.trim() !== "")

  const edit = (patch: Partial<ProviderDraft>) => { setDraft((current) => current && { ...current, ...patch }); setResult(null) }

  /**
   * Takes back the connection this test had to save, so that a failed one leaves nothing in Fournisseurs. One that is no
   * longer as this form saved it, or that a model uses, was taken up elsewhere meanwhile: it stays, with its key.
   */
  const takeBack = async (added: AdminState, stored: boolean) => {
    const now = await getAdmin()
    const written = (state: AdminState) => JSON.stringify(state.providers.filter((entry) => entry.id === id).map((entry) => providerOf(draftOf(entry))))
    const hasKey = (state: AdminState) => state.providers.some((entry) => entry.id === id && entry.credential === "stored")
    const keyed = !stored && hasKey(now) && !hasKey(added)
    if (written(now) !== written(added) || keyed || now.models.some((model) => model.provider === id)) return onState(now)
    try {
      if (stored) await clearAdminKey(id, key)
    } catch (error) {
      if (error instanceof EngineError && error.code === "key_changed") return onState(now)
      throw error
    }
    try {
      onState(await writeCatalogue(now.revision, catalogueOf(now.providers.filter((entry) => entry.id !== id).map(draftOf), now.models.map(modelDraftOf)), false, false))
    } catch (error) {
      if (!(error instanceof EngineError && error.code === "settings_changed")) throw error
      // Edited elsewhere since it was read: the connection stays, and gets back the key just cleared.
      const left = (await getAdmin()).providers.find((entry) => entry.id === id)
      if (stored && left && left.credential !== "stored") await storeAdminKey(id, key)
      onState(await getAdmin())
    }
  }

  const run = async () => {
    if (!draft || !complete) return
    let added: AdminState | null = null
    let stored = false
    setRunning(true)
    setProblem(null)
    setResult(null)
    try {
      let current = state
      // The connection is saved first, so the key has somewhere to go; a connection already saved as it is, is not rewritten.
      const unchanged = saved !== undefined && JSON.stringify(providerOf(draftOf(saved))) === JSON.stringify(providerOf(draft))
      if (!unchanged) {
        const providers = saved ? state.providers.map((entry) => (entry.id === id ? draft : draftOf(entry))) : [...state.providers.map(draftOf), draft]
        current = await writeCatalogue(state.revision, catalogueOf(providers, state.models.map(modelDraftOf)), consent, false)
        if (!saved) added = current
        onState(current)
      }
      if (key.trim()) {
        await storeAdminKey(id, key)
        stored = true
        current = await getAdmin()
        onState(current)
      }
      const tested = await testConnection(id)
      setKeySent(current.providers.some((entry) => entry.id === id && entry.credential !== "missing"))
      setResult(tested)
      if (tested.ok) {
        // Typed once: the page keeps nothing of a key that works.
        setKey("")
        onTested(id)
      } else if (added) await takeBack(added, stored)
    } catch (error) {
      if (error instanceof EngineError && error.code === "redirect_unconfirmed") setConsentAsked(true)
      // What cannot be taken back stays saved, and the next try reuses it.
      if (added) await takeBack(added, stored).catch(() => {})
      await fail(error)
    } finally {
      setRunning(false)
    }
  }

  const proceed = (result?.ok === true) || connected

  return (
    <>
      <section aria-label="Fournisseur" className="flex flex-col gap-4 rounded-xl border bg-card p-4.5">
        {presets.status === "loading" && <p className="m-0 text-muted-foreground" role="status">Lecture des préréglages…</p>}
        {presets.status === "failed" && (
          <div className="flex flex-wrap items-center gap-2">
            <p className="m-0 min-w-0 flex-[1_1_16rem] text-muted-foreground">Les préréglages n’ont pas pu être lus. Vous pouvez remplir le formulaire à la main.</p>
            <Button size="sm" variant="outline" onClick={() => pick(null)}>Formulaire vide</Button>
          </div>
        )}
        {presets.status === "ready" && (
          <div role="radiogroup" aria-label="Fournisseur" className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,10.5rem),1fr))] gap-2">
            {presets.list.map((preset) => (
              <button key={preset.id} type="button" role="radio" aria-checked={picked?.id === preset.id} data-preset={preset.id} onClick={() => pick(preset)}
                className={cn("flex min-h-13 min-w-0 cursor-pointer flex-col items-start gap-0.5 rounded-lg border bg-background p-2.5 text-left hover:bg-tint pointer-coarse:min-h-11", picked?.id === preset.id && "border-primary shadow-[0_0_0_3px_var(--tint)]")}>
                <span className="font-medium">{preset.label}</span>
                <span className="max-w-full font-mono text-meta text-muted-foreground">{preset.base_url || "adresse à saisir"}</span>
                {preset.protocol !== "openai" && <Pill tone="warn">Protocole natif {PROTOCOL[preset.protocol] ?? preset.protocol}</Pill>}
              </button>
            ))}
          </div>
        )}
        {draft && picked && (
          <div className="flex flex-col gap-3 border-t pt-3.5">
            {blank(picked) && (
              <Field>
                <FieldLabel htmlFor="first-run-id">Identifiant</FieldLabel>
                <Input id="first-run-id" value={draft.id} placeholder="maison" className="font-mono"
                  onChange={(event: { target: { value: string } }) => edit({ id: event.target.value })} />
              </Field>
            )}
            {addressEditable ? (
              <Field>
                <FieldLabel htmlFor="first-run-url">Adresse</FieldLabel>
                <Input id="first-run-url" value={draft.base_url} placeholder="https://… (votre adresse)" className="font-mono"
                  onChange={(event: { target: { value: string } }) => edit({ base_url: event.target.value })} />
              </Field>
            ) : (
              <p className="m-0 flex flex-col gap-1 text-sm"><span className="font-medium">Adresse</span><span className="font-mono text-meta">{draft.base_url}</span></p>
            )}
            {keyField && (
              <Field>
                <FieldLabel htmlFor="first-run-key">{draft.api_key_env ? `Clé ${draft.api_key_env}` : "Clé (facultative)"}</FieldLabel>
                <Input id="first-run-key" type="password" autoComplete="off" value={key} placeholder="Collez la clé ici" className="font-mono"
                  onChange={(event: { target: { value: string } }) => { setKey(event.target.value); setResult(null) }} />
                <span className="text-meta text-muted-foreground">
                  {saved?.credential === "stored" ? "Une clé est déjà enregistrée : collez-en une pour la remplacer. " : ""}
                  Stockée dans le fichier privé du foyer, jamais affichée ensuite.{draft.api_key_env ? "" : " Laissez vide pour un serveur local."}
                </span>
              </Field>
            )}
            {local && <p className="m-0 text-meta text-muted-foreground">Serveur local : pas de clé. Testez que Bosco le joint.</p>}
            {consentAsked && (
              <Callout tone="warn" title="Une clé utilisable serait envoyée ailleurs">
                <p className="m-0">
                  Cette nouvelle connexion nomme une variable d’environnement : si elle est définie, sa clé serait envoyée à cette adresse.
                  Rien n’est enregistré tant que vous ne consentez pas explicitement.
                </p>
                <label className="mt-2 flex items-center gap-2 text-sm pointer-coarse:min-h-11">
                  <input type="checkbox" data-confirm-redirect checked={consent} onChange={(event) => setConsent(event.target.checked)} />
                  Je consens à ce que cette clé serve cette connexion.
                </label>
              </Callout>
            )}
            <div>
              <Button variant="outline" disabled={!complete || running || (consentAsked && !consent)} data-action="test-connection" onClick={() => void run()}>
                {running && <SpinnerGapIcon aria-hidden className="animate-spin motion-reduce:animate-none" />}{running ? "Test…" : "Tester la connexion"}
              </Button>
            </div>
            {problem && <p role="alert" className="m-0 text-destructive">{problem}</p>}
            {result && (
              <div role="status" data-tone={result.ok ? "ok" : "bad"} className={cn("flex items-start gap-2 rounded-md border px-2.5 py-2", result.ok ? "border-ok/40" : "border-destructive/45 bg-destructive/8")}>
                {result.ok ? <CheckIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-ok" /> : <XIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />}
                {result.ok
                  ? <span>Connexion réussie{result.models !== undefined ? ` · ${plural(result.models, "modèle trouvé", "modèles trouvés")}` : ""} · {result.elapsed_ms} ms.</span>
                  : <span>{testFailureFr(result, local ? "none" : keySent ? "sent" : "field")}</span>}
              </div>
            )}
          </div>
        )}
      </section>
      <Footer next="Continuer" nextOff={!proceed} hint={proceed ? "" : "Testez la connexion pour continuer."} onNext={onNext} />
    </>
  )
}

function ModelStep({ state, providerId, onState, onSignedOut, onBack, onNext }: Write & { providerId: string; onBack: () => void; onNext: () => void }) {
  const [listing, setListing] = useState<{ data?: AdminDiscovery; failure?: string; loading: boolean }>({ loading: true })
  const [attempt, setAttempt] = useState(0)
  const [picked, setPicked] = useState<string | null>(null)
  // The size of the picked model's context as the owner types it, asked only when nobody else says it.
  const [size, setSize] = useState("")
  const [search, setSearch] = useState("")
  const [open, setOpen] = useState<Record<string, boolean>>({})
  const [expanded, setExpanded] = useState<Record<string, boolean>>({})
  const [saving, setSaving] = useState(false)
  const { problem, setProblem, fail } = useRefusal({ onState, onSignedOut })

  useEffect(() => {
    let live = true
    setListing({ loading: true })
    void discoverModels(providerId).then(
      (data) => { if (live) setListing(data.ok ? { data, loading: false } : { failure: `Découverte impossible : ${[data.status, data.error].filter((part) => part !== undefined && part !== "").join(" ") || "sans réponse"}`, loading: false }) },
      (error: unknown) => {
        if (!live) return
        if (error instanceof EngineError && error.status === 401) onSignedOut()
        else setListing({ failure: `Découverte impossible : ${explain(error).text}`, loading: false })
      },
    )
    return () => { live = false }
  }, [providerId, attempt, onSignedOut])

  const models = listing.data?.models ?? []
  const announced = models.find((model) => model.id === picked)
  const declared = announced && state.models.find((model) => model.provider === providerId && model.model === announced.id)
  const known = declared?.context_window ?? announced?.context_window
  const asksSize = announced !== undefined && known === undefined
  const typed = tokensTyped(size)
  const needs = `il lui faut au moins ${thousands(MIN_CONTEXT)} jetons`
  const sizeHint = known !== undefined
    ? known >= MIN_CONTEXT ? ""
      : declared?.context_window !== undefined
        ? `Trop petit pour le Coordinateur : ce modèle est déclaré avec ${thousands(known)} jetons, ${needs}. Choisissez un autre modèle, ou corrigez sa taille dans Administration › Modèles.`
        : `Trop petit pour le Coordinateur : ce serveur annonce ${thousands(known)} jetons, ${needs}. Choisissez un autre modèle, ou relancez votre serveur avec un contexte plus grand.`
    : !asksSize ? "" : size.trim() === "" ? "Indiquez la taille du contexte."
    : typed === undefined ? "La taille est un nombre entier, par exemple 128 000."
    : typed < MIN_CONTEXT ? `Trop petit pour le Coordinateur : ${needs}. Choisissez un autre modèle, ou relancez votre serveur avec un contexte plus grand.` : ""
  const needle = search.trim().toLowerCase()
  const groups = useMemo(() => {
    const byPrefix = new Map<string, typeof models>()
    for (const model of models) {
      if (needle && !model.id.toLowerCase().includes(needle)) continue
      const prefix = model.prefix || prefixOf(model.id)
      byPrefix.set(prefix, [...(byPrefix.get(prefix) ?? []), model])
    }
    return [...byPrefix.entries()].sort(([a], [b]) => a.localeCompare(b))
  }, [models, needle])

  const save = async () => {
    if (!announced || sizeHint !== "") return
    setSaving(true)
    setProblem(null)
    try {
      let current = state
      // The model is declared once, from what its provider announced and the size the owner typed, nothing more; a model
      // already declared with its size is only assigned.
      if (!declared || declared.context_window === undefined) {
        const entry = declared ? modelDraftOf(declared) : declareDiscovered(providerId, announced)
        const sized = entry.context_window === undefined ? withCapability(entry, "context_window", known ?? typed) : entry
        const kept = state.models.map((model) => (model === declared ? sized : modelDraftOf(model)))
        current = await writeCatalogue(state.revision, catalogueOf(state.providers.map(draftOf), declared ? kept : [...kept, sized]), false, false)
        onState(current)
      }
      const alias = aliasFor(providerId, announced.id)
      // The default role always takes the choice; the Coordinator only when it has no working model of its own.
      // Every other role, the layers and the workflow decision model are written back as they are.
      const agents: AdminAssignment[] = current.agents.filter((agent) => agent.role !== current.default_agent).map((agent) => ({ ...agent }))
      const coordinator = agents.find((agent) => agent.role === DEFAULT_PERSONA)
      if (!coordinator && current.default_agent !== DEFAULT_PERSONA) agents.push({ role: DEFAULT_PERSONA, model: alias })
      else if (coordinator && modelProblem(current.models, coordinator.model) !== null) {
        coordinator.model = alias
        coordinator.variant = undefined
      }
      agents.push({ role: current.default_agent, model: alias })
      const next = await writeAssignments(current.revision, assignmentsOf(agents, current.layers, current.default_agent, current.workflow_decision ?? ""))
      onState(next)
      onNext()
    } catch (error) {
      await fail(error)
    } finally {
      setSaving(false)
    }
  }

  return (
    <>
      <section aria-label="Modèle" className="flex flex-col rounded-xl border bg-card">
        <div className="flex flex-col gap-2 border-b p-3.5">
          <label htmlFor="first-run-search" className="sr-only">Chercher un modèle</label>
          <div className="relative">
            <MagnifyingGlassIcon aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input id="first-run-search" type="search" className="pl-8" value={search} placeholder={`Chercher parmi ${plural(models.length, "modèle")}`}
              onChange={(event: { target: { value: string } }) => setSearch(event.target.value)} />
          </div>
          <span className="text-meta text-muted-foreground">Un seul pour commencer : celui avec lequel vous parlerez. Vous en ajouterez d’autres plus tard, avec le Coordinateur ou dans Modèles.</span>
        </div>
        {listing.loading && <div className="p-3.5"><Loading rows={4} label="Lecture de la liste du fournisseur" /></div>}
        {!listing.loading && listing.failure && (
          <div className="flex flex-col items-start gap-2 p-3.5">
            <p role="alert" className="m-0 text-destructive">{listing.failure}</p>
            <p className="m-0 text-muted-foreground">Rien n’a été modifié. Vérifiez la connexion à l’étape précédente, ou réessayez.</p>
            <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>Réessayer</Button>
          </div>
        )}
        {!listing.loading && !listing.failure && models.length === 0 && <p className="m-0 p-3.5 text-muted-foreground">Ce fournisseur n’annonce aucun modèle.</p>}
        {!listing.loading && models.length > 0 && (
          <div role="radiogroup" aria-label="Modèle de conversation" className="max-h-[26rem] overflow-auto overscroll-contain">
            {groups.length === 0 && <p className="m-0 p-3.5 text-muted-foreground">Aucun modèle ne correspond.</p>}
            {groups.map(([prefix, items]) => {
              const isOpen = needle !== "" || open[prefix] === true || groups.length === 1 || items.some((model) => model.id === picked)
              const visible = expanded[prefix] || needle !== "" ? items : items.slice(0, GROUP_LIMIT)
              return (
                <div key={prefix} data-group={prefix} className="border-t first:border-t-0">
                  <button type="button" aria-expanded={isOpen} onClick={() => setOpen({ ...open, [prefix]: !isOpen })}
                    className="flex min-h-10 w-full cursor-pointer items-center gap-2 border-0 bg-muted/40 px-3.5 text-left pointer-coarse:min-h-11">
                    {isOpen ? <CaretDownIcon aria-hidden className="size-4 shrink-0" /> : <CaretRightIcon aria-hidden className="size-4 shrink-0" />}
                    <span className="truncate font-mono font-semibold">{prefix}</span>
                    <Pill>{items.length}</Pill>
                  </button>
                  {isOpen && visible.map((model) => (
                    <button key={model.id} type="button" role="radio" aria-checked={picked === model.id} data-model={model.id} onClick={() => { if (picked !== model.id) setSize(model.proxy_context_window === undefined ? "" : thousands(model.proxy_context_window)); setPicked(model.id) }}
                      className={cn("flex min-h-9 w-full cursor-pointer flex-wrap items-center gap-x-2.5 gap-y-0.5 border-0 border-t bg-transparent py-1.5 pr-3.5 pl-4 text-left hover:bg-muted/50 @sm:pl-9 pointer-coarse:min-h-11", picked === model.id && "bg-tint hover:bg-tint")}>
                      <span aria-hidden className={cn("size-3.75 shrink-0 rounded-full border-[1.5px]", picked === model.id && "border-[4.5px] border-primary")} />
                      <span className="min-w-0 flex-1 font-mono">{model.id}</span>
                      <span className="text-meta whitespace-nowrap text-muted-foreground">{announcedLine(model)}</span>
                    </button>
                  ))}
                  {isOpen && !expanded[prefix] && needle === "" && items.length > GROUP_LIMIT && (
                    <div className="border-t px-3.5 py-1.5"><Button size="sm" variant="link" onClick={() => setExpanded({ ...expanded, [prefix]: true })}>Afficher les {items.length - GROUP_LIMIT} autres</Button></div>
                  )}
                </div>
              )
            })}
          </div>
        )}
      </section>
      {asksSize && (
        <section aria-label="Taille du contexte" className="flex flex-col gap-2 rounded-xl border bg-card p-4.5">
          <Field>
            <FieldLabel htmlFor="first-run-size">Taille du contexte de {announced.id}, en jetons</FieldLabel>
            <Input id="first-run-size" inputMode="numeric" autoComplete="off" value={size} placeholder="128 000" className="max-w-48 font-mono" aria-describedby={sizeHint ? `first-run-size-help ${HINT_ID}` : "first-run-size-help"}
              aria-invalid={size.trim() !== "" && sizeHint !== "" ? true : undefined}
              onChange={(event: { target: { value: string } }) => setSize(event.target.value)} />
          </Field>
          <div id="first-run-size-help" className="flex flex-col gap-1 text-meta text-muted-foreground">
            {announced.proxy_context_window !== undefined ? (
              <p className="m-0">Votre proxy annonce {thousands(announced.proxy_context_window)} jetons. S’il peut envoyer vos demandes à plusieurs modèles, mettez celle du plus petit. {CONTEXT_HELP.what}</p>
            ) : (
              <>
                <p className="m-0">Ce fournisseur ne la donne pas, et Bosco en a besoin. {CONTEXT_HELP.what}</p>
                <p className="m-0">{CONTEXT_HELP.where}</p>
              </>
            )}
            <p className="m-0">{CONTEXT_HELP.doubt}</p>
          </div>
        </section>
      )}
      {problem && <p role="alert" className="m-0 text-destructive">{problem}</p>}
      <Footer back={onBack} next="Continuer" nextOff={picked === null || saving || sizeHint !== ""}
        hint={picked === null ? "Choisissez un modèle." : sizeHint} onNext={() => void save()} />
    </>
  )
}

function CoordinatorStep({ state, onBack, onDone }: { state: AdminState; onBack: () => void; onDone: () => void }) {
  const role = state.agents.find((agent) => agent.role === state.default_agent)
  const model = state.models.find((entry) => entry.alias === role?.model)
  const connection = state.providers.find((entry) => entry.id === model?.provider)
  const open = () => {
    location.hash = threadHref({ persona: DEFAULT_PERSONA, id: null })
    onDone()
  }
  return (
    <>
      <section aria-label="Coordinateur" className="flex flex-col gap-3.5 rounded-xl border bg-card p-4.5">
        <dl className="m-0 grid grid-cols-[minmax(0,7.5rem)_minmax(0,1fr)] gap-x-3.5 gap-y-1.5">
          <dt className="text-muted-foreground">Fournisseur</dt><dd className="m-0">{connection?.label?.trim() || connection?.id || "—"}</dd>
          <dt className="text-muted-foreground">Modèle</dt><dd className="m-0 font-mono">{model?.model ?? "—"}</dd>
          <dt className="text-muted-foreground">Alias</dt><dd className="m-0 font-mono">{model?.alias ?? "—"}</dd>
        </dl>
        <div className="flex items-start gap-2 rounded-md border bg-muted/40 px-2.5 py-2 text-meta">
          <InfoIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
          <span>La couche Décision (SystemOne) est facultative. Vous pourrez la choisir plus tard dans Rôles. Les workflows qui prennent une décision ont besoin d’un modèle de ce type.</span>
        </div>
      </section>
      <Footer back={onBack} next="Parler au Coordinateur" nextOff={false} hint="" onNext={open} />
    </>
  )
}

/** What the step still waits for, which its field names too. */
const HINT_ID = "first-run-hint"

function Footer({ back, next, nextOff, hint, onNext }: { back?: () => void; next: string; nextOff: boolean; hint: string; onNext: () => void }) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      {back && <Button variant="ghost" onClick={back}><CaretLeftIcon aria-hidden />Retour</Button>}
      <span className="flex-1" />
      {hint && <span id={HINT_ID} className="min-w-0 text-meta text-muted-foreground">{hint}</span>}
      <Button disabled={nextOff} onClick={onNext}>{next}</Button>
    </div>
  )
}
