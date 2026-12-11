import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { createPortal } from "react-dom"
import { QueryClient, QueryClientProvider, useQueryClient } from "@tanstack/react-query"
import {
  ChatLabelsContext, CommandPalette, Composer, ConfirmDialog, EmptySession, HttpError, keys, ModelPicker, PermissionHoldContext, SessionClientContext,
  SessionRows, sessionTitle, Transcript, useSessionChat, useSessionsQuery,
  type ChatLabels, type ClientCommand, type ComposerHandle, type PalettePage, type SessionClient, type SessionListEntry,
} from "@withnav/chat"
import chatStyles from "@withnav/chat-styles?inline"
import bridgeStyles from "./conversation.css?inline"
import { useHashArg } from "../app"
import { assistantSessionClient } from "./conversation-client"

/**
 * The Conversation tab: the owner's conversations with the Coordinator, shown by nav web's own chat (list, new,
 * resume, transcript, composer, model picker, permission and question cards). Only the transport and the available
 * actions differ: the paired cookie instead of nav's bearer, and no agent switch, image, bypass, secret or command.
 * The words naming the agent, its review and the conversations are the assistant's (French); the rest of the chat
 * keeps nav's English for now.
 */
export function EngineConversation({ onSignedOut }: { onSignedOut: () => void }) {
  // One refusal signs the page out once, whichever request saw it first.
  const signedOut = useRef(false)
  const notify = useRef(onSignedOut)
  notify.current = onSignedOut
  const client = useMemo(() => assistantSessionClient(() => {
    if (signedOut.current) return
    signedOut.current = true
    notify.current()
  }), [])
  // A refusal will not get better by asking again; the cache goes with the tab.
  const [queries] = useState(() => new QueryClient({
    defaultOptions: { queries: { refetchOnWindowFocus: true, retry: (count, error) => !(error instanceof HttpError && error.status >= 400 && error.status < 500) && count < 2 } },
  }))
  return (
    <QueryClientProvider client={queries}>
      <SessionClientContext.Provider value={client}>
        <ShadowScope>
          <ChatLabelsContext.Provider value={LABELS}>
            <ConversationChat client={client} />
          </ChatLabelsContext.Provider>
        </ShadowScope>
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

const openConversation = (id: string | null, replace = false) => {
  const hash = id ? `#conversation/${encodeURIComponent(id)}` : "#conversation"
  if (!replace) { location.hash = hash; return }
  history.replaceState(history.state, "", hash)
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}

/** The chat's words for the Coordinator and its conversations. */
const LABELS: ChatLabels = {
  placeholder: "Votre message au coordinateur…  /skill pour une compétence",
  queued: "En file : le coordinateur le lira à la fin de ce tour",
  reviewing: "Relecture automatique en cours…",
  allowedByReview: "Autorisé une fois par la relecture automatique.",
  deniedFollowUp: "Le coordinateur proposera une autre voie.",
  alreadyStarted: "Déjà lancé par la relecture automatique : l’appel a eu lieu une fois.",
  untitled: "Conversation sans titre",
  deleteConversation: "Supprimer la conversation",
}

const TEXT_ONLY = { images: false, agents: false, themes: false, delegate: false, serverCommands: false }

type Overlay = null | "models" | { palette: PalettePage }

function ConversationChat({ client }: { client: SessionClient }) {
  const qc = useQueryClient()
  const id = useHashArg() || null
  const composer = useRef<ComposerHandle>(null)
  const [overlay, setOverlay] = useState<Overlay>(null)
  const [deleting, setDeleting] = useState<SessionListEntry | null>(null)
  const [listOpen, setListOpen] = useState(false)
  const onCreated = useCallback((created: string) => openConversation(created, true), [])
  const chat = useSessionChat(client, id, onCreated)
  const list = useSessionsQuery(client)
  const live = !!chat.summary && !chat.stopped
  const rows = list.data ?? []
  const title = id ? sessionTitle(rows.find((r) => r.id === id)?.title, LABELS.untitled) : "Nouvelle conversation"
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
    else if (name === "new") openConversation(null)
  }

  const remove = async (row: SessionListEntry) => {
    await client.remove(row.id)
    qc.removeQueries({ queryKey: keys.session(row.id), exact: true })
    await qc.invalidateQueries({ queryKey: keys.sessions(client.scope) })
    if (row.id === id) openConversation(null, true)
  }

  const offered = chat.variantsOf(chat.selection.model)
  const variantLabel = chat.selection.variant ?? (offered.length ? "off" : "")
  const modelLabel = chat.selection.model ? `${chat.selection.model}${variantLabel ? ` · ${variantLabel}` : ""}` : "no model"
  const connection = chat.stream.status === "reconnecting" ? "Reconnexion…" : chat.stream.status === "error" ? chat.stream.error ?? "Déconnecté" : null
  const composerDisabled = chat.readOnly ? chat.summary?.resume_disabled_reason ?? "Cette conversation est en lecture seule." : undefined

  return (
    <div className={`wn-chat${listOpen ? " list-open" : ""}`}>
      <nav className="sidebar wn-list" aria-label="Conversations">
        <button type="button" className="new-session" aria-current={!id ? "page" : undefined} onClick={() => openConversation(null)}>+ Nouvelle conversation</button>
        {list.isError && <div className="side-note">Les conversations n’ont pas pu être lues.</div>}
        <SessionRows rows={rows.filter((r) => !r.parent_session_id)} selected={id} onOpen={(open) => openConversation(open)} onDelete={setDeleting} />
      </nav>
      {/* The page's own <main> holds this tab: one main landmark. */}
      <div className="main">
        <header className="wn-head">
          <button type="button" className="icon-btn wn-list-toggle" aria-expanded={listOpen} onClick={() => setListOpen((v) => !v)}>Conversations</button>
          <span className="crumb" title={title}>{title}</span>
          {connection && <span className="conn" role="status">{connection}</span>}
          <button type="button" className="icon-btn" onClick={openSkills} title={live ? "Compétences de cette conversation" : "Les compétences s’affichent quand la conversation est active"}>Compétences</button>
        </header>
        <PermissionHoldContext.Provider value={chat.holdCard}>
          <Transcript
            view={chat.view}
            agent={chat.summary?.agent}
            onAnswer={chat.answerCard}
            onAnswerQuestion={chat.answerQuestion}
            readOnly={chat.readOnly}
            empty={<Empty id={id} loading={chat.stream.status === "connecting"} />}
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
      {deleting && <DeleteConversation row={deleting} onDelete={remove} onClose={() => setDeleting(null)} />}
    </div>
  )
}

function Empty({ id, loading }: { id: string | null; loading: boolean }) {
  if (id) return loading ? <div className="muted" style={{ margin: "auto" }}>Lecture de la conversation…</div> : null
  return (
    <EmptySession title="Nouvelle conversation">
      <div>Le premier message ouvre une conversation avec le coordinateur. Choisissez un modèle ci-dessous avant d’envoyer, ou gardez celui configuré.</div>
    </EmptySession>
  )
}

function DeleteConversation({ row, onDelete, onClose }: { row: SessionListEntry; onDelete: (row: SessionListEntry) => Promise<void>; onClose: () => void }) {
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
    <ConfirmDialog title={`Supprimer « ${sessionTitle(row.title, LABELS.untitled)} »`} icon={null} danger error={error} busy={busy} confirmLabel="Supprimer la conversation" onConfirm={() => void confirm()} onDismiss={onClose}>
      <div>La conversation et ses événements sont supprimés ; une conversation en cours est d’abord arrêtée. C’est définitif.</div>
    </ConfirmDialog>
  )
}
