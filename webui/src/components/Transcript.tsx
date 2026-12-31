import { Crew } from "./Crew";
import { ArrowUp, CaretRight, Compass, Paperclip, TreeStructure } from "@phosphor-icons/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { McpAppDescriptor } from "../api/types";
import { readDelegation, readEditorContext } from "../lib/compose";
import type { Item, Permission, SessionView, Turn } from "../session/reducer";
import { DiffLines, FileLink, Markdown } from "./Markdown";
import { PermissionCard } from "./PermissionCard";
import { QuestionCard } from "./QuestionCard";
import { SecretCard, type SecretActions } from "./SecretCard";
import { ToolList } from "./ToolList";
import { Thumbnails } from "./ImageScope";
import { GoalNoteBlock, RememberedLine } from "./TranscriptLines";
import { useChatWords } from "../session/labels";

type Answer = (requestId: string, decision: "allow_once" | "allow_always" | "reject", message?: string) => Promise<void>;

interface Props {
  view: SessionView;
  /** The session's agent per the server, for turns the stream did not label. */
  agent?: string;
  onAnswer: Answer;
  onAnswerQuestion?: (answer: import("../session/reducer").AskAnswer) => Promise<void>;
  /** Opens a subagent's transcript; without it, no subagent can be opened from here. */
  onOpenChild?: (id: string) => void;
  onOpenApp?: (app: McpAppDescriptor) => void;
  readOnly?: boolean;
  empty?: React.ReactNode;
  secrets?: SecretActions;
  /** What takes a paused turn up again or ends it; without it, the pause is only told. */
  pause?: { onContinue: () => Promise<void>; onStop: () => Promise<void> };
  /**
   * The item to open at, by its key (`m:<seq>`, `turn:<id>`): brought into view and marked once it
   * has arrived. Absent or never found, the transcript opens at its end.
   */
  focus?: string | null;
}

/** Follows the newest content unless the Captain scrolled up to read. */
function useStickToBottom(dep: unknown, focus: string | undefined) {
  const ref = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const onScroll = () => {
      stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, []);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [dep]);
  // Once per item asked for: what arrives later must not pull the reader back to it.
  useLayoutEffect(() => {
    const box = ref.current;
    const found = focus && box?.querySelector("[data-found]");
    if (!box || !found) return;
    stick.current = false;
    box.scrollTop += found.getBoundingClientRect().top - box.getBoundingClientRect().top - box.clientHeight / 4;
  }, [focus]);
  return ref;
}

/** Who speaks: nav's crew badge, or the product's name for that agent in the badge's place, styled and hidden like it. */
function Who({ id }: { id: string }) {
  const name = useChatWords().agentName(id);
  return name === null ? <Crew id={id} /> : <span className="crew">{name}</span>;
}

/** The two ways out of a turn parked for the Captain. A guard's pause goes on only with its token. */
function PauseActions({ pause, onContinue, onStop }: { pause: NonNullable<SessionView["pause"]> } & NonNullable<Props["pause"]>) {
  const [busy, setBusy] = useState(false);
  const act = (work: () => Promise<void>) => () => {
    setBusy(true);
    void work().finally(() => setBusy(false));
  };
  return (
    <div className="actions pause-actions" role="group" aria-label="Paused turn">
      {(pause.kind === "budget" || pause.token) && <button type="button" className="btn" disabled={busy} onClick={act(onContinue)}>Continue</button>}
      <button type="button" className="btn ghost" disabled={busy} onClick={act(onStop)}>Stop</button>
    </div>
  );
}

export function Transcript({ view, agent, onAnswer, onAnswerQuestion, onOpenChild, onOpenApp, readOnly, empty, secrets, focus, pause }: Props) {
  // A turn resumed after a permission keeps its key and takes the new turn's id.
  const found = focus ? view.items.find((item) => item.key === focus || (item.kind === "turn" && `turn:${item.turnId}` === focus))?.key : undefined;
  const ref = useStickToBottom(view, found);
  return (
    <div className="transcript" ref={ref} role="log" aria-live="polite" aria-relevant="additions">
      {view.items.length === 0 && empty}
      {view.items.map((item) => (
        <ItemView key={item.key} item={item} found={item.key === found || undefined} view={view} agent={agent} onAnswer={onAnswer} onAnswerQuestion={onAnswerQuestion} onOpenChild={onOpenChild} onOpenApp={onOpenApp} readOnly={readOnly} secrets={secrets} />
      ))}
      {view.pause && pause && !readOnly && <PauseActions pause={view.pause} {...pause} />}
    </div>
  );
}

