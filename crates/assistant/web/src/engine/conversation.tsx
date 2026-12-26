import { ownerZone, dayOf } from "./owner-zone"
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react"
import { createPortal } from "react-dom"
import { QueryClient, QueryClientProvider, useQueryClient } from "@tanstack/react-query"
import { ArrowRightIcon, FlowArrowIcon, ListIcon, PlusIcon, PuzzlePieceIcon, ShieldWarningIcon, SidebarSimpleIcon, SparkleIcon, TrashIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import {
  ChatLabelsContext, CommandPalette, Composer, ConfirmDialog, EmptySession, HttpError, ImageProvider, keys, ModelPicker, PermissionFocusContext, PermissionHoldContext, SessionClientContext,
  sessionTitle, Transcript, useSessionChat, useSessionsQuery,
  type ChatLabels, type ClientCommand, type ComposerHandle, type Envelope, type PalettePage, type SessionClient, type SessionListEntry, type SessionView, type ShownImage,
} from "@withnav/chat"
import chatStyles from "@withnav/chat-styles?inline"
import attachmentStyles from "../styles/conversation-attachments.css?inline"
import bridgeStyles from "./conversation.css?inline"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { setLayout, useLayout } from "./layout"
import { aboutNow, forgetConversation, goThread, setAbout, threadNow, useAbout, useThread, type Slot, type Thread } from "./chat-route"
import { ATTACHMENTS_FR, ImageDialog, useAttachmentNotice, useFolderQuestion, useReaderQuestion, usePreparedImages, useStoredFiles } from "./conversation-attachments"
import { ConversationSearch } from "./conversation-search"
import { adoptDraft, composerDrafts, dropDraft, useDraftKey } from "./drafts"
import { assistantSessionClient, getDefinition, getMemory, listPersonas, personaTools, type DefinitionServer, type PersonaTools } from "./conversation-client"
import type { EngineCard, EngineTask } from "./api"
import { createdIn, delegationsIn, linkedWork, type CardsById, type Delegation, type Linked } from "./linked-work"
import { getCard, type CardChoice } from "./api"
import { CardView, OutcomeLine, answerAndDescribe, type Outcome } from "./cards"
import { MissionDraftItem, MissionDraftSheet, isOpenDraft, missionDraftsIn, missionOutcomeOf, useMissionDraftOutcomes, type ChatMissionDraft, type MissionDraftOutcome, type OfferedDraft } from "./mission-drafts"
import { AcpDraftItem, AcpDraftSheet, acpDraftsIn, type AcpDraft } from "./acp-drafts"
import { McpDraftItem, McpDraftSheet, mcpDraftsIn, type McpDraft } from "./mcp-drafts"
import { SettingsDraftItem, SettingsDraftSheet, settingsDraftsIn, type SettingsDraft } from "./settings-drafts"
import { DraftItem, DraftSheet, draftsIn, type PersonaDraft } from "./persona-drafts"
import { outcomeOf, useDraftOutcomes, type DraftOutcome } from "./proposed-drafts"
import { DEFAULT_PERSONA, PersonaAvatar, colorOf, nameOf } from "./persona"
import { setNames } from "./persona-names"
import { modelHref } from "./admin/shared"
import { taskHref } from "./task-words"
import { Drawings, placed } from "./drawn"
import { useReminders } from "./reminders"
import { NoticeCard, TimerLine } from "./reminder-views"
import { turnFailureFr } from "./turn-failure"
import { unsentIn, withUnsentImages, type UnsentReport } from "./unsent-images"
import { toolsReports, withToolsChanged, type ToolsReport } from "./tools-changed"
import { CHAT_WORDS_FR, permissionReasonFr } from "./chat-words"
import { LearnedLine, LearnedSheet, useLearned } from "./learned"

/** What the last engine read holds, to show the state of the work a conversation created. */
export type EngineWork = { tasks: EngineTask[]; cards: EngineCard[] } | null

/**
 * `slot`: which of the page's two chats this is. `docked`: it is the one beside. `plain`: beside the Conversation
 * screen's own, so the list and the context columns are the other's and open here as sheets. `focused`: the owner is in
 * this chat, the only one a card may take the keyboard in.
 */
type Props = { onSignedOut: () => void; work: EngineWork; reread: () => void; slot: Slot; docked: boolean; plain: boolean; focused: boolean; onWaitingChange?: (count: number) => void }

/** The query caches of the chats on the page: what one changes in a persona's list, the other reads again. */
const caches = new Set<QueryClient>()
function listChanged(own: QueryClient, scope: string) {
  for (const cache of caches) if (cache !== own) void cache.invalidateQueries({ queryKey: keys.sessions(scope) })
}

/**
 * The Conversation tab: the personas and their conversations
 * on the left, one thread in the centre, its context on the right (a sheet each on narrow screens). The thread and the
 * composer are nav web's own chat (transcript, composer, model picker, permission and question cards), kept in a shadow
 * root with nav's stylesheet; everything around them is this page's. A conversation keeps its persona: picking another
 * one switches the list and never changes an open transcript. What nav offers beyond messages, images, skills, models
 * and answers (agent switch, bypass, secrets, commands) is absent here.
 *
 * `docked`: the same screen beside another one. It shows the thread the owner is in
 * (chat-route.ts) rather than the hash's, and picking, starting or deleting a thread there never changes the hash, so
 * the screen beside stays where it is.
 */
export function EngineConversation({ onSignedOut, work, reread, slot, docked, plain, focused, onWaitingChange }: Props) {
  // One refusal signs the page out once, whichever request saw it first.
  const signedOut = useRef(false)
  const notify = useRef(onSignedOut)
  notify.current = onSignedOut
  const onUnauthorized = useCallback(() => {
    if (signedOut.current) return
    signedOut.current = true
    notify.current()
  }, [])
  const { persona, workflow } = useThread(slot)
  const [personas, setPersonas] = useState<string[]>([])
  // Kept here: a result of another persona replaces the chat below, and the owner comes back to the same results.
  const [query, setQuery] = useState("")
  useEffect(() => {
    // Without the list the picker shows the current persona alone; the conversations still work.
    listPersonas(onUnauthorized).then((list) => { setNames(list); setPersonas(list.map((p) => p.id)) }, () => {})
  }, [onUnauthorized])
  return <PersonaChat key={persona} persona={persona} personas={personas.length ? personas : [persona]} onUnauthorized={onUnauthorized} work={work} reread={reread} slot={slot} docked={docked} plain={plain} focused={focused} workflow={workflow} query={query} onQuery={setQuery} onWaitingChange={onWaitingChange} />
}

type ChatProps = { client: SessionClient; persona: string; personas: string[]; labels: ChatLabels; onUnauthorized: () => void; work: EngineWork; reread: () => void; slot: Slot; docked: boolean; plain: boolean; focused: boolean; workflow: string | null; query: string; onQuery: (query: string) => void; folderQuestion: ReactNode; toSize: string | null; composer: RefObject<ComposerHandle | null>; stored: ReturnType<typeof useStoredFiles>; onWaitingChange?: Props["onWaitingChange"] }

/**
 * One persona's conversations: its own transport and its own query cache, both dropped with their streams when another
 * persona is picked, so nothing of one persona's lists, transcripts or events reaches another's.
 */
function PersonaChat({ persona, onUnauthorized, ...rest }: Omit<ChatProps, "client" | "labels" | "folderQuestion" | "toSize" | "composer" | "stored">) {
  const { id } = useThread(rest.slot)
  const folder = useFolderQuestion(persona, id)
  const reader = useReaderQuestion()
  const composer = useRef<ComposerHandle>(null)
  const stored = useStoredFiles(persona, composer, onUnauthorized)
  // The model whose context size the host last asked for: the error leads to that field.
  const [toSize, setToSize] = useState<string | null>(null)
  const client = useMemo(() => assistantSessionClient(persona, onUnauthorized, folder.ask, stored.onStored, setToSize, reader.ask), [persona, onUnauthorized, folder.ask, stored.onStored, reader.ask])
  // A refusal will not get better by asking again; the cache goes with the persona.
  const [queries] = useState(() => new QueryClient({
    defaultOptions: { queries: { refetchOnWindowFocus: true, retry: (count, error) => !(error instanceof HttpError && error.status >= 400 && error.status < 500) && count < 2 } },
  }))
  const labels = useMemo(() => labelsFor(persona), [persona])
  useEffect(() => {
    caches.add(queries)
    return () => { caches.delete(queries) }
  }, [queries])
  return (
    <QueryClientProvider client={queries}>
      <SessionClientContext.Provider value={client}>
        <ChatLabelsContext.Provider value={labels}>
          <ConversationChat client={client} persona={persona} labels={labels} folderQuestion={<>{folder.question}{reader.question}</>} toSize={toSize} composer={composer} stored={stored} onUnauthorized={onUnauthorized} {...rest} />
        </ChatLabelsContext.Provider>
      </SessionClientContext.Provider>
    </QueryClientProvider>
  )
}

/**
 * Renders its children in a shadow root holding nav's stylesheet and the token bridge, so nav's rules and this page's
 * Tailwind base never meet. React context crosses the portal: the chat's hooks still find this persona's client.
 * `outside` keeps this page's own styles: the root shows it where it has a slot for it.
 */
function ShadowScope({ children, outside, style, host }: { children: ReactNode; outside: ReactNode; style?: CSSProperties; host: RefObject<HTMLDivElement | null> }) {
  const [root, setRoot] = useState<ShadowRoot | null>(null)
  useLayoutEffect(() => {
    const element = host.current!
    const shadow = element.shadowRoot ?? element.attachShadow({ mode: "open" })
    if (!shadow.querySelector("style")) {
      const style = document.createElement("style")
      style.textContent = `${chatStyles}\n${bridgeStyles}\n${attachmentStyles}`
      shadow.append(style)
    }
    setRoot(shadow)
  }, [])
  return <div ref={host} data-chat-host="" style={style} className="flex min-h-0 flex-1 flex-col">{outside}{root && createPortal(children, root)}</div>
}

/** The chat's words for a persona and its conversations. */
function labelsFor(persona: string): ChatLabels {
  const coordinator = persona === DEFAULT_PERSONA
  const to = coordinator ? "au coordinateur" : `à ${nameOf(persona)}`
  const who = coordinator ? "le coordinateur" : nameOf(persona)
  const capital = who.charAt(0).toUpperCase() + who.slice(1)
  return {
    placeholder: `Votre message ${to}…  /skill pour une compétence`,
    queued: `En file : ${who} le lira à la fin de ce tour`,
    reviewing: "Relecture automatique en cours…",
    allowedByReview: "Autorisé une fois par la relecture automatique.",
    deniedFollowUp: `${capital} proposera une autre voie.`,
    alreadyStarted: "Déjà lancé par la relecture automatique : l’appel a eu lieu une fois.",
    untitled: "Conversation sans titre",
    deleteConversation: "Supprimer la conversation",
    attachments: ATTACHMENTS_FR,
    words: CHAT_WORDS_FR,
  }
}

const CAPABILITIES = { images: true, files: true, previews: true, camera: true, agents: false, themes: false, delegate: false, serverCommands: false }

type Overlay = null | "models" | { palette: PalettePage }
type SheetSide = null | "threads" | "context"

/** The events after which the open conversation's offer may differ (besides a command result about its tools). */
const OFFER_KINDS = new Set(["session.start", "session.end", "model.changed", "session.agent_changed"])

function ConversationChat({ client, persona, personas, labels, onUnauthorized, work, reread, slot, docked, plain, focused, workflow, query, onQuery, folderQuestion, toSize, composer, stored, onWaitingChange }: ChatProps) {
  const qc = useQueryClient()
  const { id, message, fresh } = useThread(slot)
  const go = useCallback((p: string, to: string | null, replace = false) => goThread({ persona: p, id: to }, { docked, replace }), [docked])
  const host = useRef<HTMLDivElement>(null)
  const [overlay, setOverlay] = useState<Overlay>(null)
  // What the message being written carries besides text, and the image shown full size.
  const [files, setFiles] = useState<File[]>([])
  const images = usePreparedImages()
  const draft = useDraftKey(persona, id, fresh)
  const [image, setImage] = useState<ShownImage | null>(null)
  const [deleting, setDeleting] = useState<SessionListEntry | null>(null)
  const [sheet, setSheet] = useState<SheetSide>(null)
  // The proposal card opened from the context, read again by its id.
  const [cardOpen, setCardOpen] = useState<string | null>(null)
  // The persona draft opened from the context, by the tool call that produced it.
  const [draftOpen, setDraftOpen] = useState<string | null>(null)
  const [missionDraftOpen, setMissionDraftOpen] = useState<string | null>(null)
  // A create answered after the owner picked another persona is stale: this chat is gone, and opening its
  // conversation would take the owner back to the persona they left.
  const current = useRef(true)
  useEffect(() => { current.current = true; return () => { current.current = false } }, [])
  const inDock = useRef(docked)
  inDock.current = docked
  const onCreated = useCallback((created: string) => {
    // `draft` is the one the message was sent from: this callback was taken when it left.
    adoptDraft(persona, created, draft)
    listChanged(qc, `assistant:${persona}`)
    if (!current.current) return
    const thread = threadNow(slot)
    if (thread.persona === persona && thread.id === null && (thread.fresh ?? 0) === (fresh ?? 0)) {
      const about = aboutNow()
      if (about && about.slot === slot && persona === DEFAULT_PERSONA && about.thread === null) setAbout({ ...about, thread: created })
      goThread({ persona, id: created }, { docked: inDock.current, replace: true })
    }
  }, [persona, slot, qc, draft, fresh])
  // What the open conversation offers its model changes with an applied MCP refresh, an agent or model switch, a start
  // or a stop: each bumps the revision the context panel reads the tools again on.
  const [toolsRevision, setToolsRevision] = useState(0)
  // The pictures the open conversation's model was not shown, told in the thread.
  const [unsent, setUnsent] = useState<UnsentReport[]>([])
  useLayoutEffect(() => setUnsent([]), [id])
  // The changes of its tools, told in the thread.
  const [changed, setChanged] = useState<ToolsReport[]>([])
  useLayoutEffect(() => setChanged([]), [id])
  const onEnvelope = useCallback((envelope: Envelope) => {
    const payload = envelope.payload as { name?: unknown } | null
    if (OFFER_KINDS.has(envelope.kind) || (envelope.kind === "command.result" && (payload?.name === "mcp_tools" || payload?.name === "tools_changed"))) setToolsRevision((n) => n + 1)
    setChanged((all) => toolsReports(all, envelope))
    // The other chat lists the same persona's conversations: a finished turn changes their order and title.
    if (envelope.kind === "turn.end") listChanged(qc, client.scope!)
    const report = unsentIn(envelope)
    if (report) setUnsent((all) => (all.some((r) => r.seq === report.seq) ? all : [...all, report]))
  }, [qc, client])
  const chat = useSessionChat(client, id, onCreated, { onEnvelope })
  const thread = useMemo(() => placed(withToolsChanged(withUnsentImages(chat.view, unsent), changed)), [chat.view, unsent, changed])
  const list = useSessionsQuery(client)
  const live = !!chat.summary && !chat.stopped
  const rows = (list.data ?? []).filter((r) => !r.parent_session_id)
  const title = id ? sessionTitle(rows.find((r) => r.id === id)?.title, labels.untitled) : "Nouvelle conversation"
  const tools = usePersonaTools(persona, id, `${toolsRevision}:${live}`, onUnauthorized)
  useEffect(() => { setSheet(null); setOverlay(null); setImage(null) }, [id, message, docked])
  const attachments = useAttachmentNotice({ persona, conversation: id, draft, images, stored, composer, files, model: chat.selection.model, models: chat.chatModels, tools: tools.body, onChooseModel: () => setOverlay("models"), onUnauthorized })

  const close = useCallback(() => {
    setOverlay(null)
    // On a touch screen, focusing the message would open the keyboard over the conversation.
    if (!window.matchMedia?.("(pointer: coarse)").matches) requestAnimationFrame(() => composer.current?.focus())
  }, [])

  /** Skills are read from a live conversation only: listing them on a stopped one would need a resume. */
  const { setError } = chat
  const openSkills = useCallback(() => {
    if (!id) return setError("Les compétences s’affichent une fois la conversation commencée.")
    if (!live) return setError("Cette conversation est arrêtée : envoyez un message pour la reprendre, puis choisissez une compétence.")
    void qc
      .fetchQuery({ queryKey: keys.skills(id), queryFn: () => client.skills(id) })
      .then((body) => setOverlay({
        palette: {
          title: "Compétences",
          placeholder: "Choisir une compétence…",
          empty: body.disabled_reason ?? "Aucune compétence n’est disponible dans cette conversation.",
          items: body.disabled_reason ? [] : body.skills.map((s) => ({ id: s.name, group: "Compétence", label: s.name, description: s.description, run: () => composer.current?.fill(`/skill ${s.name} `) })),
        },
      }))
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
  }, [id, live, qc, client, setError])

  const clientCommand = (name: ClientCommand) => {
    if (name === "model") setOverlay("models")
    else if (name === "skills") openSkills()
    else if (name === "new") go(persona, null)
  }

  const remove = async (row: SessionListEntry) => {
    await client.remove(row.id)
    qc.removeQueries({ queryKey: keys.session(row.id), exact: true })
    await qc.invalidateQueries({ queryKey: keys.sessions(client.scope) })
    stored.forget((s) => s.conversation === row.id)
    dropDraft(persona, row.id)
    listChanged(qc, client.scope!)
    forgetConversation(persona, row.id)
  }

  // The work this conversation created, as its own tool results name it; a new id the last engine read does not hold
  // yet asks for one more read, once.
  const created = useMemo(() => createdIn(chat.view), [chat.view])
  // A proposal answered or expired leaves the pending list: it is read again by its id, once per engine read, so the
  // context says what became of it instead of guessing.
  const [byId, setById] = useState<{ work: EngineWork; cards: CardsById }>({ work: null, cards: {} })
  const missingCards = useMemo(() => created.filter((c) => c.kind === "card" && !work?.cards.some((k) => k.id === c.id)).map((c) => c.id), [created, work])
  useEffect(() => {
    if (!work || missingCards.length === 0) return
    let live = true
    void Promise.all(missingCards.map((id) => getCard(id).then((card) => [id, card] as const, () => null))).then((read) => {
      if (!live) return
      const cards: CardsById = {}
      for (const r of read) if (r) cards[r[0]] = r[1]
      setById({ work, cards })
    })
    return () => { live = false }
  }, [missingCards, work])
  const linked = useMemo(() => linkedWork(created, work?.tasks ?? null, work?.cards ?? null, byId.cards), [created, work, byId])
  // The goals this conversation delegated, each from its own persona_delegate result.
  const delegations = useMemo(() => delegationsIn(chat.view), [chat.view])
  const asked = useRef(new Set<string>())
  useEffect(() => {
    if (!work) return
    // A task missing from the board asks for one more read of it; a card is read by its id above.
    const missing = [
      ...linked.filter((l) => l.kind === "task" && !l.now).map((l) => `task:${l.id}`),
      ...delegations.filter((d) => !work.tasks.some((t) => t.id === d.taskId)).map((d) => `task:${d.taskId}`),
    ].filter((k) => !asked.current.has(k))
    if (missing.length === 0) return
    for (const k of missing) asked.current.add(k)
    reread()
  }, [linked, delegations, work, reread])

  const offered = chat.variantsOf(chat.selection.model)
  const variantLabel = chat.selection.variant ?? (offered.length ? CHAT_WORDS_FR.picker.off : "")
  const modelLabel = chat.selection.model ? `${chat.selection.model}${variantLabel ? ` · ${variantLabel}` : ""}` : "modèle par défaut"
  const connection = chat.stream.status === "reconnecting" ? "Reconnexion…" : chat.stream.status === "error" ? chat.stream.error ?? "Déconnecté" : null
  const composerDisabled = chat.readOnly ? chat.summary?.resume_disabled_reason ?? "Cette conversation est en lecture seule." : undefined
  const waiting = pendingPermissions(chat.view)

  const learned = useLearned(persona, id, work, onUnauthorized)

  const openFound = (thread: Thread) => goThread(thread, { docked })
  const threads = <Threads persona={persona} personas={personas} rows={rows} selected={id} listFailed={list.isError} onDelete={setDeleting} go={go} docked={docked}
    search={<ConversationSearch query={query} onQuery={onQuery} selected={id} onOpen={docked ? openFound : undefined} onUnauthorized={onUnauthorized} />} searching={query.trim() !== ""} />
  // Persona drafts come only from this conversation's successful persona_draft results.
  const drafts = useMemo(() => draftsIn(chat.view), [chat.view])
  const draftOutcomes = useDraftOutcomes()
  const openDrafts = id ? drafts.filter((d) => !outcomeOf(draftOutcomes, id, d.call)) : []
  // Settings drafts come only from this conversation's successful settings_draft results.
  const settingsDrafts = useMemo(() => (id ? settingsDraftsIn(chat.view) : []), [chat.view, id])
  const [settingsOpen, setSettingsOpen] = useState<string | null>(null)
  const settingsOutcome = (d: SettingsDraft) => (id ? outcomeOf(draftOutcomes, id, d.call) : undefined)
  const openSettings = settingsDrafts.find((d) => d.call === settingsOpen)
  // MCP servers prepared come only from this conversation's successful mcp_draft results.
  const mcpDrafts = useMemo(() => (id ? mcpDraftsIn(chat.view) : []), [chat.view, id])
  const [mcpOpen, setMcpOpen] = useState<string | null>(null)
  const mcpOutcome = (d: McpDraft) => (id ? outcomeOf(draftOutcomes, id, d.call) : undefined)
  const openMcp = mcpDrafts.find((d) => d.call === mcpOpen)
  // Outside agents prepared come only from this conversation's successful acp_agent_draft results.
  const acpDrafts = useMemo(() => (id ? acpDraftsIn(chat.view) : []), [chat.view, id])
  const [acpOpen, setAcpOpen] = useState<string | null>(null)
  const acpOutcome = (d: AcpDraft) => (id ? outcomeOf(draftOutcomes, id, d.call) : undefined)
  const openAcp = acpDrafts.find((d) => d.call === acpOpen)
  // Mission drafts come only from this conversation's successful mission_draft results.
  const missionDrafts = useMemo(() => (id ? missionDraftsIn(chat.view) : []), [chat.view, id])
  const missionOutcomes = useMissionDraftOutcomes()
  const missionOutcome = (d: ChatMissionDraft) => (id ? missionOutcomeOf(missionOutcomes, id, d.call) : undefined)
  const openMissionDraft = missionDrafts.find((d): d is OfferedDraft => d.call === missionDraftOpen && !d.declined)
  const reminders = useReminders()
  const waitingCount = waiting.length + openDrafts.length + settingsDrafts.filter((d) => !settingsOutcome(d)).length + mcpDrafts.filter((d) => !mcpOutcome(d)).length + acpDrafts.filter((d) => !acpOutcome(d)).length + missionDrafts.filter((d) => isOpenDraft(d, missionOutcome(d))).length + linked.filter((l) => l.kind === "card" && l.now?.state === "pending").length
    + fromHere(reminders.notices, persona, id).length
  useEffect(() => { onWaitingChange?.(waitingCount) }, [waitingCount, onWaitingChange])
  useEffect(() => () => onWaitingChange?.(0), [onWaitingChange])
  const context = <Context acpDrafts={acpDrafts} acpOutcome={acpOutcome} onOpenAcpDraft={(call) => { setSheet(null); setAcpOpen(call) }} mcpDrafts={mcpDrafts} mcpOutcome={mcpOutcome} onOpenMcpDraft={(call) => { setSheet(null); setMcpOpen(call) }} settingsDrafts={settingsDrafts} settingsOutcome={settingsOutcome} onOpenSettingsDraft={(call) => { setSheet(null); setSettingsOpen(call) }} missionDrafts={missionDrafts} missionOutcome={missionOutcome} onOpenMissionDraft={(call) => { setSheet(null); setMissionDraftOpen(call) }} delegations={delegations} tasks={work?.tasks ?? null} drafts={id ? drafts : []} draftOutcome={(d) => (id ? outcomeOf(draftOutcomes, id, d.call) : undefined)} onOpenDraft={(call) => { setSheet(null); setDraftOpen(call) }} persona={persona} conversation={id} model={chat.selection.model ? modelLabel : null} waiting={waiting} linked={linked} tools={tools} onUnauthorized={onUnauthorized} onOpenCard={(card) => { setSheet(null); setCardOpen(card) }} />
  const about = useAbout()
  const mention = about && about.slot === slot && persona === DEFAULT_PERSONA && id === about.thread ? about : null
  // Gone to another conversation, the line is not kept for a later one.
  useEffect(() => {
    const kept = aboutNow()
    if (kept && kept.slot === slot && !(persona === DEFAULT_PERSONA && id === kept.thread)) setAbout(null)
  }, [persona, id, slot])
  const layout = useLayout()
  // Hidden to leave the room to the conversation, in the dock and on its own screen apart.
  const listShown = !plain && !(docked ? layout.hideDockList : layout.hideFullList)
  const identity = { "--persona-col": colorOf(persona), "--persona-initial": JSON.stringify(nameOf(persona).charAt(0).toUpperCase()), "--persona-name": JSON.stringify(nameOf(persona)) } as CSSProperties

  return (
    <div className="@container flex min-h-0 min-w-0 flex-1" data-chat-mode={docked ? "dock" : "full"}>
      {listShown && <div className={cn("hidden shrink-0 flex-col border-r bg-sidebar/60 @min-[40rem]:flex", docked ? "w-52" : "w-60")}>{threads}</div>}
      <section aria-label={`Conversation avec ${nameOf(persona)}`} className="flex min-h-0 min-w-0 flex-1 flex-col">
        <header className="flex min-h-14 shrink-0 items-center gap-2.5 border-b px-4 py-2 @max-[40rem]:px-2">
          <Button variant="ghost" size="icon" className={cn(!plain && "@min-[40rem]:hidden")} aria-label="Conversations" aria-expanded={sheet === "threads"} onClick={() => setSheet("threads")}>
            <ListIcon aria-hidden />
          </Button>
          {!plain && <Button variant="ghost" size="icon" className="hidden @min-[40rem]:inline-flex" aria-label="Personas et conversations" aria-expanded={listShown} data-action="threads-toggle"
            title={listShown ? "Masquer les personas et les conversations" : "Afficher les personas et les conversations"}
            onClick={() => setLayout(docked ? { hideDockList: listShown } : { hideFullList: listShown })}>
            <SidebarSimpleIcon aria-hidden />
          </Button>}
          <PersonaAvatar persona={persona} />
          <div className="min-w-0 flex-1">
            {/* Docked, the screen beside holds the page's heading: the persona's name is a level below. */}
            {docked
              ? <h2 className="m-0 truncate font-heading text-lead font-semibold leading-tight">{nameOf(persona)}</h2>
              : <h1 className="m-0 truncate font-heading text-lead font-semibold leading-tight">{nameOf(persona)}</h1>}
            <p className="m-0 truncate text-meta text-muted-foreground" title={title}>
              {title}<span className="@max-[40rem]:hidden">{chat.selection.model && <> · <span className="font-mono">{modelLabel}</span></>}</span>
            </p>
          </div>
          {connection && <span role="status" className="text-meta text-warn">{connection}</span>}
          <Button variant="ghost" size="sm" onClick={openSkills} title={live ? "Compétences de cette conversation" : "Les compétences s’affichent quand la conversation est active"}>
            <SparkleIcon aria-hidden /><span className="@max-[40rem]:sr-only">Compétences</span>
          </Button>
          <Button variant="ghost" size="sm" className={cn(!plain && "@min-[55rem]:hidden")} aria-expanded={sheet === "context"} onClick={() => setSheet("context")}>
            <SidebarSimpleIcon aria-hidden className="-scale-x-100" /><span className="@max-[40rem]:sr-only">Contexte</span>
            {waitingCount > 0 && <Badge className="num" data-section="context-count"><span aria-hidden>{waitingCount}</span><span className="sr-only">, {waitingCount} en attente de vous</span></Badge>}
          </Button>
        </header>
        {workflow && <WorkflowPrompt key={`${workflow}:${id ?? ""}`} workflow={workflow} composer={composer} host={host} />}
        {mention && (
          <div role="status" data-section="about-extension" className="flex shrink-0 items-center gap-2 border-b bg-tint/60 px-4 py-2 text-meta @max-[40rem]:px-2">
            <PuzzlePieceIcon aria-hidden className="size-4 shrink-0 text-accent-text" />
            <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">À propos de l’extension « {mention.title} » : votre message le dira au Coordinateur.</span>
            <Button size="icon-sm" variant="ghost" aria-label="Retirer la mention de l’extension" className="pointer-coarse:size-11" onClick={() => setAbout(null)}><XIcon aria-hidden /></Button>
          </div>
        )}
        <ShadowScope style={identity} host={host} outside={id && <Drawings view={chat.view} host={host} persona={persona} conversation={id} />}>
          <div className="wn-chat">
            {/* The page's own <main> holds this tab: one main landmark. */}
            <div className="main">
              <PermissionFocusContext.Provider value={focused}>
              <PermissionHoldContext.Provider value={chat.holdCard}>
                <ImageProvider sessionId={id} open={setImage}>
                <Transcript
                  view={thread}
                  focus={message}
                  agent={chat.summary?.agent}
                  onAnswer={chat.answerCard}
                  onAnswerQuestion={chat.answerQuestion}
                  readOnly={chat.readOnly}
                  empty={<Empty id={id} persona={persona} loading={chat.stream.status === "connecting"} />}
                />
                </ImageProvider>
              </PermissionHoldContext.Provider>
              </PermissionFocusContext.Provider>
              <LearnedLine learned={learned} />
              <Composer
                ref={composer}
                agent={chat.agentId}
                modelLabel={modelLabel}
                pickerOpen={overlay === "models"}
                running={chat.running}
                disabled={composerDisabled}
                context={chat.view.context}
                serverCommands={[]}
                capabilities={CAPABILITIES}
                notice={attachments.notice}
                blocked={attachments.blocked}
                scope={draft}
                drafts={composerDrafts}
                prepareFiles={images.prepare}
                onAttachments={setFiles}
                error={toSize !== null && chat.error?.includes(`« ${toSize} »`)
                  ? <>{chat.error} <a href={modelHref(toSize)}>Indiquer cette taille</a></>
                  : chat.error}
                onOpenModels={() => setOverlay(overlay === "models" ? null : "models")}
                onToggleAgent={() => {}}
                onSend={async (content, carried = []) => {
                  const ok = await chat.send(mention ? mentioned(mention, content) : content, carried)
                  if (ok && mention) setAbout(null)
                  stored.sent(carried, ok)
                  return ok
                }}
                onServerCommand={async (name, args) => { if (name === "model") await chat.pickModel(args) }}
                onClientCommand={clientCommand}
                onStop={() => void chat.stop()}
                onError={chat.setError}
              />
              {overlay === "models" && <ModelPicker chat={chat} onClose={close} onSwitchAgent={() => {}} />}
            </div>
            {overlay && typeof overlay === "object" && <CommandPalette root={overlay.palette} onClose={close} />}
            {folderQuestion}
            {image && <ImageDialog shown={image} onClose={() => setImage(null)} />}
            {deleting && <DeleteConversation row={deleting} root={tools.body?.root ?? null} untitled={labels.untitled} onDelete={remove} onClose={() => setDeleting(null)} />}
          </div>
        </ShadowScope>
      </section>
      {!plain && <aside aria-label="Contexte de la conversation" className="hidden w-64 shrink-0 overflow-auto border-l bg-sidebar/60 @min-[55rem]:block">{context}</aside>}
      {draftOpen && id && drafts.find((d) => d.call === draftOpen) && (
        <DraftSheet draft={drafts.find((d) => d.call === draftOpen)!} conversation={id} onClose={() => setDraftOpen(null)} onUnauthorized={onUnauthorized} />
      )}
      {openSettings && id && (
        <SettingsDraftSheet key={`${id}:${openSettings.call}`} draft={openSettings} conversation={id} onClose={() => setSettingsOpen(null)} onUnauthorized={onUnauthorized} />
      )}
      {openMcp && id && (
        <McpDraftSheet key={`${id}:${openMcp.call}`} draft={openMcp} conversation={id} personas={personas} onClose={() => setMcpOpen(null)} onUnauthorized={onUnauthorized} />
      )}
      {openAcp && id && (
        <AcpDraftSheet key={`${id}:${openAcp.call}`} draft={openAcp} conversation={id} onClose={() => setAcpOpen(null)} onUnauthorized={onUnauthorized} />
      )}
      {openMissionDraft && id && (
        <MissionDraftSheet key={`${id}:${openMissionDraft.call}`} draft={openMissionDraft} conversation={id} personas={personas} onClose={() => setMissionDraftOpen(null)} onSignedOut={onUnauthorized} />
      )}
      <LearnedSheet learned={learned} />
      {cardOpen && <CardSheet id={cardOpen} onClose={() => setCardOpen(null)} reread={reread} onSignedOut={onUnauthorized} />}
      <Sheet open={sheet !== null} onOpenChange={(open) => { if (!open) setSheet(null) }}>
        <SheetContent side={sheet === "threads" ? "left" : "right"} showCloseButton={false} className="w-[min(20rem,88vw)] gap-0 bg-sidebar p-0">
          <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
            <SheetTitle className="font-semibold">{sheet === "threads" ? "Conversations" : "Contexte"}</SheetTitle>
            <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" />}><XIcon aria-hidden /></SheetClose>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col overflow-auto" onClick={(e) => {
            // The dock can survive a link to another screen, so close its context explicitly.
            if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey && e.button === 0 && e.target instanceof Element && e.target.closest('a[href^="#"]')) setSheet(null)
          }}>{sheet === "threads" ? threads : context}</div>
        </SheetContent>
      </Sheet>
    </div>
  )
}

