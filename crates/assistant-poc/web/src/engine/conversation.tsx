import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { createPortal } from "react-dom"
import { QueryClient, QueryClientProvider, useQueryClient } from "@tanstack/react-query"
import {
  ChatLabelsContext, CommandPalette, Composer, ConfirmDialog, EmptySession, HttpError, keys, ModelPicker, PermissionHoldContext, SessionClientContext,
  SessionRows, sessionTitle, Transcript, useSessionChat, useSessionsQuery,
  type ChatLabels, type ClientCommand, type ComposerHandle, type Envelope, type PalettePage, type SessionClient, type SessionListEntry,
} from "@withnav/chat"
import chatStyles from "@withnav/chat-styles?inline"
import bridgeStyles from "./conversation.css?inline"
import { readArg, useHashArg } from "../app"
import { assistantSessionClient, listPersonas, personaTools, type GrantedTool, type PersonaTools } from "./conversation-client"

/**
 * The Conversation tab: the owner's conversations with one persona at a time, shown by nav web's own chat (list, new,
 * resume, transcript, composer, model picker, permission and question cards). The persona picker beside New
 * conversation switches the whole tab to another persona's list, as nav's agent buttons sit beside its chat; unlike
 * nav, a conversation keeps its persona, so picking one never changes an open transcript. Only the transport and the
 * available actions differ: the paired cookie instead of nav's bearer, and no agent switch, image, bypass, secret or
 * command. The words naming the persona, its review and the conversations are the assistant's (French); the rest of
 * the chat keeps nav's English for now.
 */
export function EngineConversation({ onSignedOut }: { onSignedOut: () => void }) {
  // One refusal signs the page out once, whichever request saw it first.
  const signedOut = useRef(false)
  const notify = useRef(onSignedOut)
  notify.current = onSignedOut
  const onUnauthorized = useCallback(() => {
    if (signedOut.current) return
    signedOut.current = true
    notify.current()
  }, [])
  const { persona } = route(useHashArg())
  const [personas, setPersonas] = useState<string[]>([])
  useEffect(() => {
    // Without the list the picker shows the current persona alone; the conversations still work.
    listPersonas(onUnauthorized).then((list) => setPersonas(list.map((p) => p.id)), () => {})
  }, [onUnauthorized])
  return (
    <ShadowScope>
      <PersonaChat key={persona} persona={persona} personas={personas.length ? personas : [persona]} onUnauthorized={onUnauthorized} />
    </ShadowScope>
  )
}

/**
 * One persona's conversations: its own transport and its own query cache, both dropped with their streams when another
 * persona is picked, so nothing of one persona's lists, transcripts or events reaches another's.
 */
function PersonaChat({ persona, personas, onUnauthorized }: { persona: string; personas: string[]; onUnauthorized: () => void }) {
  const client = useMemo(() => assistantSessionClient(persona, onUnauthorized), [persona, onUnauthorized])
  // A refusal will not get better by asking again; the cache goes with the persona.
  const [queries] = useState(() => new QueryClient({
    defaultOptions: { queries: { refetchOnWindowFocus: true, retry: (count, error) => !(error instanceof HttpError && error.status >= 400 && error.status < 500) && count < 2 } },
  }))
  const labels = useMemo(() => labelsFor(persona), [persona])
  return (
    <QueryClientProvider client={queries}>
      <SessionClientContext.Provider value={client}>
        <ChatLabelsContext.Provider value={labels}>
          <ConversationChat client={client} persona={persona} personas={personas} labels={labels} onUnauthorized={onUnauthorized} />
        </ChatLabelsContext.Provider>
      </SessionClientContext.Provider>
    </QueryClientProvider>
  )
}

/**
 * Renders its children in a shadow root holding nav's stylesheet and the token bridge, so nav's rules and this page's
 * Tailwind base never meet.
 */
function ShadowScope({ children }: { children: ReactNode }) {
  const host = useRef<HTMLDivElement>(null)
  const [root, setRoot] = useState<ShadowRoot | null>(null)
  useLayoutEffect(() => {
    const element = host.current!
    const shadow = element.shadowRoot ?? element.attachShadow({ mode: "open" })
    if (!shadow.querySelector("style")) {
      const style = document.createElement("style")
      style.textContent = `${chatStyles}\n${bridgeStyles}`
      shadow.append(style)
    }
    setRoot(shadow)
  }, [])
  return <div ref={host} data-chat-host="" className="flex min-h-0 flex-1 flex-col">{root && createPortal(children, root)}</div>
}

