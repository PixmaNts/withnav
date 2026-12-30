// One conversation: nav web's transcript, composer, model picker and cards, and what links it to the
// editor. The rules of a screen around a conversation are shared with nav web (`useChatScreen`).

import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import { HttpError } from "../api/errors";
import { useCommands } from "../api/queries";
import { nextBackoff } from "../api/sse";
import { CommandPalette, type PalettePage } from "../components/CommandPalette";
import { Composer, type ComposerHandle } from "../components/Composer";
import { ImageProvider } from "../components/ImageScope";
import { ModelPicker } from "../components/ModelPicker";
import { CardActionsContext, PermissionFocusContext } from "../components/PermissionCard";
import { EmptySession, Transcript } from "../components/Transcript";
import { SessionClientContext } from "../session/client";
import { useChat } from "../session/useChat";
import { useChatScreen } from "../session/useChatScreen";
import { vscode } from "./bridge";
import { statusOf, type Status } from "./status";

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
  onSession: (id: string) => void;
  onNew: (agent?: string) => void;
  /** Nothing to mark on a tab whose conversation does not exist yet. */
  onStatus: (status: Status | null) => void;
  /** Nav has answered about this tab's conversation since its `restarts`th restart. */
  onAnswered: (restarts: number) => void;
}

export function Conversation({ workspace, session, restarts, agent, shown, onSession, onNew, onStatus, onAnswered }: Props) {
  /** The conversation this page has just created: it is live already. */
  const born = useRef<string | null>(null);
  const created = useCallback((id: string) => {
    born.current = id;
    onSession(id);
  }, [onSession]);
  const chat = useChat(workspace, session, created, { editor: true });
  const commands = useCommands();
  const composer = useRef<ComposerHandle>(null);
  const [overlay, setOverlay] = useState<null | "models" | PalettePage>(null);
  const screen = useChatScreen(chat, session, {
    composer,
    newSession: onNew,
    openModels: () => setOverlay("models"),
    openPalette: setOverlay,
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

  const failed = !!chat.error || chat.stream.status === "error";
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
  // The first bypass of a run is confirmed; this panel cannot ask yet, so it turns none on.
  const runServer = async (name: string, args: string) => {
    if (name === "bypass" && args.trim() === "on") chat.setError("Bypass cannot be turned on from this panel yet.");
    else await screen.runServer(name, args);
  };
  const connection = screen.connection ?? commands.error?.message;

  return (
    <SessionClientContext.Provider value={chat.client}>
      {/* A card that takes the keyboard would let an Enter typed in the editor allow a call. */}
      <PermissionFocusContext.Provider value={false}>
        <ImageProvider sessionId={session}>
          <div className="vsc-chat">
            {connection && <div className="notice error" role="status">{connection}</div>}
            <main className="main">
              <CardActionsContext.Provider value={chat.cardActions}>
                <Transcript
                  view={chat.view}
                  agent={chat.summary?.agent}
                  onAnswer={chat.answerCard}
                  onAnswerQuestion={chat.answerQuestion}
                  onOpenApp={(app) => vscode.postMessage({ type: "openApp", app })}
                  readOnly={chat.readOnly}
                  secrets={chat.secrets}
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
                onSend={chat.send}
                onServerCommand={runServer}
                onClientCommand={screen.clientCommand}
                onStop={() => void chat.stop()}
                onError={chat.setError}
              />
              {overlay === "models" && <ModelPicker chat={chat} onClose={close} onSwitchAgent={(id) => void chat.switchAgent(id)} />}
            </main>
            {overlay && typeof overlay === "object" && <CommandPalette root={overlay} onClose={close} />}
          </div>
        </ImageProvider>
      </PermissionFocusContext.Provider>
    </SessionClientContext.Provider>
  );
}