const EXTENSION_ID = /^[a-z][a-z0-9-]{1,39}$/

/**
 * His message with the extension it is about named first. It goes out as his own words, so only the checked id enters
 * it, in Bosco's words: a title is written by the program and could read as an order.
 */
function mentioned<B extends { type: string; text?: string }>(about: { id: string }, content: B[]): B[] {
  if (!EXTENSION_ID.test(about.id)) return content
  const said = `À propos de l’extension « ${about.id} ».`
  const at = content.findIndex((b) => b.type === "text")
  if (at < 0) return [{ type: "text", text: said } as B, ...content]
  return content.map((b, i) => (i === at ? { ...b, text: `${said}\n\n${b.text}` } : b))
}

/** The request a « Change it » link prepares: the workflow by its id, for the owner to finish and send. */
export const workflowDraft = (workflow: string) => `Je voudrais modifier le workflow « ${workflow} » : `

/**
 * Opened from a workflow's « Change it » link (`#conversation/coordinator?workflow=<id>`): says which workflow the
 * conversation is about and prepares the message in the composer, once, only while the composer is empty. Text the
 * owner already typed is never replaced: the prepared words can then be inserted after it by hand. Nothing is sent.
 */
function WorkflowPrompt({ workflow, composer, host }: { workflow: string; composer: RefObject<ComposerHandle | null>; host: RefObject<HTMLDivElement | null> }) {
  const [state, setState] = useState<"pending" | "filled" | "kept" | "dismissed">("pending")
  const typed = () => host.current?.shadowRoot?.querySelector("textarea")?.value ?? ""
  // The composer mounts inside the shadow root a render later: this runs after each render until it is there, once.
  useEffect(() => {
    if (state !== "pending" || !composer.current || !host.current?.shadowRoot?.querySelector("textarea")) return
    if (typed()) { setState("kept"); return }
    composer.current.fill(workflowDraft(workflow))
    setState("filled")
  })
  if (state === "dismissed") return null
  return (
    <div role="status" data-section="workflow-prompt" className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b bg-tint/60 px-4 py-2 text-meta @max-[40rem]:px-2">
      <FlowArrowIcon aria-hidden className="size-4 shrink-0 text-accent-text" />
      <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        À propos du workflow <code className="font-mono">{workflow}</code>.{" "}
        {state === "kept" ? "Votre texte en cours est gardé tel quel." : state === "filled" ? "Le message est préparé ; complétez-le puis envoyez-le vous-même." : "Décrivez le changement souhaité dans votre message."}
      </span>
      {state === "kept" && (
        <Button size="sm" variant="outline" data-action="workflow-insert" onClick={() => { composer.current?.fill(`${typed()}${typed() ? " " : ""}${workflowDraft(workflow)}`); setState("filled") }}>
          Ajouter la référence
        </Button>
      )}
      <Button size="icon-sm" variant="ghost" aria-label="Masquer" data-action="workflow-prompt-dismiss" onClick={() => setState("dismissed")}><XIcon aria-hidden /></Button>
    </div>
  )
}

