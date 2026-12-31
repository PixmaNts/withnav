// nav web's SessionClient: the bearer API of `nav serve`, sessions scoped to one workspace.

import { api } from "../api/client";
import { authHeaders, reportUnauthorized } from "../api/http";
import type { SessionClient } from "./client";

/** `editor`: the sessions it creates have an editor beside them, so nav gets the tools that act on it. */
export function navSessionClient(workspace: string | null, editor = false): SessionClient {
  const ws = () => {
    if (!workspace) throw new Error("Choose a workspace first.");
    return workspace;
  };
  return {
    scope: workspace ?? "",
    list: () => api.sessions(ws()),
    summary: api.session,
    create: (request) => api.create({ workspace: ws(), ...request, ...(editor ? { editor } : {}) }),
    resume: (id) => api.create({ workspace: ws(), resume: id }),
    remove: api.remove,
    models: () => api.models(ws()),
    skills: api.skills,
    context: api.context,
    send: api.send,
    answerQuestion: api.answerQuestion,
    stop: api.stop,
    selectModel: (id, model) => api.command(id, "model", model),
    selectVariant: (id, variant) => api.command(id, "variant", variant ?? "off"),
    answerPermission: api.answerPermission,
    events: (id, lastSeq, signal) => {
      const headers = authHeaders({ accept: "text/event-stream" });
      if (lastSeq !== null) headers.set("last-event-id", String(lastSeq));
      return fetch(`/v1/sessions/${encodeURIComponent(id)}/events`, { headers, signal });
    },
    onUnauthorized: reportUnauthorized,
    bypass: true,
    agents: (sessionId) => api.agents(ws(), sessionId),
    upload: api.upload,
    attachment: api.attachment,
  };
}
