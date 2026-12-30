import { FilePlus, PencilSimple, ShieldCheck, Terminal } from "@phosphor-icons/react";
import { createContext, useContext, useState } from "react";
import { ELIDED, type Permission, type PermissionReview } from "../session/reducer";
import { useChatLabels, useChatWords } from "../session/labels";
import type { ChatWords } from "../session/words";
import { useSessionStream } from "../session/useSessionStream";

type Decision = "allow_once" | "allow_always" | "reject";

/**
 * What a permission or question card offers besides its answers: "Hold for me" (stops the parallel
 * review and keeps the card) and, where the server takes it, "Ignore". A context, not a prop, so
 * the conversation view that renders a card does not have to know either exists.
 */
export const CardActionsContext = createContext<{
  hold: (requestId: string) => Promise<void>;
  ignore?: (questionId: string) => Promise<void>;
} | null>(null);

/**
 * Whether a card that appears may take the keyboard. A product showing two chats at once turns it off in the one the
 * user is not in.
 */
export const PermissionFocusContext = createContext(true);

/** What the call would do, as the Captain reviews it: path and content, or the command. */
function preview(perm: Permission, words: ChatWords["permission"]): { title: string; path?: string; lines: { kind: "add" | "del" | "ctx"; text: string }[]; extra?: string } {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let args: any;
  try {
    args = JSON.parse(perm.arguments);
  } catch {
    return { title: perm.tool, lines: [{ kind: "ctx", text: perm.arguments }], extra: words.shortened };
  }
  const s = (key: string) => (typeof args?.[key] === "string" ? (args[key] as string) : "");
  const lines = (text: string) => text.split("\n");
  switch (perm.tool) {
    case "bash":
      return { title: words.run, lines: [{ kind: "ctx", text: `$ ${s("command")}` }] };
    case "write":
      return { title: words.write, path: s("path"), lines: lines(s("content")).map((text) => ({ kind: "add", text: `+ ${text}` })) };
    case "edit":
      return {
        title: words.edit,
        path: s("path"),
        lines: [...lines(s("old_string")).map((text) => ({ kind: "del" as const, text: `- ${text}` })), ...lines(s("new_string")).map((text) => ({ kind: "add" as const, text: `+ ${text}` }))],
        extra: args.replace_all === true ? words.replaceAll : undefined,
      };
    default:
      // With the host's sentence, the call itself is named under it, its arguments as they are.
      return { title: perm.summary ?? perm.tool, path: perm.summary ? perm.tool : undefined, lines: [{ kind: "ctx", text: JSON.stringify(args, null, 2) }] };
  }
}

function addedLines(perm: Permission): number | null {
  try {
    const args = JSON.parse(perm.arguments);
    if (perm.tool === "write" && typeof args.content === "string") return args.content.split("\n").length;
    if (perm.tool === "edit" && typeof args.new_string === "string") return args.new_string.split("\n").length;
  } catch {
    /* shortened arguments: no count */
  }
  return null;
}

const ICONS = { write: FilePlus, edit: PencilSimple, bash: Terminal } as const;