/** The permission requests of this conversation still waiting on the owner. */
function pendingPermissions(view: SessionView) {
  return Object.values(view.permissions).filter((p) => !p.resolution)
}

const timeFr = (iso: string | undefined) => {
  if (!iso) return ""
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ""
  return dayOf(d) === dayOf(new Date())
    ? d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })
    : d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), day: "numeric", month: "short" })
}

function Caption({ children }: { children: ReactNode }) {
  return <h2 className="m-0 px-2 pt-3 pb-1 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">{children}</h2>
}

/**
 * The search, then the personas and the conversations of the one picked: each persona keeps as many conversations as the
 * owner opens. While the owner searches, the results take the place of both.
 */
function Threads({ persona, personas, rows, selected, listFailed, onDelete, go, docked, search, searching }: { persona: string; personas: string[]; rows: SessionListEntry[]; selected: string | null; listFailed: boolean; onDelete: (row: SessionListEntry) => void; go: (persona: string, id: string | null) => void; docked: boolean; search: ReactNode; searching: boolean }) {
  return (
    <nav aria-label="Conversations" className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-auto p-2">
      {search}
      {!searching && <>
      <Caption>Personas</Caption>
      <div role="group" aria-label="Persona" className="flex flex-col gap-0.5">
        {personas.map((p) => (
          <button key={p} type="button" aria-pressed={p === persona} onClick={() => p !== persona && go(p, null)}
            title={p === persona ? `Les conversations avec ${nameOf(p)}` : `Afficher les conversations avec ${nameOf(p)}`}
            className={cn("flex min-h-10 items-center gap-2.5 rounded-lg border border-transparent px-2 py-1.5 text-left transition-colors hover:bg-foreground/5",
              p === persona && "border-border bg-card shadow-xs hover:bg-card")}>
            <PersonaAvatar persona={p} size="sm" />
            <span className="font-medium">{nameOf(p)}</span>
          </button>
        ))}
      </div>
      <Caption>Avec {nameOf(persona)}</Caption>
      <Button variant={selected ? "outline" : "secondary"} size="sm" className="justify-start" aria-current={!selected ? "page" : undefined} onClick={() => go(persona, null)}>
        <PlusIcon aria-hidden />Nouvelle conversation
      </Button>
      {listFailed && <p className="m-0 px-2 py-1 text-meta text-destructive">Les conversations n’ont pas pu être lues.</p>}
      <ul aria-label={`Conversations avec ${nameOf(persona)}`} className="m-0 mt-1 flex list-none flex-col gap-0.5 p-0">
        {rows.map((r) => {
          const name = sessionTitle(r.title, "Conversation sans titre")
          return (
            <li key={r.id} className="group/row relative">
              <a href={`#conversation/${encodeURIComponent(persona)}/${encodeURIComponent(r.id)}`} aria-current={r.id === selected ? "page" : undefined}
                // Docked, the thread opens in place; a modified click still opens the Conversation screen.
                onClick={(e) => { if (docked && !e.metaKey && !e.ctrlKey && !e.shiftKey && e.button === 0) { e.preventDefault(); go(persona, r.id) } }}
                className={cn("flex min-h-10 flex-col justify-center rounded-lg py-1.5 pr-9 pl-2.5 text-foreground no-underline hover:bg-foreground/5",
                  r.id === selected && "bg-tint hover:bg-tint")}>
                <span className="truncate font-medium">{name}</span>
                <span className="text-meta text-muted-foreground">{timeFr(r.updated_at)}{r.live ? " · active" : " · arrêtée"}</span>
              </a>
              <Button variant="ghost" size="icon-sm" aria-label={`Supprimer la conversation ${name}`} onClick={() => onDelete(r)}
                className="absolute top-1/2 right-1 -translate-y-1/2 text-muted-foreground opacity-60 group-hover/row:opacity-100 focus-visible:opacity-100">
                <TrashIcon aria-hidden />
              </Button>
            </li>
          )
        })}
      </ul>
      </>}
    </nav>
  )
}

