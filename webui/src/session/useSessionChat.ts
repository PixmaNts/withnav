// The controller of one conversation, whatever the product: its stream, its server summary, the
// draft selection and the actions every chat offers (send, stop, model and variant, answers).
// A route with no session id is a draft: agent, model and variant are kept locally and sent with
// the create request when the first message goes out. nav's own actions (bypass, secrets,
// commands, agents) are added by `useChat`.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useState } from "react";
import { HttpError, permissionAnswerError } from "../api/errors";
import { keys } from "../api/keys";
import type { AgentEntry, ContentBlock, Envelope, ModelEntry } from "../api/types";
import { useChatLabels, useChatWords } from "./labels";
import { useAgentsQuery, useModelsQuery, useSummaryQuery } from "./chatQueries";
import type { PermissionDecision, SessionClient } from "./client";
import type { AskAnswer } from "./reducer";
import { isRasterImage, uploadImages } from "./uploads";
import { useSessionStream } from "./useSessionStream";

export interface Draft {
  agent: string | null;
  model: string | null;
  /** undefined = the model's default variant; null = no variant. */
  variant: string | null | undefined;
}

export interface Selection {
  agent: string;
  model: string | null;
  variant: string | null;
}

/** `content` with `lines` after its text, which they become when there is none. */
export function withLines(content: ContentBlock[], lines: string[]): ContentBlock[] {
  if (!lines.length) return content;
  const joined = lines.join("\n");
  const at = content.findIndex((block) => block.type === "text");
  if (at < 0) return [{ type: "text", text: joined }, ...content];
  return content.map((block, i) => (i === at && block.type === "text" ? { ...block, text: `${block.text}\n\n${joined}` } : block));
}

/** A refused upload says nothing of which image it was: name it, and tell `refused` when the image is why. */
const named = (file: File, refused: (message: string) => void) => (error: unknown): never => {
  if (error instanceof HttpError) {
    error.message = `${file.name || "image"}: ${error.message}`;
    if (error.status >= 400 && error.status < 500) refused(error.message);
  }
  throw error;
};