function ItemView({ item, found, view, agent, onAnswer, onAnswerQuestion, onOpenChild, onOpenApp, readOnly, secrets }: { item: Item; found?: true } & Omit<Props, "empty" | "focus">) {
  const words = useChatWords();
  switch (item.kind) {
    case "captain": {
      const { delegated, text: said } = readDelegation(item.text);
      const { text, context } = readEditorContext(said);
      return (
        <div className="msg-captain" data-found={found}>
          <div className="byline">
            <Who id="captain" />{delegated ? ` · ${words.transcript.delegation}` : ""}
            {item.skill ? ` · ${words.transcript.skill(item.skill)}` : ""}
          </div>
          {text && <Markdown text={text} />}
          {context && <div className="msg-context"><Paperclip size={11} aria-hidden /> {context}</div>}
          {item.images && <Thumbnails images={item.images} />}
        </div>
      );
    }
    case "wake":
      return <Wake item={item} />;
    case "beacon":
      return <div className="wake"><div className="byline">Beacon · Remark · <Crew id="nav" /></div><Markdown text={item.text} /></div>;
    case "subagent-result":
      // In a subagent's own transcript, what its parent wrote is its task, not a result.
      if (item.source.startsWith("parent:")) {
        return (
          <div className="sub-result">
            <div className="head">
              <TreeStructure size={13} aria-hidden />
              Task from the parent conversation
            </div>
            <Markdown text={item.text} />
          </div>
        );
      }
      return (
        <div className="sub-result">
          <div className="head">
            <TreeStructure size={13} aria-hidden />
            subagent.done · <Crew id={item.agent ?? (item.source.replace(/^subagent:?/, "") || "subagent")} />
            {item.outcome ? ` · ${item.outcome}` : ""}
            {item.childId && onOpenChild && (
              <button type="button" className="link-btn" style={{ marginLeft: "auto" }} onClick={() => onOpenChild(item.childId!)}>
                Open
              </button>
            )}
          </div>
          <div className="muted" style={{ fontSize: 11.5 }}>Result passed to Nav as untrusted text.</div>
          <Markdown text={item.text} />
        </div>
      );
    case "turn":
      return <TurnView turn={item} found={found} view={view} fallbackAgent={agent} onAnswer={onAnswer} onAnswerQuestion={onAnswerQuestion} onOpenChild={onOpenChild} onOpenApp={onOpenApp} readOnly={readOnly} secrets={secrets} />;
    case "permission": {
      const perm = view.permissions[item.requestId];
      return perm ? <PermissionBlock perm={perm} onAnswer={onAnswer} readOnly={readOnly} /> : null;
    }
    case "notice":
      return <div className={`notice${item.tone === "error" ? " error" : ""}`}>{item.text}</div>;
    case "remembered":
      return <RememberedLine item={item} readOnly={readOnly} />;
    case "goal-note":
      return <GoalNoteBlock item={item} />;
  }
}

function PermissionBlock({ perm, onAnswer, readOnly }: { perm: Permission; onAnswer: Answer; readOnly?: boolean }) {
  return <PermissionCard perm={perm} onAnswer={(decision, message) => onAnswer(perm.requestId, decision, message)} readOnly={readOnly} />;
}

