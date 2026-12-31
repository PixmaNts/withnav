// The mark of a conversation, on its tab and on its row of the list: the first that applies.

import { openPermissions, waitingSecret, type SessionView } from "../session/reducer";

export type Status = "waiting" | "error" | "running" | "done";

/** A row no tab holds: nav only says whether it is live. */
export type Mark = Status | "live";

const LABELS: Record<Mark, string> = { waiting: "Waiting for you", error: "Error", running: "Running", done: "Done", live: "Live" };

export function statusOf(view: SessionView, { busy, failed }: { busy: boolean; failed: boolean }): Status {
  const last = view.items.findLast((item) => item.kind === "turn" || item.kind === "captain");
  const turn = last?.kind === "turn" ? last : undefined;
  const asked = turn?.parts.some((part) => part.type === "question" && !part.answer && !part.ignored && !part.secretNote && !part.withdrawn);
  // A pending authorisation counts as running for nav web; here it waits for the Captain.
  if (openPermissions(view).length || waitingSecret(view) || view.pause || asked) return "waiting";
  if (failed || turn?.status === "error") return "error";
  return busy || view.activity === "running" ? "running" : "done";
}

export function Dot({ mark }: { mark: Mark }) {
  return <span className="vsc-dot" data-status={mark} role="img" aria-label={LABELS[mark]} title={LABELS[mark]} />;
}