/** The server supplies the scope and rule shown on the Always answer. */
export function PermissionCard({
  perm,
  onAnswer,
  readOnly,
}: {
  perm: Permission;
  onAnswer: (decision: Decision, message?: string) => Promise<void>;
  readOnly?: boolean;
}) {
  const words = useChatWords().permission;
  const actions = useContext(CardActionsContext);
  const takesFocus = useContext(PermissionFocusContext);
  const [sending, setSending] = useState<Decision | "hold" | "ignore" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const waiting = !perm.resolution;
  // A subagent's long command is cut in this conversation's events; its own hold the response that made the call.
  const child = useSessionStream(waiting && perm.arguments.includes(ELIDED) ? perm.childSessionId ?? null : null);
  const whole = child.view.permissions[perm.requestId]?.arguments;
  const view = preview(whole ? { ...perm, arguments: whole } : perm, words);
  const Icon = ICONS[perm.tool as keyof typeof ICONS] ?? ShieldCheck;
  const count = addedLines(perm);
  const offersAlways = perm.alwaysLabel !== undefined;
  const site = perm.scope.kind === "origin";
  const answer = async (decision: Decision) => {
    setSending(decision);
    setError(null);
    try {
      await onAnswer(decision, decision === "reject" ? message.trim() || undefined : undefined);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setSending(null);
    }
  };
  const act = async (name: "hold" | "ignore", run: (id: string) => Promise<void>) => {
    setSending(name);
    setError(null);
    try {
      await run(perm.requestId);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    setSending(null);
  };
  const canHold = waiting && !readOnly && !!actions && perm.review?.state === "reviewing";
  return (
    <div className={`perm${waiting ? " waiting" : ""}`} role="group" aria-label={words.group(perm.agent, perm.tool)}>
      <div className="perm-head">
        <Icon size={15} aria-hidden />
        <span>{view.title}</span>
        {view.path && <span className="mono path">{view.path}</span>}
        {count !== null && <span className="muted">+{count}</span>}
      </div>
      {perm.reason && <div className="perm-reason">{words.reason(perm.reason)}</div>}
      <div className="preview">
        {view.lines.map((line, i) => (
          <div key={i} className={line.kind}>
            {line.text || " "}
          </div>
        ))}
      </div>
      {view.extra && <div className="perm-reason">{view.extra}</div>}
      {waiting && perm.review && <ReviewLine review={perm.review} />}
      {waiting && !readOnly && (
        <div className="actions">
          <button type="button" className="btn" disabled={!!sending} onClick={() => answer("allow_once")} autoFocus={takesFocus}>
            {words.once}
          </button>
          {offersAlways && (
            <button type="button" className="btn ghost" disabled={!!sending} onClick={() => answer("allow_always")}>
              {perm.alwaysLabel}
            </button>
          )}
          <button type="button" className="btn ghost" disabled={!!sending} onClick={() => answer("reject")}>
            {words.reject}
          </button>
          <div className="question-custom"><input aria-label={words.rejectMessage} placeholder={words.rejectMessage} value={message} disabled={!!sending} onChange={(event) => {
            if (new TextEncoder().encode(event.target.value).length > 2048) {
              setError(words.tooLong);
              return;
            }
            setError(null);
            setMessage(event.target.value);
          }} /><span className="muted" role="status">{message ? words.bytes(new TextEncoder().encode(message).length) : ""}</span></div>
          {canHold && (
            <button type="button" className="btn ghost" disabled={!!sending} onClick={() => void act("hold", actions.hold)}>
              {words.hold}
            </button>
          )}
          {actions?.ignore && (
            <button type="button" className="btn ghost" disabled={!!sending} onClick={() => void act("ignore", actions.ignore!)}>
              {words.ignore}
            </button>
          )}
          {sending && <span className="muted">{words.sending}</span>}
        </div>
      )}
      {waiting && readOnly && <div className="outcome">{words.inParent}</div>}
      {error && <div className="composer-error">{error}</div>}
      {!waiting && <Outcome perm={perm} site={site} />}
      {!waiting && perm.approvedBy === "metacognition" && perm.review && <ReviewText review={perm.review} />}
      {!waiting && perm.reviewCancelled && <div className="review muted" role="status">{words.reviewCancelled}</div>}
    </div>
  );
}

/** The review's short conclusion, the part of the request it relied on and the consequence. */
function ReviewText({ review }: { review: PermissionReview }) {
  const words = useChatWords().permission;
  return (
    <div className="review-text">
      {review.conclusion && <div>{review.conclusion}</div>}
      {review.basis && <div className="muted">{words.reliedOn(review.basis)}</div>}
      {review.consequence && <div className="muted">{words.consequence(review.consequence)}</div>}
    </div>
  );
}

/** Where the review of a waiting request stands; the Captain's buttons stay active in every state. */
function ReviewLine({ review }: { review: PermissionReview }) {
  const labels = useChatLabels();
  const words = useChatWords().permission;
  switch (review.state) {
    case "reviewing":
      return <div className="review muted" role="status"><span className="spin" aria-hidden>⠋</span> {labels.reviewing}</div>;
    case "wait":
      return (
        <div className="review wait" role="status">
          <span className="bypass-badge">{words.waitingForYou}</span>
          <ReviewText review={review} />
        </div>
      );
    case "held":
      return <div className="review muted" role="status">{words.held}</div>;
    case "unavailable":
      return <div className="review muted" role="status">{words.noReview}</div>;
    default:
      return null;
  }
}

function Outcome({ perm, site }: { perm: Permission; site: boolean }) {
  const labels = useChatLabels();
  const words = useChatWords().permission;
  // Metacognition only ever allows a call once, whatever the resolution word says.
  if (perm.approvedBy === "metacognition" && perm.resolution?.startsWith("allow")) {
    return <div className="outcome"><span className="ok">✓</span> {labels.allowedByReview}</div>;
  }
  switch (perm.resolution) {
    case "allow_once":
      return <div className="outcome"><span className="ok">✓</span> {words.allowedOnce}</div>;
    case "allow_skill_machine":
      return <div className="outcome"><span className="ok">✓</span> {words.allowedSkill}</div>;
    case "allow_config_session":
      return <div className="outcome"><span className="ok">✓</span> {words.allowedConfig}</div>;
    case "allow_folder":
      return <div className="outcome"><span className="ok">✓</span> {site ? words.allowedSite : words.allowedFolder}</div>;
    case "allow_always":
      if (perm.alwaysSaved === false) return <div className="outcome"><span className="bad">✕</span> {words.notSaved(perm.message)}</div>;
      return <div className="outcome"><span className="ok">✓</span> {words.allowedAlways}</div>;
    case "reject":
    case "deny":
      return <div className="outcome"><span className="bad">✕</span> {words.denied}{perm.message && perm.message !== "the user denied this tool call" ? ` ${perm.message}` : ` ${labels.deniedFollowUp}`}</div>;
    case "cancelled":
      return <div className="outcome">{words.cancelled}</div>;
    case "expired":
      return <div className="outcome">{words.expired}</div>;
    case "ignored":
      return <div className="outcome">{words.ignored}</div>;
    default:
      return <div className="outcome">{perm.resolution}</div>;
  }
}
