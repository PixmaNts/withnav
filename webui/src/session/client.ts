// The transport of one product's conversations. The chat (stream, transcript, composer, model
// picker, cards) talks only to a SessionClient; nav web supplies one over its bearer API
// (`navClient.ts`), the assistant one over its paired cookie. What a product does not offer is
// absent, and the chat hides it instead of sending a request the server would refuse.

import { createContext, useContext } from "react";
import type { AgentsBody, CommandOutcome, ContentBlock, ContextSnapshot, ImageRef, ModelEntry, SessionListEntry, SessionSummary, SkillsBody } from "../api/types";
import type { AskAnswer } from "./reducer";

export type PermissionDecision = "allow_once" | "allow_always" | "reject" | "hold";
export interface PermissionBinding {
  callDigest?: string;
  turnId?: string;
}

export interface CreateRequest {
  agent?: string;
  model?: string;
  /** Absent: the model's default variant; null: no variant. */
  variant?: string | null;
}

export interface SessionClient {
  /**
   * What the query keys of this client's lists are scoped by (nav: the workspace). Empty when
   * there is nothing to list yet: list and catalogue queries wait.
   */
  scope: string;
  list(): Promise<SessionListEntry[]>;
  summary(id: string): Promise<SessionSummary>;
  create(request: CreateRequest): Promise<{ session_id: string; actor_state: string }>;
  /** Opens a stopped conversation again, same id. */
  resume(id: string): Promise<unknown>;
  remove(id: string): Promise<void>;
  models(): Promise<{ models: ModelEntry[]; default_agent?: string }>;
  skills(id: string): Promise<SkillsBody>;
  context(id: string): Promise<ContextSnapshot>;
  send(id: string, content: ContentBlock[]): Promise<{ accepted: boolean; actor_state: string; notice?: string }>;
  answerQuestion(id: string, answer: AskAnswer): Promise<unknown>;
  /** "Not now" to the question `questionId`, neither a yes nor a no; absent where the server does not take it. */
  ignoreQuestion?: (id: string, questionId: string) => Promise<unknown>;
  stop(id: string): Promise<unknown>;
  selectModel(id: string, model: string): Promise<CommandOutcome | undefined>;
  /** `null` clears the variant; a word the server reads (`inherit`) passes as is. */
  selectVariant(id: string, variant: string | null): Promise<CommandOutcome | undefined>;
  /**
   * `binding` ties the answer to the `permission.requested` it was given for: another call under
   * the same request, or another turn, is refused as stale. `hold` keeps the card for the owner.
   */
  answerPermission(id: string, requestId: string, decision: PermissionDecision, message?: string, binding?: PermissionBinding): Promise<{ accepted: boolean; held?: boolean }>;
  /** The conversation's event stream from after `lastSeq` (null: everything). */
  events(id: string, lastSeq: number | null, signal: AbortSignal): Promise<Response>;
  /** Told when the server no longer accepts this page. */
  onUnauthorized(): void;
  /** Whether the server has nav's bypass mode; without it the transcript says nothing of bypass. */
  bypass: boolean;
  /** nav only: the agents a session may run as. */
  agents?: (sessionId?: string) => Promise<AgentsBody>;
  /** Stores an image for a message; absent where the server takes none. */
  upload?: (id: string, file: File) => Promise<ImageRef>;
  /**
   * Stores a file that is not an image where the agent can read it, and resolves to the line of
   * the message that names it. Absent: every attached file is sent as an image.
   */
  attachFile?: (id: string, file: File) => Promise<string>;
  /** An image attachment's bytes. */
  attachment?: (id: string, attachmentId: string) => Promise<Blob>;
}

/** The client of the conversations rendered below; the images and a subagent's stream read it. */
export const SessionClientContext = createContext<SessionClient | null>(null);

export function useSessionClient(): SessionClient {
  const client = useContext(SessionClientContext);
  if (!client) throw new Error("No SessionClient is provided above this chat.");
  return client;
}
