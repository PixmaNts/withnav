// What a screen around a nav conversation decides, whatever frames it (nav web's page, the VS Code
// panel): what the composer's commands do, and what the composer and the connection line say.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { api } from "../api/client";
import { keys } from "../api/keys";
import { useCommands } from "../api/queries";
import type { ContentBlock } from "../api/types";
import type { PalettePage } from "../components/CommandPalette";
import type { ComposerHandle } from "../components/Composer";
import type { ClientCommand } from "../lib/compose";
import { useChatWords } from "./labels";
import { openPermissions, waitingSecret } from "./reducer";
import type { Chat } from "./useChat";

/** A question a screen asks before going on; `run` is the conversation's run it was asked in. */
export interface Confirmation {
  title: string;
  lead: string;
  label: string;
  confirm: () => void;
  cancel: () => void;
}

const BYPASS = { title: "Enable bypass", lead: "Bypass ordinary permission prompts; protected requests still ask", label: "Enable bypass" };
const PAST_AUTHORISATION = { title: "Send now?", lead: "Sending cancels the pending authorisation request: its call does not run.", label: "Send anyway" };
// A message goes to Nav alone: a subagent's request is its own, and stays.
const PAST_SUBAGENT_AUTHORISATION = { ...PAST_AUTHORISATION, lead: "A subagent's authorisation still waits for your answer. Sending does not answer it." };
const COMPACTING = "Compacting the conversation… Messages you send now are queued until it ends.";
const NEEDS_SESSION = "Send a first message to start the session, then run commands.";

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
    /**
     * The VS Code panel only: asks before sending past an authorisation and before the first bypass
     * of a run (conversation and incarnation), and keeps here the runs already confirmed.
     */
    confirms?: Set<string>;
  },
) {
  const qc = useQueryClient();
  const words = useChatWords();
  const commands = useCommands();
  const toggleAgent = useCallback(() => void chat.switchAgent(chat.agentId === "plan" ? "build" : "plan"), [chat]);

  const run = `${sessionId}:${chat.summary?.incarnation}`;
  const [asking, setAsking] = useState<(Confirmation & { run: string }) | null>(null);
  /** `go` once confirmed; resolves `false` when it is not. */
  const ask = (question: Pick<Confirmation, "title" | "lead" | "label">, go: () => Promise<boolean>) =>
    new Promise<boolean>((resolve) => {
      const close = (answer: boolean | Promise<boolean>) => {
        setAsking(null);
        requestAnimationFrame(() => screen.composer.current?.focus());
        resolve(answer);
      };
      setAsking({ ...question, run, confirm: () => close(go()), cancel: () => close(false) });
    });
  // A question about a run that is over (nav restarted) is withdrawn.
  useEffect(() => { if (asking && asking.run !== run) asking.cancel(); }, [run]);

  /** A conversation is created for a bypass asked before the first message. */
  const createWithBypass = async () => true === (await chat.withErrors(async () => {
    const id = await chat.create();
    await api.setBypass(id, true);
    screen.confirms?.add(`${id}:${(await api.session(id)).incarnation}`);
    return true;
  }));

  const setBypass = (enabled: boolean): Promise<boolean> => {
    const apply = () => chat.setBypass(enabled);
    if (!sessionId && screen.confirms) return enabled ? ask(BYPASS, createWithBypass) : Promise.resolve(true);
    if (chat.bypassReason) { chat.setError(chat.bypassReason); return Promise.resolve(false); }
    if (!enabled || !screen.confirms || screen.confirms.has(run)) return apply();
    return ask(BYPASS, () => { screen.confirms!.add(run); return apply(); });
  };

  const send = (content: ContentBlock[], files?: File[]) => {
    const go = () => chat.send(content, files);
    const waiting = openPermissions(chat.view);
    if (!screen.confirms || !waiting.length) return go();
    return ask(waiting.some((p) => !p.childSessionId) ? PAST_AUTHORISATION : PAST_SUBAGENT_AUTHORISATION, go);
  };

  // An idle compaction answers only once done: the composer is not held meanwhile.
  const [compactingIn, setCompactingIn] = useState<string | null>(null);
  /** The conversation on screen when a late answer arrives. */
  const onScreen = useRef(sessionId);
  onScreen.current = sessionId;
  const compact = (id: string, args: string) => {
    setCompactingIn(id);
    void chat.command("compact", args).then((outcome) => {
      setCompactingIn((now) => (now === id ? null : now));
      // nav web has one composer for all: a line given back there could be run on the other conversation.
      if (outcome?.ok || onScreen.current !== id) return;
      if (outcome) chat.refuse(outcome.error ?? "The command was refused.");
      screen.composer.current?.restore(`/compact ${args}`.trim());
    });
  };

  const draftVariant = (word: string) =>
    chat.setDraft((d) => ({ ...d, variant: word === "inherit" ? undefined : word === "off" ? null : word }));

  const openVariants = (offered: string[], current: string | null) =>
    screen.openPalette({
      title: "Variant",
      placeholder: "Choose a variant…",
      items: [...offered, "off", "inherit"].map((word) => ({
        id: word,
        group: "Variant",
        label: word,
        hint: word === (current ?? "off") ? "current" : "",
        run: () => (sessionId ? void runServer("variant", word) : draftVariant(word)),
      })),
    });

  const openAgents = () =>
    screen.openPalette({
      title: "Agent",
      placeholder: "Choose an agent…",
      empty: "No agent to choose.",
      favorites: "agents",
      items: (chat.agents?.agents ?? [])
        .filter((a) => a.mode === "primary" || a.mode === "all")
        .map((a) => ({ id: a.id, group: "Agent", label: words.agentName(a.id) ?? a.id, description: a.description, hint: a.id === chat.agentId ? "current" : "", run: () => void chat.switchAgent(a.id) })),
    });

  const openHelp = () => {
    const local = Object.entries(words.composer.commandRows)
      .filter(([name]) => screen.openTheme || name !== "theme")
      .map(([name, row]) => ({ name, description: row.description }));
    const server = (commands.data ?? []).filter((c) => !local.some((l) => l.name === c.name));
    screen.openPalette({
      title: "Commands",
      placeholder: "Choose a command…",
      items: [...local, ...server].map((c) => ({ id: c.name, group: "Command", label: `/${c.name}`, description: c.description, run: () => screen.composer.current?.fill(`/${c.name} `) })),
    });
  };

  /** What a command does before the first message: only what the conversation to come is made of. */
  const draftCommand = (name: string, arg: string): boolean => {
    const refuse = (why: string) => { chat.refuse(why); return false; };
    if (name === "help") openHelp();
    else if (name === "agent") {
      if (!chat.agents?.agents.some((a) => a.id === arg && a.mode !== "subagent")) return refuse(`Unknown agent: ${arg}`);
      void chat.switchAgent(arg);
    } else if (name === "model") {
      if (!chat.chatModels.some((m) => m.name === arg)) return refuse(`Unknown model: ${arg}`);
      void chat.pickModel(arg);
    } else if (name === "variant") {
      const offered = chat.variantsOf(chat.selection.model);
      if (!arg) openVariants(offered, chat.selection.variant);
      else if ([...offered, "off", "inherit"].includes(arg)) draftVariant(arg);
      else return refuse(`Unknown variant for this model: ${arg}`);
    } else return refuse(NEEDS_SESSION);
    return true;
  };

  /** Resolves `false` when the command was refused: the composer then keeps the line. */
  const runServer = async (name: string, args: string): Promise<boolean> => {
    const arg = args.trim();
    if (name === "bypass" && (arg === "on" || arg === "off")) return setBypass(arg === "on");
    if (name === "agent" && !arg) {
      openAgents();
      return true;
    }
    if (!sessionId) return draftCommand(name, arg);
    if (name === "compact") {
      compact(sessionId, arg);
      return true;
    }
    const outcome = await chat.command(name, args);
    // A request that failed has said why.
    if (!outcome) return false;
    if (!outcome.ok) {
      chat.refuse(outcome.error ?? "The command was refused.");
      return false;
    }
    if (name === "variant" && !arg) openVariants(outcome.data?.offered ?? [], outcome.data?.variant ?? null);
    return true;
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

  const compacting = (!!sessionId && compactingIn === sessionId) || !!chat.view.compaction;

  return {
    send,
    setBypass,
    confirmation: asking,
    busyLine: compacting ? COMPACTING : null,
    runServer,
    openSkills,
    openAgents,
    clientCommand,
    toggleAgent,
    modelLabel: chat.selection.model ? `${chat.selection.model}${variantLabel ? ` · ${variantLabel}` : ""}` : "no model",
    connection: chat.stream.status === "reconnecting" ? "Reconnecting…" : chat.stream.status === "error" ? chat.stream.error ?? "Disconnected" : null,
    hint: waitingSecret(chat.view) ? "Nav is waiting for the key above… (or write to answer otherwise)" : undefined,
    readOnlyReason: chat.readOnly ? chat.summary?.resume_disabled_reason ?? "This session is read-only." : undefined,
  };
}
