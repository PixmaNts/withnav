import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Callout, plural } from "../ui"
import { EngineError } from "./api"
import {
  applyReplacement, getAdmin, testConnection, undoReplacement, writeAssignments, writeCatalogue,
  type AdminAssignment, type AdminConnectionTest, type AdminState, type ModelDraft, type ProviderDraft,
} from "./admin-api"
import { AdminSkeleton, Banner, ReadError, SaveBar, Toaster, useToast } from "./admin/parts"
import { ModelsScreen } from "./admin/models"
import { ReceiptBanner, ReplaceDialog, replacementRefusal, usagesOf, type Receipt } from "./admin/replace"
import { ProvidersScreen, providerFieldPath, type TestRun } from "./admin/providers"
import { RightsScreen } from "./admin/rights"
import { RolesScreen } from "./admin/roles"
import type { DecisionUse } from "./admin/decisions"
import { SecretsScreen } from "./admin/secrets"
import { SettingsScreen } from "./admin/settings"
import { AcpScreen } from "./admin/acp"
import { McpScreen } from "./admin/mcp"
import { AsideScreen } from "../extensions/aside"
import { DevicesScreen } from "./admin/devices"
import { SignInScreen } from "./admin/sign-in"
import { UpdatesScreen, useUpdateOffer } from "./admin/updates"
import { useHashArg } from "../app"
import {
  aliasFor, assignmentsOf, catalogueOf, catalogueProblems, describe, draftOf, explain, hasProblems, lacksKey, modelDraftOf, modelProblem,
  type Screen as ModelScreen,
} from "./admin/shared"
import { momentFr } from "./owner-zone"

type Screen = ModelScreen | "mcp" | "acp"

/**
 * Administration: the owner adds a provider, stores its key, declares or imports its models, assigns them to the
 * assistant's roles and tests each connection — from this page, without editing a file or restarting the service.
 * Screens under one sub-navigation: Fournisseurs, Modèles, Rôles, Secrets, Droits, Serveurs MCP, Agents extérieurs, Appareils, Connexion, Réglages, Mises à jour.
 *
 * The page never sees a key twice: a connection reports where its credential comes from, and a key is sent once when
 * it is entered. Every document write names the revision the page read, so two screens cannot silently overwrite each
 * other: the second one is told the settings moved, refuses to save until the owner reloads, and keeps its edits.
 */

type Load = { status: "loading" } | { status: "ready"; state: AdminState } | { status: "error"; error: string }

/** The screens of the sub-navigation: the settings documents' screens, and the rights, the devices and the ways to sign in, which read their own. */
type Tab = Screen | "rights" | "devices" | "sign-in" | "aside"

const NAV: { id: Tab; label: string }[] = [
  { id: "providers", label: "Fournisseurs" },
  { id: "models", label: "Modèles" },
  { id: "roles", label: "Rôles" },
  { id: "secrets", label: "Secrets" },
  { id: "rights", label: "Droits" },
  { id: "mcp", label: "Serveurs MCP" },
  { id: "acp", label: "Agents extérieurs" },
  { id: "devices", label: "Appareils" },
  { id: "sign-in", label: "Connexion" },
  { id: "aside", label: "Données de côté" },
  { id: "settings", label: "Réglages" },
  { id: "updates", label: "Mises à jour" },
]

/** What follows `#administration/` while each screen shows, so that a reload comes back to it. */
const ADDRESS: Record<Tab, string> = {
  providers: "fournisseurs", models: "modeles", roles: "roles", secrets: "secrets", rights: "droits", mcp: "serveurs-mcp", acp: "agents-exterieurs",
  devices: "appareils", "sign-in": "connexion", aside: "donnees-de-cote", settings: "reglages", updates: "mises-a-jour",
}
/** The screen at an address, the first one for an unknown address, and what follows its name: a part of Réglages, a model of Modèles. */
function screenAt(arg: string): { screen: Tab; rest: string } {
  const cut = arg.indexOf("/")
  const name = cut < 0 ? arg : arg.slice(0, cut)
  const screen = (Object.keys(ADDRESS) as Tab[]).find((tab) => ADDRESS[tab] === name) ?? "providers"
  return { screen, rest: cut < 0 ? "" : arg.slice(cut + 1) }
}

