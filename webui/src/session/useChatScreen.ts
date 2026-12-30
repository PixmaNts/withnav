// What a screen around a nav conversation decides, whatever frames it (nav web's page, the VS Code
// panel): what the composer's commands do, and what the composer and the connection line say.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, type RefObject } from "react";
import { api } from "../api/client";
import { keys } from "../api/keys";
import type { PalettePage } from "../components/CommandPalette";
import type { ComposerHandle } from "../components/Composer";
import type { ClientCommand } from "../lib/compose";
import { waitingSecret } from "./reducer";
import type { Chat } from "./useChat";

export function useChatScreen(
  chat: Chat,
  sessionId: string | null,
  screen: {
    composer: RefObject<ComposerHandle | null>;
    /** Puts a draft on screen; `agent` is the one `/new <agent>` named, for a screen that keeps no draft across. */
    newSession: (agent?: string) => void;
    openModels: () => void;
    openPalette: (page: PalettePage) => void;
    /** nav web only: the VS Code panel follows the editor's theme. */
    openTheme?: () => void;
  },
) {
  const qc = useQueryClient();
  const toggleAgent = useCallback(() => void chat.switchAgent(chat.agentId === "plan" ? "build" : "plan"), [chat]);

  const runServer = async (name: string, args: string) => {
    if (name === "bypass" && ["on", "off"].includes(args.trim())) {
      if (chat.bypassReason) { chat.setError(chat.bypassReason); return; }
      await chat.setBypass(args.trim() === "on");
      return;
    }
    if (!sessionId) {
      chat.setError("Send a first message to start the session, then run commands.");
      return;
    }
    await chat.command(name, args);
  };

  const openSkills = useCallback(() => {
    if (!sessionId) {
      chat.setError("Skills are listed once the session has started.");
      return;
    }
    void qc
      .fetchQuery({ queryKey: keys.skills(sessionId), queryFn: () => api.skills(sessionId) })
      .then((body) =>
        screen.openPalette({
          title: "Skills",
          placeholder: "Choose a skill…",
          empty: body.disabled_reason ?? "No skill is available to this session.",
          items: body.disabled_reason ? [] : body.skills.map((s) => ({ id: s.name, group: "Skill", label: s.name, description: s.description, run: () => screen.composer.current?.fill(`/skill ${s.name} `) })),
        }),
      )
      .catch((e) => chat.setError(e instanceof Error ? e.message : String(e)));
  }, [sessionId, qc, chat]);

  const clientCommand = (name: ClientCommand, args: string) => {
    if (name === "model") screen.openModels();
    else if (name === "theme") screen.openTheme?.();
    else if (name === "skills") openSkills();
    else if (name === "new") {
      // The agent goes into the draft: a switch here would be the one of the conversation left behind.
      if (args) chat.setDraft({ agent: args, model: null, variant: undefined });
      screen.newSession(args || undefined);
    }
  };

  // A settled secret in the history needs the server's list for its last characters and state.
  const storedSecrets = useMemo(() => chat.view.items.reduce((n, item) => n + (item.kind === "turn" ? item.parts.filter((p) => p.type === "question" && p.secretNote?.outcome === "stored").length : 0), 0), [chat.view.items]);
  const { refreshSecrets } = chat;
  useEffect(() => { if (storedSecrets) void refreshSecrets(); }, [storedSecrets, refreshSecrets]);

  // No variant reads "off" where the model offers some (the word `/variant` takes), else nothing.
  const offered = chat.variantsOf(chat.selection.model);
  const variantLabel = chat.selection.variant ?? (offered.length ? "off" : "");

  return {
    runServer,
    openSkills,
    clientCommand,
    toggleAgent,
    modelLabel: chat.selection.model ? `${chat.selection.model}${variantLabel ? ` · ${variantLabel}` : ""}` : "no model",
    connection: chat.stream.status === "reconnecting" ? "Reconnecting…" : chat.stream.status === "error" ? chat.stream.error ?? "Disconnected" : null,
    hint: waitingSecret(chat.view) ? "Nav is waiting for the key above… (or write to answer otherwise)" : undefined,
    readOnlyReason: chat.readOnly ? chat.summary?.resume_disabled_reason ?? "This session is read-only." : undefined,
  };
}
