// The chat's server reads through a SessionClient, under the same query keys as nav's own hooks
// (`api/queries.ts`), so both read and invalidate one cache entry per session and list.

import { useQuery } from "@tanstack/react-query";
import { keys } from "../api/keys";
import type { SessionClient } from "./client";

/** The conversations of the client's scope, newest activity first. */
export const useSessionsQuery = (client: SessionClient) =>
  useQuery({ queryKey: keys.sessions(client.scope), queryFn: () => client.list(), enabled: client.scope !== "", refetchInterval: 15_000 });

export const useSummaryQuery = (client: SessionClient, id: string | null) =>
  useQuery({ queryKey: keys.session(id ?? ""), queryFn: () => client.summary(id!), enabled: !!id });

export const useModelsQuery = (client: SessionClient) =>
  useQuery({ queryKey: keys.models(client.scope), queryFn: () => client.models(), enabled: client.scope !== "", staleTime: 5 * 60_000 });

/** The agents a session may run as; only a client that offers agents reads them. */
export const useAgentsQuery = (client: SessionClient, id: string | null) =>
  useQuery({
    queryKey: keys.agents(client.scope, id),
    queryFn: () => client.agents!(id ?? undefined),
    enabled: client.scope !== "" && !!client.agents,
  });

/** The context gauge of a live session; `context.updated` is live-only, so a reopened stream lacks it. */
export const useContextQuery = (client: SessionClient, id: string | null, live: boolean) =>
  useQuery({ queryKey: keys.context(id ?? ""), queryFn: () => client.context(id!), enabled: !!id && live, retry: false });

/**
 * The skills a message may name. Read only while the conversation is live: on a stopped one the
 * read would need a resume, and browsing history must never wake a conversation.
 */
export const useSkillsQuery = (client: SessionClient, id: string | null, live: boolean) =>
  useQuery({ queryKey: keys.skills(id ?? ""), queryFn: () => client.skills(id!), enabled: !!id && live, retry: false });
