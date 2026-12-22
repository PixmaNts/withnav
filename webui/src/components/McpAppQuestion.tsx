import { ShieldCheck } from "@phosphor-icons/react";
import { useEffect, useRef, useState, type RefObject } from "react";
import type { McpAppApproval } from "../api/types";
import type { AskedCall } from "../lib/mcpAppCalls";
import { useChatWords } from "../session/labels";

/** Characters of the arguments drawn at first; the card says how many more there are and shows them. */
const ARGUMENT_CHARS = 20_000;

/**
 * How long a question is on screen before it takes an answer. Its buttons appear where those of the
 * question before were, or where the app baited a click: that click was not meant for it.
 */
const UNREAD_MS = 500;

/**
 * The permission card of a tool call an MCP App asks for, drawn by the page, outside the app's
 * frame. The focus goes to the card and not to a button: the app chooses when it calls, and a key
 * the Captain was typing in it must not answer. It is taken from the app's `frame` or from nowhere,
 * never from a control of the Captain, such as his message: `onAnnounce` then gives the text a live
 * region reads out. `whileOpen` offers the answer that lasts, only for an app that cannot change page.
 * Render it with the question's id as `key`.
 */
export function McpAppQuestionCard({
  asked,
  frame,
  whileOpen,
  onAnnounce,
  onAnswer,
}: {
  asked: AskedCall;
  frame: RefObject<HTMLIFrameElement | null>;
  whileOpen: boolean;
  onAnnounce: (text: string) => void;
  onAnswer: (answer: McpAppApproval) => void;
}) {
  const words = useChatWords().permission;
  const card = useRef<HTMLDivElement>(null);
  const [read, setRead] = useState(false);
  const [whole, setWhole] = useState(false);
  const label = `Permission: the app of ${asked.server} wants to use ${asked.tool}`;
  useEffect(() => {
    const timer = setTimeout(() => setRead(true), UNREAD_MS);
    return () => clearTimeout(timer);
  }, []);
  useEffect(() => {
    const before = document.activeElement;
    const inApp = before !== null && before === frame.current;
    if (!inApp && before && before !== document.body) {
      onAnnounce(label);
      return () => onAnnounce("");
    }
    card.current?.focus();
    return () => {
      // Only when the focus went away with the card: the Captain may have moved it himself.
      if (inApp && document.activeElement === document.body && before.isConnected) (before as HTMLElement).focus();
    };
  }, [frame, label, onAnnounce]);
  const text = JSON.stringify(asked.arguments, null, 2);
  const hidden = text.length - ARGUMENT_CHARS;
  return (
    <div ref={card} tabIndex={-1} className="perm waiting" style={{ margin: 8, flexShrink: 0 }} role="group" aria-label={label}>
      <div className="perm-head">
        <ShieldCheck size={15} aria-hidden />
        <span>The app of {asked.server} wants to use</span>
        {/* Whole, unlike a path in the other cards: the end of the name can say what the tool does. */}
        <span className="mono path" style={{ whiteSpace: "normal", overflowWrap: "anywhere" }}>{asked.tool}</span>
      </div>
      <div className="perm-reason">{asked.why}</div>
      {hidden > 0 && (
        <div className="perm-reason">
          {!whole && `Arguments shortened: ${hidden.toLocaleString("en")} more characters are not shown. `}
          <button type="button" className="btn ghost" aria-expanded={whole} onClick={() => setWhole(!whole)}>
            {whole ? "Show less" : "Show the rest"}
          </button>
        </div>
      )}
      <div className="preview" tabIndex={0} role="region" aria-label="Arguments">
        {whole ? text : text.slice(0, ARGUMENT_CHARS)}
      </div>
      <div className="actions">
        <button type="button" className="btn" disabled={!read} onClick={() => onAnswer("once")}>
          {words.once}
        </button>
        {whileOpen && (
          <button type="button" className="btn ghost" disabled={!read} onClick={() => onAnswer("while_open")}>
            For this tool while this app is open
          </button>
        )}
        <button type="button" className="btn ghost" disabled={!read} onClick={() => onAnswer("refused")}>
          {words.reject}
        </button>
      </div>
    </div>
  );
}