const TASK_STATE_FR: Record<string, string> = { todo: "à faire", running: "en cours", waiting: "en attente", blocked: "bloquée", done: "terminée", failure: "échouée", cancelled: "annulée" }
const CARD_STATE_FR: Record<string, string> = { pending: "à décider", approved: "approuvée", refused: "refusée", expired: "expirée", withdrawn: "retirée" }

/** A linked item's state as the last engine read gives it; never guessed when that read does not hold it. */
function linkedState(l: Linked) {
  if (l.kind === "task") return l.now ? `Tâche · ${TASK_STATE_FR[l.now.state] ?? l.now.state}` : "Tâche · état à relire dans Travail"
  if (l.now) return `Carte · ${CARD_STATE_FR[l.now.state] ?? l.now.state}`
  return l.gone ? "Carte · introuvable dans le moteur" : "Carte · état pas encore lu"
}

/**
 * What waits on the owner in this conversation, the work it created, and its persona: read from the conversation's
 * own events, the engine and the persona's tools route, never from a list of examples.
 */
/** This conversation's reminders: set by this persona in this very conversation, never another's. */
function fromHere<T extends { created_by: { kind: string; id?: string }; conversation?: string }>(items: T[], persona: string, conversation: string | null) {
  return conversation ? items.filter((x) => x.created_by.kind === "persona" && x.created_by.id === persona && x.conversation === conversation) : []
}