/** How long the service keeps the undo of a replacement (`crates/assistant/API.md`, replace/{token}/undo). */
const UNDO_MS = 10 * 60 * 1000

/** The documents a revision conflict can concern: the page reloads only the one whose save lost its revision. */
type Doc = "catalogue" | "assignments"

export function Admin({ onSignedOut }: { onSignedOut: () => void }) {
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const { toast, notify } = useToast()
  const [screen, setScreen] = useState<Tab>("providers")
  // Secrets and Réglages read their own documents: they are mounted on first visit and then kept, so a half-typed
  // setting survives a look at another screen.
  const [visited, setVisited] = useState<ReadonlySet<Tab>>(new Set<Tab>(["providers"]))
  const [providers, setProviders] = useState<ProviderDraft[]>([])
  const [models, setModels] = useState<ModelDraft[]>([])
  const [agents, setAgents] = useState<AdminAssignment[]>([])
  const [layers, setLayers] = useState<AdminAssignment[]>([])
  const [defaultAgent, setDefaultAgent] = useState("assistant")
  const [workflowDecision, setWorkflowDecision] = useState("")
  const [busy, setBusy] = useState(false)
  // The owner's explicit consent to move a stored key to another address: shown by the card that
  // needs it, sent with the save, and cleared whenever the catalogue draft is read again.
  const [redirectConfirmed, setRedirectConfirmed] = useState(false)
  // The same kind of consent to replace files the first import could not read.
  const [importConfirmed, setImportConfirmed] = useState(false)
  // Row problems stay hidden until a save was refused, so a freshly added empty row is not shouted at.
  const [showProblems, setShowProblems] = useState(false)
  // The engine's own field problems of a refused catalogue, by document path, written beside their inputs.
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({})
  const [conflict, setConflict] = useState<Doc | null>(null)
  const [settingsDirty, setSettingsDirty] = useState(false)
  const [openProvider, setOpenProvider] = useState<number | null>(null)
  const [selectedModel, setSelectedModel] = useState<number | null>(null)
  // The model being replaced (its dialog is open) and what the last replacement left to show or undo.
  const [replacing, setReplacing] = useState<string | null>(null)
  const [receipt, setReceipt] = useState<Receipt | null>(null)
  const undoExpiry = useRef<number | undefined>(undefined)
  const [modelFilter, setModelFilter] = useState("")
  const [tests, setTests] = useState<Record<string, TestRun>>({})
  const [testing, setTesting] = useState<Record<string, boolean>>({})
  // The catalogue and the assignments are two documents with two drafts. A draft is dirty once the
  // owner edited it; saving one document (or storing a key) must never throw the other one's edits
  // away, so a read only replaces a draft that is not dirty or that was just saved.
  const catalogueEdited = useRef(false)
  const assignmentsEdited = useRef(false)
  const loaded = useRef(false)

  const adopt = useCallback((state: AdminState, saved: "all" | "catalogue" | "assignments" | "none" = "all") => {
    setLoad({ status: "ready", state })
    if (saved === "all" || saved === "catalogue" || !catalogueEdited.current) {
      catalogueEdited.current = false
      setProviders(state.providers.map(draftOf))
      setModels(state.models.map(modelDraftOf))
      setRedirectConfirmed(false)
      setImportConfirmed(false)
      setShowProblems(false)
      setFieldErrors({})
    }
    if (saved === "all" || saved === "assignments" || !assignmentsEdited.current) {
      assignmentsEdited.current = false
      setAgents(state.agents)
      setLayers(state.layers)
      setDefaultAgent(state.default_agent)
      setWorkflowDecision(state.workflow_decision ?? "")
    }
  }, [])

  const editProviders = useCallback((next: ProviderDraft[]) => { catalogueEdited.current = true; setFieldErrors({}); setProviders(next) }, [])
  const editModels = useCallback((next: ModelDraft[]) => { catalogueEdited.current = true; setModels(next) }, [])
  const editAgents = useCallback((next: AdminAssignment[]) => { assignmentsEdited.current = true; setAgents(next) }, [])
  const editLayers = useCallback((next: AdminAssignment[]) => { assignmentsEdited.current = true; setLayers(next) }, [])
  const editDefaultAgent = useCallback((next: string) => { assignmentsEdited.current = true; setDefaultAgent(next) }, [])
  const editWorkflowDecision = useCallback((next: string) => { assignmentsEdited.current = true; setWorkflowDecision(next) }, [])
  // A key was stored or forgotten: only the credentials of the state moved.
  const adoptCredentials = useCallback((state: AdminState) => adopt(state, "none"), [adopt])

  // `stale` names the document whose save lost its revision: only that draft is reset to what the
  // server now holds; the other keeps its unsaved edits, as after a successful save. A reload once the page
  // is showing keeps showing it: replacing the screen with a skeleton would unmount what the owner is typing in.
  const read = useCallback(async (stale: "all" | Doc | "none" = "all") => {
    if (!loaded.current) setLoad({ status: "loading" })
    try {
      const state = await getAdmin()
      loaded.current = true
      adopt(state, stale)
      setConflict(null)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (loaded.current) notify({ tone: "bad", text: `Lecture impossible (${describe(error)}) : l’écran garde vos modifications en cours.` })
      else setLoad({ status: "error", error: describe(error) })
    }
  }, [adopt, onSignedOut, notify])

  useEffect(() => {
    void read()
  }, [read])

  const state = load.status === "ready" ? load.state : null

  // What differs from the stored document, computed rather than flagged: an edit undone by hand is no edit.
  const catalogueDirty = useMemo(() => state !== null
    && (JSON.stringify(providers) !== JSON.stringify(state.providers.map(draftOf)) || JSON.stringify(models) !== JSON.stringify(state.models.map(modelDraftOf))),
  [state, providers, models])
  const assignmentsDirty = useMemo(() => state !== null
    && (JSON.stringify(agents) !== JSON.stringify(state.agents) || JSON.stringify(layers) !== JSON.stringify(state.layers)
      || defaultAgent !== state.default_agent || workflowDecision !== (state.workflow_decision ?? "")),
  [state, agents, layers, defaultAgent, workflowDecision])

  const show = useCallback((next: Tab) => {
    setScreen(next)
    setVisited((current) => (current.has(next) ? current : new Set([...current, next])))
  }, [])
  const arg = useHashArg()
  const go = useCallback((next: Tab) => {
    show(next)
    location.hash = `administration/${ADDRESS[next]}`
  }, [show])
  useEffect(() => {
    // `#administration/reglages/<part>` opens Réglages on that part.
    show(screenAt(arg).screen)
  }, [arg, show])
  // `#administration/modeles/<alias>` opens a model on the size of its context, once per visit of that address.
  const sized = useRef("")
  const [sizing, setSizing] = useState<{ index: number } | null>(null)
  useEffect(() => {
    const target = screenAt(arg)
    const alias = target.screen === "models" ? target.rest : ""
    if (alias === "") sized.current = ""
    if (alias === "" || alias === sized.current || load.status !== "ready") return
    sized.current = alias
    const at = models.findIndex((entry) => aliasFor(entry.provider, entry.model) === alias)
    if (at < 0) return
    setModelFilter("")
    setSelectedModel(at)
    setSizing({ index: at })
  }, [arg, load.status, models])
  const update = useUpdateOffer(onSignedOut)
  // On a phone the sub-navigation scrolls sideways: a screen opened by its address still shows its own entry.
  const current = useRef<HTMLButtonElement>(null)
  useEffect(() => { current.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" }) }, [screen, load.status])

  // The toast's « Annuler » outlives the render that created it: it reads the latest flags, never the ones it closed over.
  const latest = useRef({ busy, assignmentsDirty })
  latest.current = { busy, assignmentsDirty }
  useEffect(() => () => window.clearTimeout(undoExpiry.current), [])

  /** The replacement is written by the service; the page only sends the owner's choice and reads what is now stored. */
  const replaceModel = async (from: string, to: string, variant: string | null): Promise<string | null> => {
    if (!state) return null
    if (latest.current.busy) return "Une écriture est en cours : réessayez dans un instant."
    if (latest.current.assignmentsDirty) return "Enregistrez ou annulez vos modifications des rôles avant de remplacer un modèle."
    setBusy(true)
    try {
      const done = await applyReplacement(from, to, variant, state.revision)
      // Drafts the owner is still editing keep their edits; a clean one follows the files the replacement just wrote.
      await read("none")
      window.clearTimeout(undoExpiry.current)
      setReceipt({ kind: "applied", from, to, done, undoable: true })
      undoExpiry.current = window.setTimeout(() => setReceipt((current) => (current?.kind === "applied" && current.done.undo_token === done.undo_token ? { ...current, undoable: false } : current)), UNDO_MS)
      setReplacing(null)
      notify({
        tone: "ok", lifetime: UNDO_MS, text: `Remplacé : ${from} par ${to} dans ${plural(usagesOf(done.changed), "usage")}.`,
        action: { label: "Annuler", run: () => void undoReplace(done.undo_token, from) },
      })
      return null
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return null
      }
      // A moved revision or a lost answer: what is stored now is the only thing to trust.
      if (error instanceof EngineError && ((error.status === 409 && error.code === "settings_changed") || error.unknown)) void read("none")
      return replacementRefusal(error, "apply")
    } finally {
      setBusy(false)
    }
  }

  const undoReplace = async (token: string, from: string) => {
    if (latest.current.busy) {
      notify({ tone: "bad", text: "Une écriture est en cours : réessayez dans un instant." })
      return
    }
    // The undo rewrites the roles: an unsaved edit of them would silently bring the replacement back.
    if (latest.current.assignmentsDirty) {
      notify({ tone: "bad", text: "Enregistrez ou annulez vos modifications des rôles, puis annulez le remplacement." })
      return
    }
    setBusy(true)
    notify(null)
    try {
      const undone = await undoReplacement(token)
      window.clearTimeout(undoExpiry.current)
      setReceipt(undone.failed_card_ids.length > 0 ? { kind: "undone", from, failed: undone.failed_card_ids } : null)
      await read("none")
      notify({ tone: "ok", text: `Remplacement annulé : ${from} reprend ses usages.` })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 404) setReceipt((current) => (current?.kind === "applied" ? { ...current, undoable: false } : current))
      if (error instanceof EngineError && error.unknown) void read("none")
      notify({ tone: "bad", text: replacementRefusal(error, "undo") })
    } finally {
      setBusy(false)
    }
  }

  const conflictRefusal = "Rien n’a été enregistré : rechargez d’abord, les réglages ont changé ailleurs."

  /** `drafts` is the model list to send when the caller has just changed it and the state has not caught up yet. */
  const saveCatalogue = async () => {
    if (!state || busy) return
    if (conflict) {
      notify({ tone: "bad", text: conflictRefusal })
      return
    }
    const problems = catalogueProblems(providers, models)
    if (hasProblems(problems)) {
      setShowProblems(true)
      const count = Object.keys(problems.providers).length + Object.keys(problems.models).length
      notify({ tone: "bad", text: `${count} ${count === 1 ? "ligne est à corriger" : "lignes sont à corriger"} avant l’enregistrement (fournisseurs ou modèles). Rien n’a été envoyé.` })
      // Take the owner to the first row to fix, so the message is never about something off screen.
      const firstProvider = Object.keys(problems.providers).map(Number)[0]
      const firstModel = Object.keys(problems.models).map(Number)[0]
      if (firstProvider !== undefined) {
        go("providers")
        setOpenProvider(firstProvider)
      } else if (firstModel !== undefined) {
        go("models")
        setSelectedModel(firstModel)
      }
      return
    }
    setBusy(true)
    notify(null)
    try {
      const next = await writeCatalogue(state.revision, catalogueOf(providers, models), redirectConfirmed, importConfirmed)
      adopt(next, "catalogue")
      notify({ tone: "ok", text: "Enregistré : les images, le contexte et les limites d’un modèle valent dès votre prochain message, même dans une conversation ouverte ; le reste, à partir de la prochaine conversation et du prochain run." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") setConflict("catalogue")
      // A problem the engine names under a connection's address or key variable is written beside that input.
      const known = new Set(providers.flatMap((provider) => [providerFieldPath(provider.id, "base_url"), providerFieldPath(provider.id, "api_key_env")]))
      const placed: Record<string, string> = {}
      if (error instanceof EngineError) for (const field of error.fields) if (known.has(field.path)) placed[field.path] = field.message
      setFieldErrors(placed)
      notify({ tone: "bad", text: explain(error, new Set(Object.keys(placed))).text })
    } finally {
      setBusy(false)
    }
  }

  // Accepting a models.dev proposal writes the last saved catalogue plus the accepted values, never the open draft:
  // the owner's other pending edits (a half-typed address, another model) were not asked to be saved and stay
  // pending. A draft model that is not in the saved file (new, or renamed) has nothing to apply onto, so it refuses.
  const acceptCapabilities = async (alias: string, accepted: (entry: ModelDraft) => ModelDraft) => {
    if (!state || busy) return
    if (conflict) {
      notify({ tone: "bad", text: conflictRefusal })
      return
    }
    const savedModels = state.models.map(modelDraftOf)
    const target = savedModels.findIndex((entry) => aliasFor(entry.provider, entry.model) === alias)
    if (target < 0) {
      notify({ tone: "bad", text: "Ce modèle n’est pas encore enregistré : enregistrez ou annulez d’abord vos modifications, puis acceptez la proposition." })
      return
    }
    savedModels[target] = accepted(savedModels[target])
    setBusy(true)
    notify(null)
    try {
      const next = await writeCatalogue(state.revision, catalogueOf(state.providers.map(draftOf), savedModels), false, importConfirmed)
      // A clean draft follows the file; a dirty one keeps its edits and only receives the accepted values.
      const pending = catalogueEdited.current
      adopt(next, pending ? "none" : "catalogue")
      if (pending) setModels((current) => current.map((entry) => (aliasFor(entry.provider, entry.model) === alias ? accepted(entry) : entry)))
      notify({ tone: "ok", text: "Enregistré : les valeurs acceptées sont écrites." + (pending ? " Vos autres modifications restent à enregistrer." : "") })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") setConflict("catalogue")
      notify({ tone: "bad", text: explain(error, new Set()).text })
    } finally {
      setBusy(false)
    }
  }

  const saveAssignments = async () => {
    if (!state || busy) return
    if (conflict) {
      notify({ tone: "bad", text: conflictRefusal })
      return
    }
    setBusy(true)
    notify(null)
    try {
      const next = await writeAssignments(state.revision, assignmentsOf(agents, layers, defaultAgent, workflowDecision))
      adopt(next, "assignments")
      notify({ tone: "ok", text: "Rôles enregistrés : les prochaines conversations et les prochains runs les utilisent." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") setConflict("assignments")
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setBusy(false)
    }
  }

  /**
   * Declare a decision model and assign it from Rôles: the catalogue first, then the assignment, each through its own
   * route. The first write can succeed and the second fail, so the message says which of the two is stored.
   */
  const declareDecision = async (use: DecisionUse, provider: string, model: string) => {
    if (!state || busy) return
    if (conflict) {
      notify({ tone: "bad", text: conflictRefusal })
      return
    }
    if (catalogueDirty || assignmentsDirty) return
    const alias = aliasFor(provider, model)
    const what = use === "instinct" ? "la couche Décision" : "la décision des workflows"
    const saved = state.models.map(modelDraftOf)
    const at = saved.findIndex((entry) => aliasFor(entry.provider, entry.model) === alias)
    const declared = at >= 0 && saved[at].api === "systemone" && saved[at].enabled !== false
    let current = state
    let written = false
    setBusy(true)
    notify(null)
    try {
      if (!declared) {
        const entry: ModelDraft = { ...(at >= 0 ? saved[at] : { provider, model }), api: "systemone", enabled: true }
        const models = at >= 0 ? saved.map((other, index) => (index === at ? entry : other)) : [...saved, entry]
        current = await writeCatalogue(state.revision, catalogueOf(state.providers.map(draftOf), models), false, importConfirmed)
        written = true
        adopt(current, "catalogue")
      }
      const layers = use === "instinct" ? [...current.layers.filter((layer) => layer.role !== "instinct"), { role: "instinct", model: alias }] : current.layers
      const workflow = use === "workflow" ? alias : current.workflow_decision ?? ""
      adopt(await writeAssignments(current.revision, assignmentsOf(current.agents, layers, current.default_agent, workflow)), "assignments")
      notify({ tone: "ok", text: `Enregistré : ${alias} ${written ? "est déclaré et affecté" : "est affecté"} à ${what}.` })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      const unknown = error instanceof EngineError && error.unknown
      if (unknown || (error instanceof EngineError && error.status === 409 && error.code === "settings_changed")) await read("none")
      if (!written) notify({ tone: "bad", text: explain(error).text })
      else {
        notify({
          tone: "bad",
          text: `Enregistré : ${alias} est déclaré comme modèle de décision. ` + (unknown
            ? `Réponse perdue pour son affectation à ${what} : vérifiez le choix ci-dessus avant de réessayer.`
            : `Non enregistré : son affectation à ${what} (${describe(error)}). Choisissez-le dans la liste puis « Enregistrer les rôles ».`),
        })
      }
    } finally {
      setBusy(false)
    }
  }

  const recordTest = useCallback((id: string, result: AdminConnectionTest) => setTests((current) => ({ ...current, [id]: { result, at: Date.now() } })), [])
  const runTest = useCallback(async (id: string) => {
    setTesting((current) => ({ ...current, [id]: true }))
    try {
      recordTest(id, await testConnection(id))
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setTesting((current) => ({ ...current, [id]: false }))
    }
  }, [recordTest, onSignedOut, notify])

  if (load.status === "loading") return <div className="mx-auto w-full max-w-7xl" data-screen="admin"><AdminSkeleton /></div>
  if (load.status === "error") {
    return (
      <div className="mx-auto w-full max-w-3xl p-4 @3xl:p-6" data-screen="admin">
        <ReadError detail={load.error} onRetry={() => void read()} />
      </div>
    )
  }
  if (!state) return null

  const problems = showProblems ? catalogueProblems(providers, models) : { providers: {}, models: {} }
  const missingKeys = state.providers.filter((provider) => provider.enabled && lacksKey(provider)).length
  const unusable = [...state.agents, ...state.layers].filter((assignment) => modelProblem(state.models, assignment.model) !== null).length
    + (state.workflow_decision && modelProblem(state.models, state.workflow_decision) !== null ? 1 : 0)
  const goneUsed = state.gone_models.filter((gone) => gone.used_by.length > 0).length
  const badges: Partial<Record<Tab, { count: number; tone: "bad" | "warn" | "acc"; what: string }>> = {
    providers: missingKeys > 0 ? { count: missingKeys, tone: "warn", what: "sans clé" } : undefined,
    models: goneUsed > 0 ? { count: goneUsed, tone: "bad", what: "modèle disparu encore utilisé" } : undefined,
    roles: unusable > 0 ? { count: unusable, tone: "bad", what: "modèle indisponible" } : undefined,
    updates: update.version ? { count: 1, tone: "acc", what: "version disponible" } : undefined,
  }
  const edited: Partial<Record<Tab, boolean>> = { providers: catalogueDirty, models: catalogueDirty, roles: assignmentsDirty, settings: settingsDirty }

  const panel = (id: Tab, content: ReactNode) => (visited.has(id) ? <div key={id} hidden={screen !== id} data-admin-panel={id}>{content}</div> : null)

  return (
    <div className="@container mx-auto w-full min-w-0 max-w-7xl [overflow-wrap:anywhere]" data-screen="admin">
      <div className="grid grid-cols-[minmax(0,1fr)] gap-x-8 gap-y-3 p-4 @3xl:grid-cols-[13rem_minmax(0,1fr)] @3xl:p-6 @5xl:p-8">
        <nav aria-label="Administration" className="min-w-0 @3xl:sticky @3xl:top-0 @3xl:self-start">
          <p className="m-0 hidden px-2.5 pb-2 text-meta font-medium tracking-wide text-muted-foreground uppercase @3xl:block">Administration</p>
          <ul className="m-0 flex list-none gap-1 overflow-x-auto p-0 pb-1 @3xl:flex-col @3xl:overflow-visible @3xl:pb-0">
            {NAV.map(({ id, label }) => {
              const badge = badges[id]
              const here = screen === id
              return (
                <li key={id} className="shrink-0">
                  <button type="button" ref={here ? current : undefined} aria-current={here ? "page" : undefined} data-admin-nav={id} onClick={() => go(id)}
                    title={badge ? `${badge.count} ${badge.what}` : undefined}
                    className={cn("flex min-h-9 w-full cursor-pointer items-center gap-2 rounded-md border-0 px-2.5 py-1.5 text-left text-foreground hover:bg-foreground/6 pointer-coarse:min-h-11",
                      here ? "bg-card font-medium shadow-[0_0_0_1px_var(--border)]" : "bg-transparent")}>
                    <span className="min-w-0 flex-1 whitespace-nowrap">{label}</span>
                    {badge && (
                      <span className={cn("num min-w-[1.125rem] rounded-full px-1.5 text-center text-meta leading-[1.125rem] font-semibold", badge.tone === "bad" ? "bg-destructive text-white" : badge.tone === "acc" ? "bg-primary text-primary-foreground" : "bg-warn/18 text-warn")}>{badge.count}</span>
                    )}
                    {edited[id] && <span role="img" aria-label="modifications non enregistrées" className="size-2 shrink-0 rounded-full bg-primary" />}
                  </button>
                </li>
              )
            })}
          </ul>
        </nav>

        <div className="flex min-w-0 flex-col gap-4">
          {conflict && (
            <Banner tone="warn" title="Les réglages ont changé, recharger." data-section="admin-conflict"
              actions={<Button size="sm" variant="outline" data-action="reload" onClick={() => void read(conflict)}><ArrowClockwiseIcon aria-hidden />Recharger</Button>}>
              Modifiés ailleurs après l’ouverture de cette page. Enregistrer maintenant écraserait ces changements : l’enregistrement est refusé tant que vous n’avez pas rechargé.
            </Banner>
          )}
          {!state.files_in_sync && (
            <Banner tone="warn" title="Les fichiers du service ne correspondent plus au document enregistré." data-section="admin-files-out-of-sync">
              Quelqu’un a modifié <code className="font-mono">models.json</code> ou <code className="font-mono">config.json</code> à la main. Le document enregistré fait foi :
              le prochain enregistrement remplace ce qui a été édité.
            </Banner>
          )}
          {state.import_problem && (
            <Callout tone="warn" title="Les fichiers existants du service n’ont pas pu être importés">
              <p className="m-0 [overflow-wrap:anywhere]">{state.import_problem}</p>
              <p className="m-0 mt-1">
                Enregistrer le catalogue remplacerait <code className="font-mono">models.json</code> et <code className="font-mono">config.json</code> :
                l’enregistrement est refusé tant que vous ne confirmez pas.
              </p>
              <label className="mt-2 flex items-center gap-2 text-sm pointer-coarse:min-h-11">
                <input type="checkbox" data-confirm-import checked={importConfirmed}
                  onChange={(event) => setImportConfirmed(event.target.checked)} />
                Je confirme remplacer les fichiers existants par ce catalogue.
              </label>
            </Callout>
          )}

          {receipt && (
            <ReceiptBanner receipt={receipt} busy={busy} onClose={() => setReceipt(null)}
              onUndo={() => { if (receipt.kind === "applied") void undoReplace(receipt.done.undo_token, receipt.from) }} />
          )}

          {panel("providers", (
            <ProvidersScreen
              providers={providers} models={models} state={state} busy={busy} open={openProvider} setOpen={setOpenProvider}
              replace={editProviders} replaceModels={editModels} notify={notify} onSignedOut={onSignedOut} onCredentials={adoptCredentials}
              tests={tests} testing={testing} runTest={(id) => void runTest(id)} recordTest={recordTest}
              redirectConfirmed={redirectConfirmed} confirmRedirect={setRedirectConfirmed}
              problems={problems.providers} fieldErrors={fieldErrors}
              showModels={(id) => { setModelFilter(id); setSelectedModel(null); go("models") }}
              onAdd={(draft) => {
                editProviders([...providers, draft])
                setOpenProvider(providers.length)
              }}
            />
          ))}
          {panel("models", (
            <ModelsScreen
              models={models} providers={providers} state={state} busy={busy} selected={selectedModel} setSelected={setSelectedModel} sizing={sizing}
              replace={editModels} onReplace={setReplacing} acceptCapabilities={(alias, accepted) => void acceptCapabilities(alias, accepted)} problems={problems.models} filter={modelFilter} setFilter={setModelFilter} notify={notify} onSignedOut={onSignedOut}
              goRoles={() => go("roles")} goProviders={() => go("providers")}
              onAdd={() => {
                const provider = modelFilter || providers[0]?.id.trim() || ""
                editModels([...models, { provider, model: "", api: "chat", enabled: true }])
                setSelectedModel(models.length)
              }}
            />
          ))}
          {panel("roles", (
            <RolesScreen
              state={state} agents={agents} layers={layers} defaultAgent={defaultAgent} workflowDecision={workflowDecision}
              replaceAgents={editAgents} replaceLayers={editLayers} replaceDefault={editDefaultAgent} replaceWorkflowDecision={editWorkflowDecision}
              goModels={() => go("models")}
              busy={busy} onReplace={setReplacing} goRoles={() => go("roles")} onSignedOut={onSignedOut}
              declareDecision={(use, provider, model) => void declareDecision(use, provider, model)}
              declareBlocked={catalogueDirty
                ? "Des modifications non enregistrées dans Fournisseurs ou Modèles : enregistrez-les ou annulez-les d’abord."
                : assignmentsDirty ? "Des modifications non enregistrées dans Rôles : enregistrez-les ou annulez-les d’abord." : null}
            />
          ))}
          {panel("secrets", <SecretsScreen onSignedOut={onSignedOut} notify={notify} />)}
          {/* Read again at each visit: a card answered meanwhile may have saved a rule. */}
          {screen === "rights" && <RightsScreen onSignedOut={onSignedOut} notify={notify} />}
          {panel("mcp", <McpScreen onSignedOut={onSignedOut} notify={notify} goSecrets={() => go("secrets")} />)}
          {panel("acp", <AcpScreen onSignedOut={onSignedOut} notify={notify} />)}
          {/* Mounted only while shown: leaving the screen forgets the link it displays. */}
          {screen === "devices" && <DevicesScreen onSignedOut={onSignedOut} />}
          {/* The same for a password half typed. */}
          {screen === "sign-in" && <SignInScreen onSignedOut={onSignedOut} />}
          {/* Read at each opening: a removal answered elsewhere adds to it. */}
          {screen === "aside" && <AsideScreen />}
          {panel("settings", <SettingsScreen onSignedOut={onSignedOut} notify={notify} onDirty={setSettingsDirty} />)}
          {panel("updates", <UpdatesScreen onSignedOut={onSignedOut} notify={notify} />)}

          {catalogueDirty && (screen === "providers" || screen === "models") && (
            <SaveBar saving={busy} saveLabel="Enregistrer les fournisseurs et les modèles" discardLabel="Annuler les modifications des fournisseurs et des modèles"
              onSave={() => void saveCatalogue()} onDiscard={() => adopt(state, "catalogue")} data-section="catalogue-save-bar">
              Fournisseurs et modèles : modifications non enregistrées.
            </SaveBar>
          )}
          {assignmentsDirty && screen === "roles" && (
            <SaveBar saving={busy} saveLabel="Enregistrer les rôles" discardLabel="Annuler les modifications des rôles"
              onSave={() => void saveAssignments()} onDiscard={() => adopt(state, "assignments")} data-section="assignments-save-bar">
              Rôles : modifications non enregistrées.
            </SaveBar>
          )}

          {state.last_change && screen !== "aside" && (
            <p className="m-0 text-meta text-muted-foreground" data-section="admin-last-change">
              Dernière écriture : révision {state.last_change.revision}, {momentFr(state.last_change.at)}.
            </p>
          )}
        </div>
      </div>
      {replacing && (
        <ReplaceDialog key={replacing} alias={replacing} state={state} busy={busy} blocked={assignmentsDirty} onSignedOut={onSignedOut}
          onClose={() => setReplacing(null)} onApply={(to, variant) => replaceModel(replacing, to, variant)} />
      )}
      <Toaster toast={toast} onClose={() => notify(null)} />
    </div>
  )
}