const DEFAULT_PERSONA = "coordinator"

/** The tab's route: `#conversation/<persona>/<id>`, `#conversation/<persona>` for a new one, `#conversation` for the Coordinator. */
function route(arg: string): { persona: string; id: string | null } {
  const cut = arg.indexOf("/")
  const persona = (cut < 0 ? arg : arg.slice(0, cut)) || DEFAULT_PERSONA
  const id = cut < 0 ? "" : arg.slice(cut + 1)
  return { persona, id: id || null }
}

const openConversation = (persona: string, id: string | null, replace = false) => {
  const hash = `#conversation/${encodeURIComponent(persona)}${id ? `/${encodeURIComponent(id)}` : ""}`
  if (!replace) { location.hash = hash; return }
  history.replaceState(history.state, "", hash)
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}

/** How the tab names each persona; an unknown one by its id. */
const NAMES: Record<string, string> = { coordinator: "Coordinateur", budget: "Budget", ops: "Ops", shopper: "Shopper" }
const nameOf = (persona: string) => NAMES[persona] ?? persona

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
  }
}

const TEXT_ONLY = { images: false, agents: false, themes: false, delegate: false, serverCommands: false }

type Overlay = null | "models" | "tools" | { palette: PalettePage }

type ChatProps = { client: SessionClient; persona: string; personas: string[]; labels: ChatLabels; onUnauthorized: () => void }

