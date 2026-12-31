// One conversation: nav web's transcript, composer, model picker and cards, and what links it to the
// editor. The rules of a screen around a conversation are shared with nav web (`useChatScreen`).

import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import { ShieldCheck, ShieldSlash } from "@phosphor-icons/react";
import { createPortal } from "react-dom";
import { HttpError } from "../api/errors";
import { useCommands } from "../api/queries";
import { nextBackoff } from "../api/sse";
import { CommandPalette, type PalettePage } from "../components/CommandPalette";
import { Composer, type ComposerHandle } from "../components/Composer";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ImageProvider, type ShownImage } from "../components/ImageScope";
import { OpenFileContext } from "../components/Markdown";
import { ModelPicker } from "../components/ModelPicker";
import { PermissionBadges } from "../components/PermissionBadges";
import { SecretsMenu } from "../components/SecretCard";
import { CardActionsContext, PermissionFocusContext } from "../components/PermissionCard";
import { EmptySession, Transcript } from "../components/Transcript";
import { SessionClientContext } from "../session/client";
import { useChat } from "../session/useChat";
import { useChatScreen } from "../session/useChatScreen";
import { withLines } from "../session/useSessionChat";
import { readEditorContext } from "../lib/compose";
import { vscode } from "./bridge";
import { statusOf, type Status } from "./status";
import { Subagent } from "./Subagent";

const openFile = (path: string, line?: number) => vscode.postMessage({ type: "openFile", path, ...(line ? { line } : {}) });

const openImage = ({ image }: ShownImage) => vscode.postMessage({ type: "openImage", attachmentId: image.attachment_id, name: image.name });

interface Props {
  workspace: string | null;
  session: string | null;
  /** Counts the restarts of nav since the panel opened. */
  restarts: number;
  /** The agent a new conversation was asked for with. */
  agent?: string;
  /** On screen: the other tabs stay mounted, hidden. */
  shown: boolean;
  /** Where the panel's strip takes the controls of the conversation on screen. */
  aside: HTMLElement | null;
  /** The runs (conversation and incarnation) whose bypass the Captain has already confirmed. */
  confirmed: Set<string>;
  /** The block that says what the editor shows; `attach`: a message takes it along. */
  editor?: string;
  attach: boolean;
  onAttach: (attach: boolean) => void;
  /** To do once this conversation can be asked: a bypass toggle given to the closed panel. */
  bypassAsked: boolean;
  onBypassAsked: () => void;
  /** The subagent shown over this conversation. */
  child?: string;
  onChild: (id?: string) => void;
  onSession: (id: string) => void;
  onNew: (agent?: string) => void;
  /** Nothing to mark on a tab whose conversation does not exist yet. */
  onStatus: (status: Status | null) => void;
  /** Nav has answered about this tab's conversation since its `restarts`th restart. */
  onAnswered: (restarts: number) => void;
}