export function useSessionChat(
  client: SessionClient,
  sessionId: string | null,
  onCreated: (id: string) => void,
  /** `abandoned`: the screen that wrote the first message is gone before its conversation exists. */
  options: { onEnvelope?: (envelope: Envelope) => void; abandoned?: () => boolean } = {},
) {
  const words = useChatWords();
  const qc = useQueryClient();
  const scope = client.scope;
  const summary = useSummaryQuery(client, sessionId);
  const stopped = summary.data?.actor_state === "stopped";
  const { onEnvelope: extra, abandoned } = options;
  const onEnvelope = useCallback(
    (envelope: Envelope) => {
      extra?.(envelope);
      if (envelope.kind === "model.changed" || envelope.kind === "session.agent_changed") {
        if (scope) void qc.invalidateQueries({ queryKey: ["agents", scope] });
      }
      if (envelope.kind === "session.end" && sessionId) {
        void qc.invalidateQueries({ queryKey: keys.session(sessionId) });
        if (scope) void qc.invalidateQueries({ queryKey: keys.sessions(scope) });
      }
      if (envelope.kind === "turn.end" && scope) void qc.invalidateQueries({ queryKey: keys.sessions(scope) });
      if ((envelope.kind === "subagent.spawned" || envelope.kind === "subagent.done") && scope) void qc.invalidateQueries({ queryKey: keys.sessions(scope) });
    },
    [qc, scope, sessionId, extra],
  );
  const stream = useSessionStream(sessionId, { client, ready: !!summary.data, once: stopped, bypass: summary.data?.bypass, bypassSeq: summary.data?.bypass_seq, onEnvelope });
  const agents = useAgentsQuery(client, sessionId);
  const models = useModelsQuery(client);
  const [draft, setDraft] = useState<Draft>({ agent: null, model: null, variant: undefined });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** The last error that was about what had been written or attached, not about the conversation. */
  const [refused, setRefused] = useState<string | null>(null);
  const refuse = useCallback((message: string | null) => {
    setRefused(message);
    setError(message);
  }, []);

  const defaultAgent = agents.data?.default_agent ?? models.data?.default_agent ?? "build";
  const { view, status: streamStatus, seeContext, expire } = stream;
  // `context.updated` is live only: each time the stream connects, what it missed is read back.
  useEffect(() => {
    if (streamStatus !== "live" || !sessionId || stopped) return;
    void client.context(sessionId).then((context) => seeContext(sessionId, context), () => {});
  }, [streamStatus, sessionId, stopped, client, seeContext]);
  const agentId = sessionId ? view.agent ?? summary.data?.agent ?? defaultAgent : draft.agent ?? defaultAgent;
  const agentEntry: AgentEntry | undefined = agents.data?.agents.find((a) => a.id === agentId);
  const chatModels: ModelEntry[] = useMemo(
    () => (models.data?.models ?? []).filter((m) => m.api === "chat" && m.enabled !== false),
    [models.data],
  );

  const selection: Selection = useMemo(() => {
    if (sessionId) {
      if (view.model !== null) return { agent: agentId, model: view.model, variant: view.variant };
      return { agent: agentId, model: summary.data?.model ?? null, variant: summary.data?.variant ?? null };
    }
    const base = agentEntry?.effective;
    const model = draft.model ?? base?.model ?? null;
    let variant: string | null;
    if (draft.variant !== undefined) variant = draft.variant;
    else if (draft.model) variant = chatModels.find((m) => m.name === draft.model)?.default_variant ?? null;
    else variant = base?.variant ?? null;
    return { agent: agentId, model, variant };
  }, [sessionId, view.model, view.variant, agentId, summary.data, agentEntry, draft, chatModels]);

  const readOnly = !!summary.data?.read_only || !!summary.data?.resume_disabled_reason;
  const running = view.activity === "running";

  const refreshSummary = useCallback(async () => {
    if (!sessionId) return;
    await qc.invalidateQueries({ queryKey: keys.session(sessionId) });
    await qc.refetchQueries({ queryKey: keys.session(sessionId) });
  }, [qc, sessionId]);

  /** A stopped conversation is resumed (same id) before it takes input. */
  const ensureLive = useCallback(async (): Promise<string | null> => {
    if (!sessionId || !scope) return null;
    const state = qc.getQueryData<{ actor_state: string }>(keys.session(sessionId))?.actor_state;
    if (state === "stopped") {
      await client.resume(sessionId);
      await refreshSummary();
    }
    return sessionId;
  }, [qc, sessionId, scope, client, refreshSummary]);

  const withErrors = useCallback(async <T,>(work: () => Promise<T>): Promise<T | undefined> => {
    setError(null);
    try {
      return await work();
    } catch (e) {
      if (e instanceof HttpError && e.reason === "resume_required" && sessionId && scope) {
        try {
          await client.resume(sessionId);
          await refreshSummary();
          return await work();
        } catch (again) {
          setError(again instanceof Error ? again.message : String(again));
          return undefined;
        }
      }
      setError(e instanceof Error ? e.message : String(e));
      return undefined;
    }
  }, [sessionId, scope, client, refreshSummary]);

  /** The conversation the draft is for, made now: by its first message, or by what needs one to exist. */
  const create = useCallback(async () => {
    const created = await client.create({
      ...(draft.agent ? { agent: draft.agent } : {}),
      ...(draft.model ? { model: draft.model } : {}),
      ...(draft.variant !== undefined ? { variant: draft.variant } : {}),
    });
    setDraft({ agent: null, model: null, variant: undefined });
    onCreated(created.session_id);
    return created.session_id;
  }, [client, draft, onCreated]);

  const send = useCallback(
    async (content: ContentBlock[], files: File[] = []): Promise<boolean> => {
      if (!scope) return false;
      setBusy(true);
      const ok = await withErrors(async () => {
        const { upload, attachFile } = client;
        const documents = attachFile ? files.filter((f) => !isRasterImage(f)) : [];
        const pictures = files.filter((f) => !documents.includes(f));
        if (pictures.length && !upload) throw new Error(words.composer.imagesRefused);
        let id = sessionId;
        if (!id) id = await create();
        else await ensureLive();
        // A retry after a failed send reuses the uploads that succeeded instead of filling the quota.
        // The files go first and one at a time: storing one may ask the owner a question.
        const lines = attachFile ? await uploadImages(id, documents, async (session, file) => ({ attachment_id: await attachFile(session, file) }), 1) : [];
        const images: ContentBlock[] = upload ? (await uploadImages(id, pictures, (session, file) => upload(session, file).catch(named(file, setRefused)))).map((attachmentId) => ({ type: "image", attachment_id: attachmentId })) : [];
        // Given up while its first message created the conversation: nothing is said in it.
        if (!sessionId && abandoned?.()) return false;
        await client.send(id, [...withLines(content, lines), ...images]);
        void qc.invalidateQueries({ queryKey: keys.sessions(scope) });
        return true;
      });
      setBusy(false);
      return ok === true;
    },
    [scope, client, sessionId, create, withErrors, ensureLive, abandoned, qc, words],
  );

  const stop = useCallback(async () => {
    if (!sessionId) return;
    await withErrors(() => client.stop(sessionId));
    await refreshSummary();
  }, [sessionId, client, withErrors, refreshSummary]);

  /** A selection change on the conversation, resumed first when it is stopped. */
  const select = useCallback(
    (change: (id: string) => Promise<import("../api/types").CommandOutcome | undefined>) => {
      if (!sessionId) return Promise.resolve(undefined);
      return withErrors(async () => {
        await ensureLive();
        return change(sessionId);
      });
    },
    [sessionId, withErrors, ensureLive],
  );

  const variantsOf = useCallback((name: string | null) => chatModels.find((m) => m.name === name)?.variants ?? [], [chatModels]);

  /** Moves the active agent to `name`, keeping the variant when the new model offers it. */
  const pickModel = useCallback(
    async (name: string) => {
      const keep = selection.variant;
      const offered = variantsOf(name);
      if (!sessionId) {
        setDraft((d) => ({ ...d, agent: d.agent ?? agentId, model: name, variant: keep && offered.includes(keep) ? keep : undefined }));
        return;
      }
      if (name === selection.model) return;
      const result = await select((id) => client.selectModel(id, name));
      if (result?.ok && result.data?.applies === "now" && keep && offered.includes(keep) && result.data?.variant !== keep) await select((id) => client.selectVariant(id, keep));
    },
    [sessionId, selection, variantsOf, select, client, agentId],
  );

  const pickVariant = useCallback(
    async (variant: string | null) => {
      if (!sessionId) {
        setDraft((d) => ({ ...d, agent: d.agent ?? agentId, model: d.model ?? selection.model, variant }));
        return;
      }
      if (variant === selection.variant) return;
      await select((id) => client.selectVariant(id, variant));
    },
    [sessionId, selection, select, client, agentId],
  );

  /** Puts the active agent back on its configured model and variant. */
  const backToConfig = useCallback(async () => {
    const assigned = agentEntry?.assignment;
    if (!sessionId) {
      setDraft((d) => ({ ...d, model: null, variant: undefined }));
      return;
    }
    if (!assigned) return;
    if (assigned.model !== selection.model) {
      const result = await select((id) => client.selectModel(id, assigned.model));
      if (!result?.ok) return;
    }
    const word = assigned.variant_source === "model_default" ? "inherit" : assigned.variant ?? "off";
    await select((id) => client.selectVariant(id, word));
  }, [agentEntry, sessionId, selection.model, select, client]);

  // An answer is bound to the call and turn the card shows; "hold" stops the parallel review.
  const permissions = view.permissions;
  const labels = useChatLabels();
  // An answer may resume a conversation that was not running: its stream is then read again.
  const answered = useCallback(async () => {
    if (stopped) await refreshSummary();
  }, [stopped, refreshSummary]);
  const answerCard = useCallback(
    async (requestId: string, decision: PermissionDecision, message?: string) => {
      if (!sessionId) return;
      const perm = permissions[requestId];
      try {
        await client.answerPermission(sessionId, requestId, decision, message, { callDigest: perm?.callDigest, turnId: perm?.turnId });
      } catch (e) {
        // Settled elsewhere, and its event may never come: the card must not go on waiting.
        if (e instanceof HttpError && e.reason === "permission_stale") expire(requestId);
        throw permissionAnswerError(e, labels);
      }
      await answered();
    },
    [sessionId, permissions, client, labels, answered, expire],
  );
  const cardActions = useMemo(() => {
    const ignore = client.ignoreQuestion;
    return {
      hold: (requestId: string) => answerCard(requestId, "hold"),
      ignore: ignore && (async (questionId: string) => {
        if (!sessionId || readOnly) return;
        await ignore(sessionId, questionId).catch((e) => { throw permissionAnswerError(e, labels); });
        await answered();
      }),
    };
  }, [client, sessionId, readOnly, labels, answerCard, answered]);

  const answerQuestion = useCallback(
    async (answer: AskAnswer) => {
      if (!sessionId || readOnly) throw new Error(words.composer.readOnly);
      await client.answerQuestion(sessionId, answer);
      await answered();
    },
    [sessionId, readOnly, client, words, answered],
  );

  return {
    client,
    summary: summary.data ?? null,
    summaryError: summary.error,
    stream,
    view,
    agents: agents.data ?? null,
    chatModels,
    defaultAgent,
    agentId,
    agentEntry,
    selection,
    draft,
    setDraft,
    readOnly,
    stopped,
    running,
    busy,
    error,
    setError,
    refuse,
    refused: !!error && error === refused,
    withErrors,
    ensureLive,
    refreshSummary,
    create,
    send,
    stop,
    pickModel,
    pickVariant,
    backToConfig,
    variantsOf,
    answerCard,
    cardActions,
    answerQuestion,
  };
}

export type SessionChat = ReturnType<typeof useSessionChat>;