function ConversationChat({ client, persona, personas, labels, onUnauthorized }: ChatProps) {
  const qc = useQueryClient()
  const { id } = route(useHashArg())
  const composer = useRef<ComposerHandle>(null)
  const [overlay, setOverlay] = useState<Overlay>(null)
  const [deleting, setDeleting] = useState<SessionListEntry | null>(null)
  const [listOpen, setListOpen] = useState(false)
  // A create answered after the owner picked another persona is stale: this chat is gone, and opening its
  // conversation would take the owner back to the persona they left.
  const current = useRef(true)
  useEffect(() => { current.current = true; return () => { current.current = false } }, [])
  const onCreated = useCallback((created: string) => {
    if (current.current && route(readArg()).persona === persona) openConversation(persona, created, true)
  }, [persona])
  // What the open conversation offers its model changes with an applied MCP refresh, an agent or model switch, a start
  // or a stop: each bumps the revision an open Tools panel reads again on.
  const [toolsRevision, setToolsRevision] = useState(0)
  const onEnvelope = useCallback((envelope: Envelope) => {
    const payload = envelope.payload as { name?: unknown } | null
    if (OFFER_KINDS.has(envelope.kind) || (envelope.kind === "command.result" && payload?.name === "mcp_tools")) setToolsRevision((n) => n + 1)
  }, [])
  const chat = useSessionChat(client, id, onCreated, { onEnvelope })
  const list = useSessionsQuery(client)
  const live = !!chat.summary && !chat.stopped
  const rows = list.data ?? []
  const title = id ? sessionTitle(rows.find((r) => r.id === id)?.title, labels.untitled) : "Nouvelle conversation"
  useEffect(() => { setListOpen(false); setOverlay(null) }, [id])

  const close = useCallback(() => {
    setOverlay(null)
    requestAnimationFrame(() => composer.current?.focus())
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
    else if (name === "new") openConversation(persona, null)
  }

  const remove = async (row: SessionListEntry) => {
    await client.remove(row.id)
    qc.removeQueries({ queryKey: keys.session(row.id), exact: true })
    await qc.invalidateQueries({ queryKey: keys.sessions(client.scope) })
    if (row.id === id) openConversation(persona, null, true)
  }

  const offered = chat.variantsOf(chat.selection.model)
  const variantLabel = chat.selection.variant ?? (offered.length ? "off" : "")
  const modelLabel = chat.selection.model ? `${chat.selection.model}${variantLabel ? ` · ${variantLabel}` : ""}` : "no model"
  const connection = chat.stream.status === "reconnecting" ? "Reconnexion…" : chat.stream.status === "error" ? chat.stream.error ?? "Déconnecté" : null
  const composerDisabled = chat.readOnly ? chat.summary?.resume_disabled_reason ?? "Cette conversation est en lecture seule." : undefined

  return (
    <div className={`wn-chat${listOpen ? " list-open" : ""}`}>
      <nav className="sidebar wn-list" aria-label="Conversations">
        <div className="wn-personas" role="group" aria-label="Persona">
          {personas.map((p) => (
            <button key={p} type="button" className="seg" aria-pressed={p === persona} onClick={() => p !== persona && openConversation(p, null)}
              title={p === persona ? `Les conversations avec ${nameOf(p)}` : `Afficher les conversations avec ${nameOf(p)}`}>
              {nameOf(p)}
            </button>
          ))}
        </div>
        <button type="button" className="new-session" aria-current={!id ? "page" : undefined} onClick={() => openConversation(persona, null)}>+ Nouvelle conversation</button>
        {list.isError && <div className="side-note">Les conversations n’ont pas pu être lues.</div>}
        <SessionRows rows={rows.filter((r) => !r.parent_session_id)} selected={id} onOpen={(open) => openConversation(persona, open)} onDelete={setDeleting} />
      </nav>
      {/* The page's own <main> holds this tab: one main landmark. */}
      <div className="main">
        <header className="wn-head">
          <button type="button" className="icon-btn wn-list-toggle" aria-expanded={listOpen} onClick={() => setListOpen((v) => !v)}>Conversations</button>
          <span className="crumb" title={title}>{title}</span>
          {connection && <span className="conn" role="status">{connection}</span>}
          <button type="button" className="icon-btn" onClick={openSkills} title={live ? "Compétences de cette conversation" : "Les compétences s’affichent quand la conversation est active"}>Compétences</button>
          <button type="button" className="icon-btn" aria-expanded={overlay === "tools"} onClick={() => setOverlay(overlay === "tools" ? null : "tools")} title={`Les outils accordés à ${nameOf(persona)}`}>Outils</button>
        </header>
        {overlay === "tools" && <ToolsPanel persona={persona} conversation={id} revision={`${toolsRevision}:${live}`} onUnauthorized={onUnauthorized} onClose={close} />}
        <PermissionHoldContext.Provider value={chat.holdCard}>
          <Transcript
            view={chat.view}
            agent={chat.summary?.agent}
            onAnswer={chat.answerCard}
            onAnswerQuestion={chat.answerQuestion}
            readOnly={chat.readOnly}
            empty={<Empty id={id} persona={persona} loading={chat.stream.status === "connecting"} />}
          />
        </PermissionHoldContext.Provider>
        <Composer
          ref={composer}
          agent={chat.agentId}
          modelLabel={modelLabel}
          pickerOpen={overlay === "models"}
          running={chat.running}
          disabled={composerDisabled}
          context={chat.view.context}
          serverCommands={[]}
          capabilities={TEXT_ONLY}
          error={chat.error}
          onOpenModels={() => setOverlay(overlay === "models" ? null : "models")}
          onToggleAgent={() => {}}
          onSend={chat.send}
          onServerCommand={async (name, args) => { if (name === "model") await chat.pickModel(args) }}
          onClientCommand={clientCommand}
          onStop={() => void chat.stop()}
          onError={chat.setError}
        />
        {overlay === "models" && <ModelPicker chat={chat} onClose={close} onSwitchAgent={() => {}} />}
      </div>
      {overlay && typeof overlay === "object" && <CommandPalette root={overlay.palette} onClose={close} />}
      {deleting && <DeleteConversation row={deleting} untitled={labels.untitled} onDelete={remove} onClose={() => setDeleting(null)} />}
    </div>
  )
}

function Empty({ id, persona, loading }: { id: string | null; persona: string; loading: boolean }) {
  if (id) return loading ? <div className="muted" style={{ margin: "auto" }}>Lecture de la conversation…</div> : null
  const who = persona === DEFAULT_PERSONA ? "le coordinateur" : nameOf(persona)
  return (
    <EmptySession title="Nouvelle conversation">
      <div>Le premier message ouvre une conversation avec {who}. Choisissez un modèle ci-dessous avant d’envoyer, ou gardez celui configuré.</div>
    </EmptySession>
  )
}

const STATE_FR: Record<string, string> = { ready: "prêt", starting: "démarrage", failed: "en échec", disabled: "désactivé", not_declared: "non déclaré" }

/** One granted tool's line: its server, its name there and the server's state, for an MCP grant. */
const toolDetail = (t: GrantedTool) =>
  t.kind === "mcp" ? `${t.server} · ${t.tool} · ${STATE_FR[t.server_state ?? ""] ?? t.server_state ?? ""}` : "outil natif"

/** The events after which the open conversation's offer may differ (besides an `mcp_tools` command result). */
const OFFER_KINDS = new Set(["session.start", "session.end", "model.changed", "session.agent_changed"])

/** What the panel says of the open conversation's offer, when it has no list to show. */
function offerNote(body: PersonaTools): string | null {
  const offer = body.conversation
  if (!offer) return "Aucune conversation ouverte : ouvrez-en une pour voir les outils offerts à son modèle."
  if (!offer.live || !offer.advertised) return "Conversation arrêtée : son modèle ne se voit offrir aucun outil tant qu’elle ne reprend pas."
  if (offer.advertised.length === 0) return "Cette conversation n’offre aucun outil à son modèle."
  return null
}

/**
 * The tools `persona` is granted, as its model names them, read from the server's seed and its MCP servers' state; and
 * for the open conversation, what its model is offered now, read from the running session (a granted server may be
 * down or not list the tool, an agent may narrow it). Opening it wakes nothing: a stopped conversation shows no offer.
 * Nothing here grants or removes a tool, and neither list authorizes a call.
 */
function ToolsPanel({ persona, conversation, revision, onUnauthorized, onClose }: { persona: string; conversation: string | null; revision: string; onUnauthorized: () => void; onClose: () => void }) {
  const [body, setBody] = useState<PersonaTools | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let current = true
    personaTools(persona, onUnauthorized, conversation).then(
      (read) => { if (current) setBody(read) },
      (e) => { if (current) setError(e instanceof Error ? e.message : String(e)) },
    )
    return () => { current = false }
  }, [persona, conversation, revision, onUnauthorized])
  const tools = body?.tools ?? null
  const granted = `Outils accordés à ${nameOf(persona)}`
  const offered = "Offerts par cette conversation"
  const note = body && offerNote(body)
  return (
    <section className="wn-tools" aria-label={`Outils de ${nameOf(persona)}`}>
      <div className="wn-tools-head">
        <h2 className="wn-tools-title">{granted}</h2>
        <button type="button" className="icon-btn" onClick={onClose}>Fermer</button>
      </div>
      {error && <div className="side-note">Les outils n’ont pas pu être lus : {error}</div>}
      {body && <div className="wn-tools-root"><span className="muted">Dossier de travail</span> <code>{body.root}</code></div>}
      {!error && !tools && <div className="muted">Lecture…</div>}
      {tools && tools.length === 0 && <div className="muted">Aucun outil : {nameOf(persona)} répond en texte seulement.</div>}
      {tools && tools.length > 0 && (
        <ul aria-label={granted}>
          {tools.map((t) => <li key={t.name}><code>{t.name}</code><span className="muted">{toolDetail(t)}</span></li>)}
        </ul>
      )}
      {body && (
        <>
          <h3 className="wn-tools-title">{offered}</h3>
          {note && <div className="muted">{note}</div>}
          {!note && (
            <ul aria-label={offered}>
              {body.conversation?.advertised?.map((name) => <li key={name}><code>{name}</code></li>)}
            </ul>
          )}
        </>
      )}
      <div className="muted">En lecture seule : rien ici n’accorde ni ne retire un outil, et chaque appel reste vérifié quand il s’exécute.</div>
    </section>
  )
}

function DeleteConversation({ row, untitled, onDelete, onClose }: { row: SessionListEntry; untitled: string; onDelete: (row: SessionListEntry) => Promise<void>; onClose: () => void }) {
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
      <div>La conversation et ses événements sont supprimés ; une conversation en cours est d’abord arrêtée. C’est définitif.</div>
    </ConfirmDialog>
  )
}
