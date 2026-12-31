// nav web's chat controller: the shared conversation controller (`useSessionChat`) over nav's
// bearer client, plus what only nav offers: bypass, secrets, server commands, agent switches and
// the MCP status the stream carries.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "../api/client";
import { HttpError } from "../api/http";
import { keepMcpStatus, keys } from "../api/queries";
import type { Envelope, McpStatus, SecretView } from "../api/types";
import { navSessionClient } from "./navClient";
import type { SecretScope, SecretTtl } from "./reducer";
import { useSessionChat } from "./useSessionChat";

export type { Draft, Selection } from "./useSessionChat";

export function useChat(workspace: string | null, sessionId: string | null, onCreated: (id: string) => void, { editor = false, abandoned }: { editor?: boolean; abandoned?: () => boolean } = {}) {
  const qc = useQueryClient();
  const client = useMemo(() => navSessionClient(workspace, editor), [workspace, editor]);
  const onEnvelope = useCallback(
    (envelope: Envelope) => {
      // The servers are the service's: the event updates the one shared query.
      if (envelope.kind === "mcp.status" && envelope.payload && Array.isArray(envelope.payload.servers)) {
        keepMcpStatus(qc, envelope.payload as McpStatus);
        // A server that became ready brings its prompts as `/<server>:<prompt>` commands.
        void qc.invalidateQueries({ queryKey: keys.commands });
        return;
      }
      if ((envelope.kind === "session.bypass" || envelope.kind === "session.end") && sessionId) {
        const enabled = envelope.kind === "session.bypass" ? envelope.payload?.enabled : false;
        if (typeof enabled === "boolean") {
          const update = <T extends { bypass_seq?: number }>(old: T): T => (old.bypass_seq ?? -1) < envelope.seq ? { ...old, bypass: enabled, bypass_seq: envelope.seq } : old;
          qc.setQueryData(keys.session(sessionId), (old: import("../api/types").SessionSummary | undefined) => old ? update(old) : old);
          if (workspace) qc.setQueryData(keys.sessions(workspace), (old: import("../api/types").SessionListEntry[] | undefined) => old?.map(row => row.id === sessionId ? update(row) : row));
        }
      }
    },
    [qc, workspace, sessionId],
  );
  const core = useSessionChat(client, sessionId, onCreated, { onEnvelope, abandoned });
  const { stream, view, summary, readOnly, stopped, setError, withErrors, ensureLive, setDraft, agentId } = core;
  // `mcp.status` is live-only: what changed before this subscription is read back once it is live.
  useEffect(() => {
    if (stream.status === "live") {
      void qc.invalidateQueries({ queryKey: keys.mcp });
      void qc.invalidateQueries({ queryKey: keys.commands });
    }
  }, [stream.status, qc]);
  const [bypassPending, setBypassPending] = useState(false);
  const bypassGuard = useRef(false);

  const bypassReason = !sessionId ? "Send a first message to enable bypass" : readOnly ? "This session is read-only" : stopped ? "Archived sessions cannot change bypass" : !summary ? "Loading session" : bypassPending ? "Updating bypass…" : undefined;
  /** `false`: not done, and the reason is said. */
  const setBypass = useCallback(async (enabled: boolean) => {
    if (bypassReason || bypassGuard.current || !sessionId) return false;
    bypassGuard.current = true;
    setBypassPending(true);
    setError(null);
    try {
      const result = await api.setBypass(sessionId, enabled);
      qc.setQueryData(keys.session(sessionId), (old: typeof summary | undefined) => old && (old.bypass_seq ?? -1) <= result.bypass_seq ? { ...old, bypass: result.enabled, bypass_seq: result.bypass_seq } : old);
      if (workspace) void qc.invalidateQueries({ queryKey: keys.sessions(workspace) });
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    }
    finally { bypassGuard.current = false; setBypassPending(false); }
  }, [bypassReason, sessionId, qc, workspace, setError]);

  /** Runs a server command; switches in a draft only change the draft. */
  const command = useCallback(
    async (name: string, args = "") => {
      if (!sessionId) return undefined;
      return withErrors(async () => {
        await ensureLive();
        return api.command(sessionId, name, args);
      });
    },
    [sessionId, withErrors, ensureLive],
  );

  const switchAgent = useCallback(
    async (id: string) => {
      if (!sessionId) {
        setDraft({ agent: id, model: null, variant: undefined });
        return;
      }
      if (id === agentId) return;
      await command("agent", id);
    },
    [sessionId, agentId, command, setDraft],
  );

  // The conversation's secrets, metadata only. A value passes through `submitSecret` and is
  // never kept: not in this state, not in a query cache, not in storage.
  // The list is tagged with the session it was fetched for and shown only under that session, so the
  // previous conversation's secrets never render under the next one.
  const [secretState, setSecretState] = useState<{ session: string | null; list: SecretView[] | null; error: string | null }>({ session: null, list: null, error: null });
  const secretList = secretState.session === sessionId ? secretState.list : null;
  const secretError = secretState.session === sessionId ? secretState.error : null;
  // Every refresh takes the next ticket and lands only if no later refresh, session change or
  // mutation took one since: an answer that left before them describes an older list.
  const secretTicket = useRef({ session: sessionId, seq: 0 });
  useLayoutEffect(() => {
    secretTicket.current = { session: sessionId, seq: secretTicket.current.seq + 1 };
  }, [sessionId]);
  const refreshSecrets = useCallback(async () => {
    if (!sessionId || readOnly || secretTicket.current.session !== sessionId) return;
    const ticket = ++secretTicket.current.seq;
    const current = () => secretTicket.current.seq === ticket;
    try {
      const list = await api.secrets(sessionId);
      if (current()) setSecretState({ session: sessionId, list, error: null });
    } catch (e) {
      const error = e instanceof Error ? e.message : String(e);
      if (current()) setSecretState((s) => ({ session: sessionId, list: s.session === sessionId ? s.list : null, error }));
    }
  }, [sessionId, readOnly]);
  // A mutation patches the loaded list at once, then a refresh lists the server's truth: a list
  // still loading must not become one holding only the new secret.
  const afterSecretChange = useCallback((patch: (list: SecretView[]) => SecretView[]) => {
    if (!sessionId || secretTicket.current.session !== sessionId) return;
    setSecretState((s) => (s.session === sessionId && s.list ? { ...s, list: patch(s.list) } : s));
    void refreshSecrets();
  }, [sessionId, refreshSecrets]);
  const secretActions = useMemo(() => sessionId && !readOnly ? {
    list: secretList,
    submit: async (requestId: string, body: { name?: string; value: string; ttl: SecretTtl; scope: SecretScope }) => {
      try {
        const answer = await api.submitSecret(sessionId, requestId, body);
        const stored = answer.secret;
        if (stored) afterSecretChange((list) => [...list.filter((s) => s.name !== stored.name), stored]);
        return stored;
      } catch (e) {
        if (e instanceof HttpError && e.reason === "secret_stale") throw new Error("This request is no longer waiting.");
        throw e;
      }
    },
    decline: async (requestId: string) => { await api.declineSecret(sessionId, requestId); },
    revoke: async (name: string) => {
      try { await api.revokeSecret(sessionId, name); }
      catch (e) { if (!(e instanceof HttpError && e.status === 404)) throw e; }
      afterSecretChange((list) => list.filter((s) => s.name !== name));
    },
  } : undefined, [sessionId, readOnly, secretList, afterSecretChange]);

  /** Takes a paused turn up again; nav pauses a root conversation as it does a subagent. */
  const continuePause = useCallback(async () => {
    if (!sessionId) return;
    await withErrors(() => api.continueChild(sessionId, sessionId, view.pause?.token));
  }, [sessionId, view.pause, withErrors]);

  return {
    ...core,
    continuePause,
    secrets: secretActions,
    secretError,
    refreshSecrets,
    bypass: !!sessionId && view.bypass,
    bypassReason,
    bypassPending,
    setBypass,
    command,
    switchAgent,
  };
}

export type Chat = ReturnType<typeof useChat>;