function Context({ acpDrafts, acpOutcome, onOpenAcpDraft, mcpDrafts, mcpOutcome, onOpenMcpDraft, settingsDrafts, settingsOutcome, onOpenSettingsDraft, missionDrafts, missionOutcome, onOpenMissionDraft, delegations, tasks, drafts, draftOutcome, onOpenDraft, persona, conversation, model, waiting, linked, tools, onUnauthorized, onOpenCard }: { acpDrafts: AcpDraft[]; acpOutcome: (d: AcpDraft) => DraftOutcome | undefined; onOpenAcpDraft: (call: string) => void; mcpDrafts: McpDraft[]; mcpOutcome: (d: McpDraft) => DraftOutcome | undefined; onOpenMcpDraft: (call: string) => void; settingsDrafts: SettingsDraft[]; settingsOutcome: (d: SettingsDraft) => DraftOutcome | undefined; onOpenSettingsDraft: (call: string) => void; missionDrafts: ChatMissionDraft[]; missionOutcome: (d: ChatMissionDraft) => MissionDraftOutcome | undefined; onOpenMissionDraft: (call: string) => void; delegations: Delegation[]; tasks: EngineTask[] | null; drafts: PersonaDraft[]; draftOutcome: (d: PersonaDraft) => DraftOutcome | undefined; onOpenDraft: (call: string) => void; persona: string; conversation: string | null; model: string | null; waiting: ReturnType<typeof pendingPermissions>; linked: Linked[]; tools: ToolsRead; onUnauthorized: () => void; onOpenCard: (id: string) => void }) {
  // Two chats can each show their context: the headings' ids are this one's.
  const uid = useId()
  const cards = linked.filter((l) => l.kind === "card" && l.now?.state === "pending")
  const reminders = useReminders()
  const notices = fromHere(reminders.notices, persona, conversation)
  const timers = fromHere(reminders.timers, persona, conversation).filter((t) => t.state === "active")
  const openDrafts = drafts.filter((d) => !draftOutcome(d))
  const doneDrafts = drafts.filter((d) => draftOutcome(d))
  const openMissions = missionDrafts.filter((d) => isOpenDraft(d, missionOutcome(d)))
  const doneMissions = missionDrafts.filter((d) => !isOpenDraft(d, missionOutcome(d)))
  const openSettings = settingsDrafts.filter((d) => !settingsOutcome(d))
  const doneSettings = settingsDrafts.filter((d) => settingsOutcome(d))
  const openMcps = mcpDrafts.filter((d) => !mcpOutcome(d))
  const doneMcps = mcpDrafts.filter((d) => mcpOutcome(d))
  const openAcps = acpDrafts.filter((d) => !acpOutcome(d))
  const doneAcps = acpDrafts.filter((d) => acpOutcome(d))
  const count = openAcps.length + openMcps.length + waiting.length + cards.length + notices.length + openDrafts.length + openSettings.length + openMissions.length
  return (
    <div className="flex flex-col gap-5 p-3.5 text-meta">
      <section aria-labelledby={`${uid}ctx-wait`} className="flex flex-col gap-1.5">
        <h2 id={`${uid}ctx-wait`} className="m-0 flex items-center gap-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
          En attente de vous{count > 0 && <Badge className="num">{count}</Badge>}
        </h2>
        {count === 0 && <p className="m-0 text-muted-foreground">Rien à répondre dans cette conversation.</p>}
        {waiting.map((p) => (
          <div key={p.requestId} className="flex items-start gap-2 rounded-lg border bg-card p-2.5">
            <ShieldWarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
            <div className="min-w-0"><div className="font-medium">Autorisation : <code className="font-mono">{p.tool}</code></div>
              <div className="text-muted-foreground [overflow-wrap:anywhere]">{p.reason ? permissionReasonFr(p.reason) : "Répondez dans la conversation."}</div></div>
          </div>
        ))}
        {openDrafts.map((d) => <DraftItem key={d.call} draft={d} outcome={undefined} onOpen={() => onOpenDraft(d.call)} />)}
        {openSettings.map((d) => <SettingsDraftItem key={d.call} draft={d} conversation={conversation!} outcome={undefined} onOpen={() => onOpenSettingsDraft(d.call)} />)}
        {openMcps.map((d) => <McpDraftItem key={d.call} draft={d} outcome={undefined} onOpen={() => onOpenMcpDraft(d.call)} />)}
        {openAcps.map((d) => <AcpDraftItem key={d.call} draft={d} outcome={undefined} onOpen={() => onOpenAcpDraft(d.call)} />)}
        {openMissions.map((d) => <MissionDraftItem key={d.call} draft={d} outcome={missionOutcome(d)} onOpen={() => onOpenMissionDraft(d.call)} />)}
        {notices.map((n) => <NoticeCard key={n.id} notice={n} compact showOrigin={false} />)}
        {cards.map((l) => (
          <button key={l.id} type="button" data-action="card-open" data-card-id={l.id} onClick={() => onOpenCard(l.id)}
            className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
            <ShieldWarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
            <div className="min-w-0"><div className="font-medium [overflow-wrap:anywhere]">{l.title}</div><div className="text-muted-foreground">Proposition à décider : ouvrir la carte</div></div>
          </button>
        ))}
      </section>
      {delegations.length > 0 && (
        <section aria-labelledby={`${uid}ctx-delegated`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-delegated`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Délégué depuis ce fil</h2>
          <ul aria-label="Délégué depuis ce fil" className="m-0 flex list-none flex-col gap-1.5 p-0">
            {delegations.map((d) => <li key={d.call}><DelegationItem delegation={d} persona={persona} task={tasks?.find((t) => t.id === d.taskId) ?? null} /></li>)}
          </ul>
          <p className="m-0 text-muted-foreground">Une délégation lance un tour du persona dans sa propre conversation, sans vous ; ce qui demande votre accord la bloque.</p>
        </section>
      )}
      <section aria-labelledby={`${uid}ctx-work`} className="flex flex-col gap-1.5">
        <h2 id={`${uid}ctx-work`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Travail créé ici</h2>
        {linked.length === 0 ? <p className="m-0 text-muted-foreground">Aucune tâche ni proposition créée dans cette conversation.</p> : (
          <ul aria-label="Travail créé dans cette conversation" className="m-0 flex list-none flex-col gap-1.5 p-0">
            {linked.map((l) => (
              <li key={`${l.kind}:${l.id}`}>
                {l.kind === "task" ? (
                  <a href={taskHref(l.id)} className="flex flex-col rounded-lg border bg-card p-2.5 text-foreground no-underline hover:border-foreground/30">
                    <span className="font-medium [overflow-wrap:anywhere]">{l.title}</span>
                    <span className="text-muted-foreground">{linkedState(l)}</span>
                  </a>
                ) : (
                  // A proposal opens its real card, as the engine holds it now, to read and answer it here.
                  <button type="button" data-action="card-open" data-card-id={l.id} onClick={() => onOpenCard(l.id)}
                    className="flex w-full flex-col rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
                    <span className="font-medium [overflow-wrap:anywhere]">{l.title}</span>
                    <span className="text-muted-foreground">{linkedState(l)}</span>
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
        <p className="m-0 text-muted-foreground">Lu dans le moteur : les tâches vivent dans Travail, jamais seulement dans une conversation.</p>
      </section>
      {doneMissions.length > 0 && (
        <section aria-labelledby={`${uid}ctx-mission-drafts`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-mission-drafts`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Missions proposées traitées</h2>
          {doneMissions.map((d) => <MissionDraftItem key={d.call} draft={d} outcome={missionOutcome(d)} onOpen={() => onOpenMissionDraft(d.call)} />)}
        </section>
      )}
      {doneSettings.length > 0 && (
        <section aria-labelledby={`${uid}ctx-settings-drafts`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-settings-drafts`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Réglages proposés traités</h2>
          {doneSettings.map((d) => <SettingsDraftItem key={d.call} draft={d} conversation={conversation!} outcome={settingsOutcome(d)} onOpen={() => onOpenSettingsDraft(d.call)} />)}
        </section>
      )}
      {doneMcps.length > 0 && (
        <section aria-labelledby={`${uid}ctx-mcp-drafts`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-mcp-drafts`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Serveurs MCP proposés traités</h2>
          {doneMcps.map((d) => <McpDraftItem key={d.call} draft={d} outcome={mcpOutcome(d)} onOpen={() => onOpenMcpDraft(d.call)} />)}
        </section>
      )}
      {doneAcps.length > 0 && (
        <section aria-labelledby={`${uid}ctx-acp-drafts`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-acp-drafts`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Agents extérieurs proposés traités</h2>
          {doneAcps.map((d) => <AcpDraftItem key={d.call} draft={d} outcome={acpOutcome(d)} onOpen={() => onOpenAcpDraft(d.call)} />)}
        </section>
      )}
      {doneDrafts.length > 0 && (
        <section aria-labelledby={`${uid}ctx-drafts`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-drafts`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Brouillons de persona traités</h2>
          {doneDrafts.map((d) => <DraftItem key={d.call} draft={d} outcome={draftOutcome(d)} onOpen={() => onOpenDraft(d.call)} />)}
        </section>
      )}
      {timers.length > 0 && (
        <section aria-labelledby={`${uid}ctx-timers`} className="flex flex-col gap-1.5">
          <h2 id={`${uid}ctx-timers`} className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Rappels posés ici</h2>
          <ul aria-label="Rappels posés dans cette conversation" className="m-0 list-none divide-y rounded-lg border bg-card p-0">{timers.map((t) => <TimerLine key={t.id} timer={t} showOrigin={false} />)}</ul>
          <p className="m-0 text-muted-foreground">Un rappel vous prévient ; il ne relance pas la conversation.</p>
        </section>
      )}
      <PersonaSection persona={persona} conversation={conversation} model={model} tools={tools} onUnauthorized={onUnauthorized} />
    </div>
  )
}

type ToolsRead = { body: PersonaTools | null; error: string | null }

/**
 * The tools `persona` is granted, as its model names them, and for the open conversation what its model is offered
 * now, read again on every revision. Reading wakes nothing: a stopped conversation shows no offer.
 */
function usePersonaTools(persona: string, conversation: string | null, revision: string, onUnauthorized: () => void): ToolsRead {
  const [read, setRead] = useState<ToolsRead>({ body: null, error: null })
  useEffect(() => {
    let current = true
    personaTools(persona, onUnauthorized, conversation).then(
      (body) => { if (current) setRead({ body, error: null }) },
      (e) => { if (current) setRead((r) => ({ ...r, error: e instanceof Error ? e.message : String(e) })) },
    )
    return () => { current = false }
  }, [persona, conversation, revision, onUnauthorized])
  return read
}

/**
 * How many tools `persona` is granted, as Personas counts them: one per native or MCP tool, and for a server granted
 * whole each tool it has, in every state of the conversation. Those come from the definition, which lists what each
 * server offers; for a server it cannot reach, from the live conversation's offer (the names under `mcp__<server>__`)
 * when that names some. A server whose tools are known nowhere counts as one and makes the count a lower bound.
 */
export function countTools(body: PersonaTools, servers: DefinitionServer[] | null): { n: number; atLeast: boolean } {
  const live = body.conversation?.live ? body.conversation.advertised : null
  let n = 0, atLeast = false
  for (const t of body.tools) {
    if (t.kind !== "mcp_server") { n++; continue }
    const advertised = live?.filter((a) => a.startsWith(`${t.name}__`)).length || null
    const offered = servers?.find((x) => x.id === t.server)?.offered?.length ?? advertised
    if (offered === null) { n++; atLeast = true } else n += offered
  }
  return { n, atLeast }
}

/** The definition's MCP servers, read once per grants read and only when a server is granted whole. */
function useWholeServers(persona: string, body: PersonaTools | null, onUnauthorized: () => void): DefinitionServer[] | null | "reading" {
  const needed = !!body && body.tools.some((t) => t.kind === "mcp_server")
  const [servers, setServers] = useState<{ for: PersonaTools; list: DefinitionServer[] | null } | null>(null)
  useEffect(() => {
    if (!needed || !body) return
    let live = true
    getDefinition(persona, onUnauthorized).then(
      (v) => { if (live) setServers({ for: body, list: v.mcp?.servers ?? null }) },
      () => { if (live) setServers({ for: body, list: null }) },
    )
    return () => { live = false }
  }, [needed, body, persona, onUnauthorized])
  if (!needed) return null
  return servers?.for === body ? servers.list : "reading"
}

/** The persona of the thread: model, folder and tools, read-only; nothing here grants or removes a tool. */
/**
 * What the persona's memory holds, in a few words: on or off and how many facts, never their text. Read again when the
 * persona or the open conversation changes; an unreadable memory says so.
 */
function useMemorySummary(persona: string, conversation: string | null, onUnauthorized: () => void): string | null {
  const [summary, setSummary] = useState<string | null>(null)
  useEffect(() => {
    let live = true
    setSummary(null)
    getMemory(persona, onUnauthorized).then(
      (m) => {
        if (!live) return
        const n = m.facts.length
        const s = n > 1 ? "s" : ""
        setSummary(m.enabled
          ? n === 0 ? "activée, aucun fait propre" : `activée · ${n} fait${s}, lu${s} quand une conversation est construite (les 50 plus récents)`
          : n === 0 ? "désactivée" : `désactivée · ${n} fait${s} gardé${s}, lu${s} par aucune conversation`)
      },
      (e) => { if (live) setSummary(e instanceof HttpError && e.reason === "memory_unavailable" ? "indisponible" : e instanceof HttpError && e.status === 403 ? null : "illisible") },
    )
    return () => { live = false }
  }, [persona, conversation, onUnauthorized])
  return summary
}

function PersonaSection({ persona, conversation, model, tools, onUnauthorized }: { persona: string; conversation: string | null; model: string | null; tools: ToolsRead; onUnauthorized: () => void }) {
  const { body, error } = tools
  const memory = useMemorySummary(persona, conversation, onUnauthorized)
  const servers = useWholeServers(persona, body, onUnauthorized)
  const count = body && servers !== "reading" ? countTools(body, servers) : null
  return (
    <section aria-label={`Persona ${nameOf(persona)}`} className="flex flex-col gap-2">
      <h2 className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Persona</h2>
      <dl className="m-0 flex flex-col gap-1">
        <dt className="text-muted-foreground">Modèle</dt><dd className="m-0 mb-1 font-mono [overflow-wrap:anywhere]">{model ?? "choisi à l’envoi"}</dd>
        <dt className="text-muted-foreground">Dossier de travail</dt><dd className="m-0 mb-1 font-mono [overflow-wrap:anywhere]">{body?.root ?? "…"}</dd>
        {/* Label and count on one line: a 72px / 1fr row. */}
        <div className="mb-1 grid grid-cols-[72px_minmax(0,1fr)] items-baseline gap-x-2" data-section="tools-row">
        <dt className="text-muted-foreground">Outils</dt>
        <dd className="m-0 [overflow-wrap:anywhere]" data-section="tools-summary">
          {count ? (
            <a href={`#personas/${encodeURIComponent(persona)}/outils`} data-action="persona-tools" className="text-info no-underline hover:underline"
              aria-label={`${toolsFr(count)} : voir les droits de ${nameOf(persona)} dans Personas`}>
              {toolsFr(count)}
            </a>
          ) : error ? <span className="text-destructive">illisibles</span> : <span className="text-muted-foreground">…</span>}
        </dd>
        </div>
        {memory && <><dt className="text-muted-foreground">Mémoire</dt><dd className="m-0" data-section="memory-summary">{memory}</dd></>}
      </dl>
      {memory?.startsWith("activée ·") && <p className="m-0 text-muted-foreground">Cette conversation garde la mémoire qu’elle avait à sa construction.</p>}
      <a href={`#personas/${encodeURIComponent(persona)}`} className="inline-flex items-center gap-1 self-start text-info no-underline hover:underline">
        Modifier {nameOf(persona)} dans Personas<ArrowRightIcon aria-hidden className="size-3.5" />
      </a>
    </section>
  )
}

/** « aucun outil », « 1 outil », « 17 outils », « au moins 3 outils ». */
const toolsFr = ({ n, atLeast }: { n: number; atLeast: boolean }) =>
  `${atLeast ? "au moins " : ""}${n === 0 ? "aucun outil" : `${n} outil${n > 1 ? "s" : ""}`}`

function Empty({ id, persona, loading }: { id: string | null; persona: string; loading: boolean }) {
  if (id) return loading ? <div className="muted" style={{ margin: "auto" }}>Lecture de la conversation…</div> : null
  const who = persona === DEFAULT_PERSONA ? "le coordinateur" : nameOf(persona)
  return (
    <EmptySession title="Nouvelle conversation">
      <div>Le premier message ouvre une conversation avec {who}. Choisissez un modèle ci-dessous avant d’envoyer, ou gardez celui configuré.</div>
    </EmptySession>
  )
}

function DeleteConversation({ row, root, untitled, onDelete, onClose }: { row: SessionListEntry; root: string | null; untitled: string; onDelete: (row: SessionListEntry) => Promise<void>; onClose: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const confirm = async () => {
    setBusy(true)
    setError(null)
    try {
      await onDelete(row)
      onClose()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
      setBusy(false)
    }
  }
  return (
    <ConfirmDialog title={`Supprimer « ${sessionTitle(row.title, untitled)} »`} icon={null} danger error={error} busy={busy} confirmLabel="Supprimer la conversation" onConfirm={() => void confirm()} onDismiss={onClose}>
      <div>La conversation et ses événements sont supprimés ; une conversation en cours est d’abord arrêtée. Ses images le sont avec elle. C’est définitif.</div>
      <div>Ce que Bosco y a appris de vous reste dans sa mémoire, sans vos mots ni le lien vers cette conversation.</div>
      <div>Les fichiers que vous y avez joints ne sont pas supprimés : ils restent dans {root ? <code>{root.replace(/\/$/, "")}/pieces-jointes/</code> : <>le dossier du persona, sous <code>pieces-jointes/</code></>}.</div>
    </ConfirmDialog>
  )
}

type CardRead = { status: "loading" } | { status: "ready"; card: EngineCard } | { status: "missing" } | { status: "error"; error: string }

/**
 * One proposal's card, opened from the conversation that made it: read by its id when it opens and again after an
 * answer, so it is always the engine's card as it is now. Answering it here is the same flow as in Aujourd'hui, which is
 * read again afterwards; nothing is answered on opening.
 */
function CardSheet({ id, onClose, reread, onSignedOut }: { id: string; onClose: () => void; reread: () => void; onSignedOut: () => void }) {
  const [read, setRead] = useState<CardRead>({ status: "loading" })
  const [outcome, setOutcome] = useState<Outcome | null>(null)
  const load = useCallback(async () => {
    try {
      const card = await getCard(id)
      setRead(card ? { status: "ready", card } : { status: "missing" })
    } catch (e) {
      setRead({ status: "error", error: e instanceof Error ? e.message : String(e) })
    }
  }, [id])
  useEffect(() => { void load() }, [load])
  const answer = async (card: EngineCard, choice: CardChoice) => {
    const done = await answerAndDescribe(card, choice, onSignedOut)
    if (done) setOutcome(done)
    reread()
    await load()
  }
  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="card-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">Proposition</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" data-action="card-close" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <div className="flex flex-col gap-3 p-4">
          {outcome && <OutcomeLine outcome={outcome} />}
          {read.status === "loading" && <p className="m-0 text-muted-foreground">Lecture de la carte…</p>}
          {read.status === "missing" && <p className="m-0 text-muted-foreground">Le moteur n’a plus cette carte : elle ne peut être ni lue ni réglée.</p>}
          {read.status === "error" && (
            <div role="alert" className="flex flex-col items-start gap-2 text-destructive">
              <p className="m-0 [overflow-wrap:anywhere]">Carte illisible : {read.error}. Son état n’est pas connu.</p>
              <Button size="sm" variant="outline" onClick={() => void load()}>Relire</Button>
            </div>
          )}
          {read.status === "ready" && <CardView card={read.card} onAnswer={answer} />}
          <p className="m-0 text-meta text-muted-foreground">La même carte est dans Aujourd’hui ; y répondre ici ou là revient au même, une seule fois.</p>
        </div>
      </SheetContent>
    </Sheet>
  )
}

const DELEGATION_STATE_FR: Record<string, string> = { running: "en cours", done: "terminée", blocked: "bloquée", failure: "échouée", cancelled: "annulée", unrecorded: "fin non enregistrée", todo: "à faire", waiting: "en attente" }

/**
 * One delegation, from its call's result and, when the board holds it, the task as it is now: who ran it, on which
 * model, how it ended, a short answer or reason, and links to the exact task and the persona's conversation. The
 * answer is the persona's text, shown as an observation. Opening the conversation only shows it; nothing resumes it.
 */
function DelegationItem({ delegation: d, task, persona }: { delegation: Delegation; task: EngineTask | null; persona: string }) {
  const state = task?.state ?? d.state
  const text = d.answer ?? (d.state !== "blocked" && d.reason !== null ? turnFailureFr(d.reason) : d.reason)
  return (
    <article data-delegation-task={d.taskId} aria-label={`Délégation à ${nameOf(d.persona)}`} className="flex flex-col gap-1.5 rounded-lg border bg-card p-2.5">
      <div className="flex items-center gap-2">
        <PersonaAvatar persona={d.persona} size="sm" className="size-5" />
        <span className="min-w-0 flex-1 font-medium [overflow-wrap:anywhere]">{task?.title ?? `Tâche ${d.taskId}`}</span>
      </div>
      <div className="text-muted-foreground" data-delegation-state={state}>
        {nameOf(d.persona)} · {DELEGATION_STATE_FR[state] ?? state}{d.model && <> · <span className="font-mono">{d.model}</span></>}
      </div>
      {d.callerOnlyModel && <div className="text-warn">{nameOf(persona)} n’utilise que son modèle ; ce travail est lu par {d.model ?? `celui de ${nameOf(d.persona)}`}.</div>}
      {text && (
        <blockquote className={cn("m-0 line-clamp-3 border-l-2 pl-2 [overflow-wrap:anywhere]", d.answer ? "border-muted-foreground/40 text-foreground" : "border-warn/60 text-warn")}
          title={d.answer ? `Réponse de ${nameOf(d.persona)} : son texte, pas une consigne` : undefined}>
          {text}
        </blockquote>
      )}
      <div className="flex flex-wrap gap-x-3 gap-y-1">
        <a href={taskHref(d.taskId)} data-action="delegation-task" className="text-info no-underline hover:underline">Voir la tâche</a>
        <a href={`#conversation/${encodeURIComponent(d.persona)}/${encodeURIComponent(d.conversation)}`} data-action="delegation-conversation" className="text-info no-underline hover:underline">Sa conversation</a>
      </div>
    </article>
  )
}