function TurnView({ turn, found, view, fallbackAgent, onAnswer, onAnswerQuestion, onOpenChild, onOpenApp, readOnly, secrets }: { turn: Turn; found?: true; fallbackAgent?: string } & Omit<Props, "agent" | "empty" | "focus">) {
  const words = useChatWords();
  const agent = turn.agent ?? view.agent ?? fallbackAgent;
  const childCalls: Record<string, number> = {};
  const took = turn.status !== "running" && turn.status !== "yielded" && turn.durationMs !== undefined ? words.transcript.duration?.(turn.durationMs) : undefined;
  return (
    <div className={`msg-cog${agent === "plan" ? " plan" : ""}`} data-found={found}>
      <div className="byline"><Who id={agent ?? "nav"} />{took && <span className="took">· {took}</span>}</div>
      {turn.parts.map((part, i) => {
        switch (part.type) {
          case "reasoning": {
            const text = turn.reasoning[part.stepId];
            return text ? <Reasoning key={`r${i}`} text={text} live={turn.status === "running"} /> : null;
          }
          case "text":
            return <Markdown key={`t${i}`} text={part.text} />;
          case "tools":
            return (
              <ToolList
                key={`c${i}`}
                calls={part.calls.map((id) => view.tools[id]).filter((c) => c !== undefined)}
                children={view.children}
                onOpenChild={onOpenChild}
                onOpenApp={onOpenApp}
                childCalls={childCalls}
              />
            );
          case "permission": {
            const perm = view.permissions[part.requestId];
            return perm ? <PermissionBlock key={`p${i}`} perm={perm} onAnswer={onAnswer} readOnly={readOnly} /> : null;
          }
          case "question":
            if (part.secret && part.questionCallId) return <SecretCard key={part.questionCallId} question={{ ...part, agent: part.agent ?? agent }} actions={secrets} readOnly={readOnly || !secrets} />;
            if (part.choices && part.questionCallId) return <QuestionCard key={part.questionCallId} question={part} onAnswer={onAnswerQuestion ?? (async () => { throw new Error(words.question.readOnly); })} readOnly={readOnly || !onAnswerQuestion} />;
            return (
              <div className="question" key={`q${i}`}>
                <div className="label">{words.transcript.question}</div>
                <Markdown text={part.text} />
              </div>
            );
        }
      })}
      {turn.status === "error" && <div className="turn-error">{words.transcript.failed(turn.error)}</div>}
      {turn.status === "interrupted" && <div className="turn-note">{words.transcript.stopped}</div>}
    </div>
  );
}

function Reasoning({ text, live }: { text: string; live: boolean }) {
  const words = useChatWords().transcript;
  return (
    <details className="reasoning">
      <summary>
        <CaretRight size={11} aria-hidden />
        {live ? words.thinking : words.reasoning}
      </summary>
      <div className="body">{text}</div>
    </details>
  );
}

function Wake({ item }: { item: Extract<Item, { kind: "wake" }> }) {
  const [open, setOpen] = useState(false);
  const { note } = item;
  const where = note.path ? `${note.path}${note.line ? `:${note.line}` : ""}` : "";
  const hasDetails = !!(note.diff || note.intent || note.rest);
  return (
    <div className="wake">
      <div className="wake-head">
        <ArrowUp size={13} aria-hidden />
        Wake · metacognition → nav
        <span className="right">
          {note.path && <FileLink path={note.path} line={note.line}>{where}</FileLink>}
          {note.score ? `${where ? " · " : ""}score ${note.score}` : ""}
        </span>
      </div>
      <div>{note.reason ? capitalize(note.reason) : "Nav raised something for your attention."}</div>
      {hasDetails && (
        <button type="button" className="link-btn" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Hide details" : note.diff ? "Show change" : "Show details"}
        </button>
      )}
      {open && (
        <div style={{ marginTop: 6 }}>
          {note.diff && (
            <div className="preview">
              <DiffLines diff={note.diff} />
            </div>
          )}
          {note.intent && (
            <>
              <div className="section-label">INTENT ON RECORD</div>
              <Markdown text={note.intent} />
            </>
          )}
          {note.rest && <Markdown text={note.rest} />}
        </div>
      )}
    </div>
  );
}

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

export function EmptySession({ title, children }: { title: string; children?: React.ReactNode }) {
  return (
    <div className="empty">
      <Compass size={26} aria-hidden />
      <h2>{title}</h2>
      {children}
    </div>
  );
}
