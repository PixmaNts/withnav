import { useContext, useState } from "react";
import type { AskAnswer, Question } from "../session/reducer";
import { Markdown } from "./Markdown";
import { useChatWords } from "../session/labels";
import { CardActionsContext } from "./PermissionCard";

/** A suggestion is a hint, not the Captain's selection. Only an explicit action sends it. */
export function QuestionCard({ question, onAnswer, readOnly }: {
  question: Question; onAnswer: (answer: AskAnswer) => Promise<void>; readOnly?: boolean;
}) {
  const { question: words, permission } = useChatWords();
  const ignore = useContext(CardActionsContext)?.ignore;
  const [selected, setSelected] = useState<number[]>([]);
  const [custom, setCustom] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const choices = question.choices!;
  const answered = !!question.answer;
  // The turn that asked was cancelled: nav takes no answer any more.
  const closed = answered || !!question.ignored || !!question.withdrawn;
  const disabled = sending || closed || !!readOnly;
  const picked = question.answer?.selected ?? selected;
  const send = async (request: () => Promise<void>) => {
    setSending(true);
    setError(null);
    try {
      await request();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setSending(false);
    }
  };
  const submit = (indices: number[]) => send(() => onAnswer({ question_call_id: question.questionCallId!, selected: indices, ...(custom.trim() ? { custom: custom.trim() } : {}) }));
  return <div className={`perm question-card${closed ? "" : " waiting"}`} role="group" aria-label={choices.header ?? words.title}>
    <div className="perm-head">{choices.header ?? words.title}{answered && <span className="muted"> · {words.answered}</span>}</div>
    <div className="perm-reason"><Markdown text={question.text} /></div>
    <div className="question-options">
      {choices.options.map((option, index) => <button type="button" key={index}
        className={`btn ghost question-option${picked.includes(index) ? " selected" : ""}`}
        disabled={disabled} aria-pressed={picked.includes(index)}
        onClick={() => {
          if (choices.multiple) setSelected(picked.includes(index) ? picked.filter((i) => i !== index) : [...picked, index].sort((a, b) => a - b));
          else { setSelected([index]); void submit([index]); }
        }}>
        {choices.multiple && <span aria-hidden className="question-check">{picked.includes(index) ? "☑" : "☐"}</span>}
        <span><span className="question-option-label">{option.label}{choices.recommended === index && <span className="muted"> · {words.recommended}</span>}</span>
          {option.description && <span className="question-description">{option.description}</span>}</span>
      </button>)}
    </div>
    {choices.allow_custom && !closed && <label className="question-custom">{words.other}
      <input value={custom} disabled={disabled} onChange={(e) => setCustom(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && custom.trim()) { e.preventDefault(); void submit(selected); } }} />
    </label>}
    {!closed && !readOnly && (choices.multiple || choices.allow_custom || ignore) && <div className="actions">
      {(choices.multiple || choices.allow_custom) && <button type="button" className="btn" disabled={disabled || (!selected.length && !custom.trim())} onClick={() => submit(selected)}>{words.send}</button>}
      {ignore && <button type="button" className="btn ghost" disabled={disabled} onClick={() => send(() => ignore(question.questionCallId!))}>{words.ignore}</button>}
      {sending && <span className="muted">{words.sending}</span>}
    </div>}
    {question.answer?.custom && <div className="outcome">{question.answer.custom}</div>}
    {question.ignored && <div className="outcome">{words.ignored}</div>}
    {question.withdrawn && !question.ignored && <div className="outcome">{permission.cancelled}</div>}
    {readOnly && !closed && <div className="outcome">{words.inParent}</div>}
    {error && <div className="composer-error" role="alert">{error}</div>}
  </div>;
}