export function Conversation({ workspace, session, restarts, agent, shown, aside, confirmed, editor, attach, onAttach, bypassAsked, onBypassAsked, child, onChild, onSession, onNew, onStatus, onAnswered }: Props) {
  /** The conversation this page has just created: it is live already. */
  const born = useRef<string | null>(null);
  const created = useCallback((id: string) => {
    born.current = id;
    onSession(id);
  }, [onSession]);
  /** The tab was closed or started anew. */
  const gone = useRef(false);
  useEffect(() => () => { gone.current = true; }, []);
  const abandoned = useCallback(() => gone.current, []);
  const chat = useChat(workspace, session, created, { editor: true, abandoned });
  const commands = useCommands();
  const composer = useRef<ComposerHandle>(null);
  const [overlay, setOverlay] = useState<null | "models" | PalettePage>(null);
  const screen = useChatScreen(chat, session, {
    composer,
    newSession: onNew,
    openModels: () => setOverlay("models"),
    openPalette: setOverlay,
    confirms: confirmed,
  });

  useEffect(() => {
    if (agent) chat.setDraft({ agent, model: null, variant: undefined });
  }, []);

  // A conversation on screen is a live one, after a reload of the window or a restart of nav too.
  // Reading its events again would not do: nav web only resumes a stopped one on the next send, and
  // what it holds of the conversation dates from before. What the whole page asks for is the panel's.
  const [reopened, setReopened] = useState(0);
  useEffect(() => {
    const fresh = born.current === session;
    born.current = null;
    if (!session || fresh) return;
    /** Another conversation took the screen while this one was being reopened. */
    let left = false;
    void (async () => {
      // Nav may answer errors for a moment after it restarts: ask again until it answers or refuses.
      for (let wait = 250; !left; wait = nextBackoff(wait)) {
        try {
          const summary = await api.session(session);
          if (!summary.read_only && !summary.resume_disabled_reason) await chat.client.resume(session);
          await chat.refreshSummary();
          if (left) return;
          onAnswered(restarts);
          chat.setError(null);
          chat.stream.reload();
          setReopened((n) => n + 1);
          return;
        } catch (e) {
          if (left) return;
          chat.setError(e instanceof Error ? e.message : String(e));
          if (e instanceof HttpError && e.status >= 400 && e.status < 500) return onAnswered(restarts);
          await new Promise((resolve) => setTimeout(resolve, wait));
        }
      }
    })();
    return () => { left = true; };
  }, [session, restarts]);

  const failed = (!!chat.error && !chat.refused) || chat.stream.status === "error";
  const status = session || chat.busy || failed ? statusOf(chat.view, { busy: chat.busy, failed }) : null;
  useEffect(() => onStatus(status), [status]);

  // Nav opens files and holds the intent for the conversation the editor says it shows.
  const incarnation = chat.summary?.incarnation;
  useEffect(() => {
    if (shown) vscode.postMessage({ type: "session", id: session, ...(incarnation ? { incarnation } : {}) });
  }, [shown, session, incarnation, reopened]);

  const close = () => {
    setOverlay(null);
    requestAnimationFrame(() => composer.current?.focus());
  };
  useEffect(() => {
    if (!shown) return;
    const onMessage = ({ data }: MessageEvent) => data?.type === "toggleBypass" && !data.opening && void screen.setBypass(!chat.bypass);
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  });
  // Read-only or refused: the reason is said; otherwise wait until nav has the conversation again.
  const taking = !!session && !chat.error && !chat.readOnly && (!chat.summary || chat.stopped);
  useEffect(() => {
    if (!bypassAsked || taking) return;
    onBypassAsked();
    void screen.setBypass(!chat.bypass);
  }, [bypassAsked, taking]);
  const connection = screen.connection ?? commands.error?.message;
  const asked = screen.confirmation;
  /** Before the first message the shield creates the conversation; afterwards it may be unavailable. */
  const shieldOff = session ? chat.bypassReason : undefined;

  return (
    <SessionClientContext.Provider value={chat.client}>
      {/* A card that takes the keyboard would let an Enter typed in the editor allow a call. */}
      <PermissionFocusContext.Provider value={false}>
        <OpenFileContext.Provider value={openFile}>
        <ImageProvider sessionId={session} open={openImage}>
          <div className="vsc-chat">
            {shown && aside && createPortal(
              <>
                {chat.secrets && (
                  <SecretsMenu list={chat.secrets.list} error={chat.secretError} onOpen={chat.refreshSecrets}
                    onRevoke={(name) => void chat.secrets?.revoke(name).catch((e) => chat.setError(e instanceof Error ? e.message : String(e)))} />
                )}
                <PermissionBadges yolo={chat.summary?.yolo} unavailable={chat.summary?.permissions_unavailable} />
                <button type="button" className="icon-btn vsc-shield" aria-pressed={chat.bypass} aria-label={chat.bypass ? "Bypass active" : "Safe mode"} disabled={!!shieldOff}
                  title={shieldOff ?? (chat.bypass ? "Bypass active: ordinary permission prompts are answered for you; protected requests still ask." : "Safe mode: every gated call is reviewed and may ask you.")} onClick={() => void screen.setBypass(!chat.bypass)}>
                  {chat.bypass ? <ShieldSlash size={15} aria-hidden /> : <ShieldCheck size={15} aria-hidden />}
                </button>
              </>,
              aside,
            )}
            {connection && <div className="notice error" role="status">{connection}</div>}
            {/* Kept mounted under a subagent's transcript, out of reach. */}
            <main className="main" inert={!!child}>
              <CardActionsContext.Provider value={chat.cardActions}>
                <Transcript
                  view={chat.view}
                  agent={chat.summary?.agent}
                  onAnswer={chat.answerCard}
                  onAnswerQuestion={chat.answerQuestion}
                  onOpenChild={onChild}
                  onOpenApp={(app) => vscode.postMessage({ type: "openApp", app })}
                  readOnly={chat.readOnly}
                  secrets={chat.secrets}
                  pause={{ onContinue: chat.continuePause, onStop: chat.stop }}
                  empty={
                    <EmptySession title={workspace ? "New session" : "Open a folder"}>
                      <div>{workspace ? "The first message starts a session on this folder." : "WithNav works on the folder open in VS Code."}</div>
                    </EmptySession>
                  }
                />
              </CardActionsContext.Provider>
              <Composer
                ref={composer}
                agent={chat.agentId}
                modelLabel={screen.modelLabel}
                pickerOpen={overlay === "models"}
                running={chat.running}
                disabled={workspace ? screen.readOnlyReason : "Open a folder to start."}
                hint={screen.hint}
                capabilities={{ themes: false }}
                context={chat.view.context}
                serverCommands={commands.data ?? []}
                error={chat.error}
                onOpenModels={() => setOverlay(overlay === "models" ? null : "models")}
                onToggleAgent={screen.toggleAgent}
                onOpenAgents={screen.openAgents}
                notice={editor && (
                  <label className="vsc-context" title="Send what the editor shows with each message">
                    <input type="checkbox" checked={attach} onChange={(e) => onAttach(e.target.checked)} />
                    <span>{readEditorContext(editor).context}</span>
                  </label>
                )}
                onSend={(content, files) => screen.send(attach && editor ? withLines(content, [editor]) : content, files)}
                onServerCommand={screen.runServer}
                busyLine={screen.busyLine}
                completeSlash
                skillRefused={chat.view.skillRefused}
                onClientCommand={screen.clientCommand}
                onStop={() => void chat.stop()}
                onError={chat.refuse}
              />
              {overlay === "models" && <ModelPicker chat={chat} onClose={close} onSwitchAgent={(id) => void chat.switchAgent(id)} />}
            </main>
            {child && session && <Subagent key={child} id={child} parentId={session} parent={chat.view} onBack={() => { onChild(); requestAnimationFrame(() => composer.current?.focus()); }} />}
            {overlay && typeof overlay === "object" && <CommandPalette root={overlay} onClose={close} />}
            {asked && (
              <ConfirmDialog title={asked.title} icon={<ShieldSlash size={16} aria-hidden />} danger busy={false} error={null} confirmLabel={asked.label} onDismiss={asked.cancel} onConfirm={asked.confirm}>
                <p className="confirm-lead">{asked.lead}</p>
              </ConfirmDialog>
            )}
          </div>
        </ImageProvider>
        </OpenFileContext.Provider>
      </PermissionFocusContext.Provider>
    </SessionClientContext.Provider>
  );
}
