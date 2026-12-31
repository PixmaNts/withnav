import { Crew } from "./Crew";
import { ArrowUp, Camera, File as FileIcon, Image as ImageIcon, Paperclip, Stop, X } from "@phosphor-icons/react";
import { forwardRef, useEffect, useId, useImperativeHandle, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { CommandInfo, ContextSnapshot } from "../api/types";
import { route, type ClientCommand, type Routed } from "../lib/compose";
import { tokens } from "../session/reducer";
import { useAttachmentLabels, useChatLabels, useChatWords } from "../session/labels";
import type { ChatWords } from "../session/words";
import { isRasterImage } from "../session/uploads";

/** Most images one message carries; the server refuses more. Files count with them. */
const MAX_IMAGES = 8;
/** Largest image the server stores (`MAX_IMAGE_BYTES` in `src/session/attachments.rs`): it refuses a bigger upload. */
export const MAX_IMAGE_BYTES = 3_932_160;

/** Largest file the server stores beside images (`MAX_FILE_BYTES` in `crates/bosco/src/persona_files.rs`). */
const MAX_FILE_BYTES = 20_000_000;

/** Image files among `files`: the server decides the real type from the bytes. */
function pictures(files: Iterable<File>): File[] {
  return [...files].filter((f) => f.type.startsWith("image/") || /\.(png|jpe?g|gif|webp|svg)$/i.test(f.name));
}

/**
 * What the chat's server offers besides text, skills and models. Each one off removes its control
 * and its input path: a chat never sends what its server would refuse.
 */
export interface ComposerCapabilities {
  /** Images attached, pasted or dropped. */
  images: boolean;
  /** Any other file attached, pasted or dropped; what is not an image a model reads is then a file. */
  files: boolean;
  /** Each image to send shown as a thumbnail. */
  previews: boolean;
  /** A control that opens the device's camera; the product's styles say on which devices. */
  camera: boolean;
  /** Switching the agent (the chip, Tab on an empty message, `/new <agent>`). */
  agents: boolean;
  /** `/theme`. */
  themes: boolean;
  /** The Delegate toggle. */
  delegate: boolean;
  /** A command the client does not know goes to the server; off, it is refused here. */
  serverCommands: boolean;
}

const EVERYTHING: ComposerCapabilities = { images: true, files: false, previews: false, camera: false, agents: true, themes: true, delegate: true, serverCommands: true };

export interface ComposerHandle {
  focus: () => void;
  fill: (text: string) => void;
  toggleDelegate: () => void;
  /** Adds files to the message as they are, past `prepareFiles`. */
  attach: (files: File[]) => void;
  /** Puts `text` back into an empty message: a refusal that came after it was taken out. */
  restore: (text: string) => void;
  /** Takes a file out of whichever draft carries it. */
  detach: (file: File) => void;
}

/** A draft without attachments: one array, so effects on it settle. */
const NO_FILES: File[] = [];

/** One draft a product keeps for itself: what is written, what is attached, and whether it is on its way. */
export interface ComposerDraft {
  text: string;
  files: File[];
  sending: boolean;
}
export const EMPTY_DRAFT: ComposerDraft = { text: "", files: NO_FILES, sending: false };

/** Where a product keeps the drafts, by `scope`, so that they outlive the composer and move with their scope. */
export interface ComposerDrafts {
  subscribe: (listener: () => void) => () => void;
  read: (scope: string) => ComposerDraft;
  write: (scope: string, change: (draft: ComposerDraft) => ComposerDraft) => void;
  /** Takes a file out of whichever draft carries it. */
  detach: (file: File) => void;
}
const NOTHING_KEPT = () => () => {};

interface Props {
  agent: string;
  modelLabel: string;
  pickerOpen: boolean;
  running: boolean;
  disabled?: string;
  /** Placeholder while the conversation waits for something other than a message. */
  hint?: string;
  context: ContextSnapshot | null;
  serverCommands: CommandInfo[];
  /** Everything when absent (nav web). */
  capabilities?: Partial<ComposerCapabilities>;
  /** What the last attempt was refused for; a node when the product offers a way to put it right. */
  error: ReactNode;
  /** Shown above the message: why it cannot go, or what to know before sending it. */
  notice?: ReactNode;
  /** What the conversation is busy with besides a turn, said above the message. */
  busyLine?: string | null;
  /** In the `/` list, Tab, Enter and a click complete the command without running it. */
  completeSlash?: boolean;
  /** Goes up when a skill accepted before is refused: its line comes back. */
  skillRefused?: number | null;
  /** Send is held back; `notice` says why. */
  blocked?: boolean;
  /**
   * The conversation the draft's attachments belong to: another one shows its own, and these come
   * back with theirs. The text being written is not concerned. Absent: one draft for all.
   */
  scope?: string;
  /**
   * Keeps the whole draft, text included, by `scope`. Absent (nav web): the composer holds it itself, the text for
   * every scope and the attachments by scope, for as long as it is mounted.
   */
  drafts?: ComposerDrafts;
  /** Turns the files just chosen into those to attach, to the draft of `scope`, before any is refused. */
  prepareFiles?: (files: File[], scope: string) => Promise<File[]>;
  /** What the message would carry now. */
  onAttachments?: (files: File[]) => void;
  onOpenModels: () => void;
  onToggleAgent: () => void;
  /** What the agent's chip opens; without it, the chip switches as Tab does. */
  onOpenAgents?: () => void;
  onSend: (content: import("../api/types").ContentBlock[], files?: File[]) => Promise<boolean>;
  /** `false`: refused, the line stays. */
  onServerCommand: (name: string, args: string) => Promise<boolean | void>;
  onClientCommand: (name: ClientCommand, args: string) => void;
  onStop: () => void;
  onError: (message: string | null) => void;
}

/** A routed line, refused when it needs something this chat does not offer. */
function gate(routed: Routed, caps: ComposerCapabilities, words: ChatWords["composer"]): Routed {
  if (routed.type === "client") {
    if (routed.name === "theme" && !caps.themes) return { type: "refused", reason: words.notHere("theme") };
    if (routed.name === "new" && routed.arguments && !caps.agents) return { type: "refused", reason: words.takesNoArguments("new") };
  }
  // `/model <id>` is a selection every chat makes; any other server command needs a server that runs them.
  if (routed.type === "server" && routed.name !== "model" && !caps.serverCommands) return { type: "refused", reason: words.notHere(routed.name) };
  return routed;
}

/** An image about to be sent, from the file itself. */
function Preview({ file }: { file: File }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    const made = URL.createObjectURL(file);
    setUrl(made);
    return () => URL.revokeObjectURL(made);
  }, [file]);
  return url ? <img src={url} alt="" /> : null;
}

export const Composer = forwardRef<ComposerHandle, Props>(function Composer(props, ref) {
  const { agent, modelLabel, pickerOpen, running, disabled, context, serverCommands, error } = props;
  const caps = { ...EVERYTHING, ...props.capabilities };
  const labels = useChatLabels();
  const words = useAttachmentLabels();
  const chatWords = useChatWords();
  const said = chatWords.composer;
  const [ownText, setOwnText] = useState("");
  const [delegate, setDelegate] = useState(false);
  const [ownSending, setOwnSending] = useState(false);
  const [slashIndex, setSlashIndex] = useState(0);
  const [slashDismissed, setSlashDismissed] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  /** A screen may keep several composers mounted. */
  const prompt = useId();
  const picker = useRef<HTMLInputElement>(null);
  const documents = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  const scope = props.scope ?? "";
  const store = props.drafts;
  const kept = useSyncExternalStore(store?.subscribe ?? NOTHING_KEPT, () => store?.read(scope) ?? null);
  const [drafts, setDrafts] = useState<Record<string, File[]>>({});
  const text = kept ? kept.text : ownText;
  const sending = kept ? kept.sending : ownSending;
  const files = (kept ? kept.files : drafts[scope]) ?? NO_FILES;
  const setText = (value: string) => (store ? store.write(scope, (d) => ({ ...d, text: value })) : setOwnText(value));
  const setSending = (value: boolean) => (store ? store.write(scope, (d) => ({ ...d, sending: value })) : setOwnSending(value));
  const held = (of: string) => (store ? store.read(of).files : drafts[of] ?? NO_FILES);
  const change = (of: string, next: (current: File[]) => File[]) =>
    store ? store.write(of, (d) => ({ ...d, files: next(d.files) })) : setDrafts((all) => ({ ...all, [of]: next(all[of] ?? NO_FILES) }));
  const [dragging, setDragging] = useState(false);
  const { onAttachments } = props;
  useEffect(() => onAttachments?.(files), [files, onAttachments]);
  const asImage = (f: File) => !caps.files || isRasterImage(f);
  const add = (to: string, incoming: File[]) => {
    // Refused before the upload: the server would answer 413 only once the message is sent.
    const names = (list: File[]) => list.map((f) => f.name || "image").join(", ");
    const notImages = caps.files ? [] : incoming.filter((f) => !pictures([f]).length);
    const empty = incoming.filter((f) => f.size === 0 && !notImages.includes(f));
    const tooLarge = incoming.filter((f) => asImage(f) && f.size > MAX_IMAGE_BYTES);
    const tooLong = incoming.filter((f) => !asImage(f) && f.size > MAX_FILE_BYTES);
    const refused = new Set([...notImages, ...tooLarge, ...tooLong, ...empty]);
    const accepted = incoming.filter((f) => !refused.has(f));
    // The updater stays pure (StrictMode runs it twice): the notice is raised here, once.
    const notices: string[] = [];
    if (notImages.length) notices.push(words.notImage(names(notImages)));
    if (tooLarge.length) notices.push(words.imageTooLarge(names(tooLarge)));
    if (tooLong.length) notices.push(words.fileTooLarge(names(tooLong)));
    if (empty.length) notices.push(words.emptyFile(names(empty)));
    if (held(to).length + accepted.length > MAX_IMAGES) notices.push(words.tooMany(MAX_IMAGES));
    if (notices.length) props.onError(notices.join(" "));
    if (!accepted.length) return;
    change(to, (current) => [...current, ...accepted].slice(0, MAX_IMAGES));
  };
  // Prepared files arrive later: they are counted against the draft as it is then.
  const latestAdd = useRef(add);
  latestAdd.current = add;
  const addFiles = (incoming: File[]) => {
    if (!props.prepareFiles) return add(scope, incoming);
    void props.prepareFiles(incoming, scope).then((ready) => ready.length && latestAdd.current(scope, ready));
  };

  const restore = (value: string) => (store ? store.write(scope, (d) => ({ ...d, text: d.text || value })) : setOwnText((now) => now || value));
  /** The last line sent with a skill, and the refusals seen by then: a replayed older one gives nothing back. */
  const sentSkill = useRef<{ line: string; after: number; refused?: true } | null>(null);
  useEffect(() => {
    const sent = sentSkill.current;
    if (!sent || (props.skillRefused ?? -1) <= sent.after) return;
    sentSkill.current = null;
    sent.refused = true;
    restore(sent.line);
  }, [props.skillRefused]);

  useImperativeHandle(ref, () => ({
    restore,
    focus: () => area.current?.focus(),
    fill: (value: string) => {
      setText(value);
      requestAnimationFrame(() => {
        area.current?.focus();
        area.current?.setSelectionRange(value.length, value.length);
      });
    },
    toggleDelegate: () => caps.delegate && setDelegate((d) => !d),
    attach: (more: File[]) => add(scope, more),
    detach: (file: File) => (store ? store.detach(file) : setDrafts((all) => Object.fromEntries(Object.entries(all).map(([of, held]) => [of, held.filter((f) => f !== file)])))),
  }));

  // Grows with its content up to the CSS max-height.
  useEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [text]);

  const slash = useMemo(() => {
    if (slashDismissed || !/^\/[^\s/]*$/.test(text)) return [];
    const typed = text.slice(1).toLowerCase();
    const clientRows: CommandInfo[] = Object.entries(said.commandRows).map(([name, row]) => ({ name, description: row.description, args_hint: row.args }));
    const rows = clientRows.filter((r) => caps.themes || r.name !== "theme").map((r) => (r.name === "new" && !caps.agents ? { ...r, args_hint: "" } : r));
    for (const c of serverCommands) if (!rows.some((r) => r.name === c.name)) rows.push(c);
    return rows.filter((r) => r.name.startsWith(typed));
  }, [text, serverCommands, slashDismissed, caps.themes, caps.agents, said]);
  useEffect(() => setSlashIndex(0), [slash.length]);

  /** Takes what was sent out of the message; what was written meanwhile stays. */
  const consume = (sent: string) => {
    const rest = (now: string) => (now.startsWith(sent) ? now.slice(sent.length).trimStart() : now);
    if (store) store.write(scope, (d) => ({ ...d, text: rest(d.text) }));
    else setOwnText(rest);
  };

  const submit = async (line = text) => {
    if ((!line.trim() && !files.length) || disabled || props.blocked) return;
    const routed = gate(route(line, delegate && caps.delegate, said), caps, said);
    // While a message is on its way, only what the screen does itself still goes: `/new` leaves it behind.
    if (sending && routed.type !== "client") return;
    props.onError(null);
    if (routed.type === "refused") {
      props.onError(routed.reason);
      return;
    }
    if (files.length && routed.type !== "message") {
      props.onError(words.notWithCommand);
      return;
    }
    if (routed.type === "client") {
      setText("");
      props.onClientCommand(routed.name, routed.arguments);
      return;
    }
    setSending(true);
    // A failure keeps the draft and unlocks the composer: nothing else would ever unlock it.
    try {
      if (routed.type === "server") {
        if ((await props.onServerCommand(routed.name, routed.arguments)) !== false) consume(line);
      } else {
        // An empty text block is dropped, unless it carries the delegation line.
        const content = line.trim() || delegate ? routed.content : routed.content.filter((b) => b.type !== "text");
        // Before the answer: a refusal may arrive first, and the line then stays.
        const skill: typeof sentSkill.current = routed.content.some((b) => b.type === "skill") ? { line, after: props.skillRefused ?? -1 } : null;
        if (skill) sentSkill.current = skill;
        if (await props.onSend(content, files)) {
          if (!skill?.refused) consume(line);
          change(scope, (now) => now.filter((f) => !files.includes(f)));
          setDelegate(false);
        }
      }
    } catch (e) {
      props.onError(e instanceof Error ? e.message : String(e));
    } finally {
      setSending(false);
    }
  };

  const chooseSlash = (row: CommandInfo) => {
    setSlashDismissed(true);
    const needsArgs = props.completeSlash || row.args_hint.startsWith("<");
    if (needsArgs) {
      setText(`/${row.name} `);
      return;
    }
    // What the list was filtering goes with the command.
    setText(`/${row.name}`);
    void submit(`/${row.name}`);
  };

  const onKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (slash.length) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setSlashIndex((i) => (i + (e.key === "ArrowDown" ? 1 : -1) + slash.length) % slash.length);
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        chooseSlash(slash[slashIndex]!);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setSlashDismissed(true);
        return;
      }
    }
    // Tab on an empty message switches build / plan, as in the terminal client.
    if (caps.agents && e.key === "Tab" && !e.shiftKey && !text) {
      e.preventDefault();
      props.onToggleAgent();
      return;
    }
    if (e.key === "Enter" && !e.shiftKey && !e.altKey) {
      e.preventDefault();
      void submit();
    }
  };

  const level = context ? (context.percent >= 90 ? "high" : context.percent >= 70 ? "mid" : "") : "";
  return (
    <div className="composer-wrap">
      {slash.length > 0 && (
        <div className="slash" role="listbox" aria-label={said.commands}>
          {slash.map((row, i) => (
            <button
              key={row.name}
              type="button"
              role="option"
              aria-selected={i === slashIndex}
              className="p-item"
              onMouseDown={(e) => e.preventDefault()}
              onMouseMove={() => setSlashIndex(i)}
              onClick={() => chooseSlash(row)}
            >
              <span className="hint">/{row.name}</span>
              <span className="lbl">
                {row.description}
                {row.args_hint && <span className="desc mono">{row.args_hint}</span>}
              </span>
              <span />
            </button>
          ))}
        </div>
      )}
      {props.busyLine && <div className="notice" role="status">{props.busyLine}</div>}
      {props.notice}
      <div
        className={`composer${dragging ? " dropping" : ""}`}
        onDragOver={(e) => {
          if (disabled || !e.dataTransfer.types.includes("Files")) return;
          e.preventDefault();
          if (caps.images) setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          setDragging(false);
          if (disabled || !e.dataTransfer.files.length) return;
          // Without images the drop is still taken, so the browser does not open the file instead of the page.
          e.preventDefault();
          if (!caps.images) {
            props.onError(words.textOnly);
            return;
          }
          addFiles([...e.dataTransfer.files]);
        }}
      >
        {files.length > 0 && (
          <ul className="pending-images" aria-label={words.pending}>
            {files.map((file, i) => (
              <li key={`${file.name}:${i}`} className="chip">
                {caps.previews && asImage(file) ? <Preview file={file} /> : asImage(file) ? <ImageIcon size={13} aria-hidden /> : <FileIcon size={13} aria-hidden />}{" "}
                <span className="chip-name">{file.name || "image"} · {words.size(file.size)}</span>
                <button type="button" className="chip-x" aria-label={words.remove(file.name || "image")} onClick={() => change(scope, (f) => f.filter((_, j) => j !== i))}>
                  <X size={11} />
                </button>
              </li>
            ))}
          </ul>
        )}
        <label className="sr-only" htmlFor={prompt}>
          {said.message}
        </label>
        <textarea
          id={prompt}
          ref={area}
          rows={1}
          value={text}
          disabled={!!disabled}
          placeholder={disabled ?? props.hint ?? labels.placeholder}
          onChange={(e) => {
            setText(e.target.value);
            setSlashDismissed(false);
          }}
          onKeyDown={onKey}
          onPaste={(e) => {
            if (!caps.images) return;
            const pasted = [...e.clipboardData.files];
            if (!pasted.length) return;
            // Without a picture to attach, the text that came along is still pasted.
            if (caps.files || pictures(pasted).length) e.preventDefault();
            addFiles(pasted);
          }}
        />
        {caps.images && <input
          ref={picker}
          type="file"
          accept={`image/png,image/jpeg,image/gif,image/webp${caps.files ? "" : ",image/svg+xml"}`}
          multiple
          hidden
          onChange={(e) => {
            addFiles([...(e.target.files ?? [])]);
            e.target.value = "";
          }}
        />}
        {caps.camera && <input
          ref={camera}
          type="file"
          accept="image/jpeg,image/png"
          capture="environment"
          hidden
          onChange={(e) => {
            addFiles([...(e.target.files ?? [])]);
            e.target.value = "";
          }}
        />}
        {caps.files && <input
          ref={documents}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            addFiles([...(e.target.files ?? [])]);
            e.target.value = "";
          }}
        />}
        <div className="composer-row">
          {caps.images && (
            <button type="button" className="chip" onClick={() => picker.current?.click()} disabled={!!disabled} title={words.attachImagesHint} aria-label={words.attachImages}>
              <ImageIcon size={14} />
            </button>
          )}
          {caps.camera && (
            <button type="button" className="chip chip-camera" onClick={() => camera.current?.click()} disabled={!!disabled} title={words.takePhoto} aria-label={words.takePhoto}>
              <Camera size={14} />
            </button>
          )}
          {caps.files && (
            <button type="button" className="chip" onClick={() => documents.current?.click()} disabled={!!disabled} title={words.attachFiles} aria-label={words.attachFiles}>
              <Paperclip size={14} />
            </button>
          )}
          {caps.agents && (
            <button type="button" className="chip" aria-haspopup={props.onOpenAgents && "dialog"} onClick={props.onOpenAgents ?? props.onToggleAgent} disabled={!!disabled} title={said.switchAgent}>
              <Crew id={agent} /> ▾
            </button>
          )}
          <button
            type="button"
            className="chip model"
            aria-haspopup="dialog"
            aria-expanded={pickerOpen}
            onClick={props.onOpenModels}
            disabled={!!disabled}
            title={`${modelLabel} · ${said.model}`}
          >
            <span className="model-path">{modelLabel.slice(0, modelLabel.lastIndexOf("/") + 1)}</span>
            {modelLabel.slice(modelLabel.lastIndexOf("/") + 1)} ▾
          </button>
          {caps.delegate && (
            <button
              type="button"
              className="chip"
              aria-pressed={delegate}
              onClick={() => setDelegate(!delegate)}
              disabled={!!disabled}
              title={said.delegateHint}
            >
              {said.delegate}
            </button>
          )}
          {context && (
            <span className={`ctx-meter ${level}`} title={[said.contextHint(tokens(context.estimate_total), tokens(context.window), tokens(context.input_budget)), said.contextDetail?.(context)].filter(Boolean).join("\n")}>
              {tokens(context.estimate_total)} / {tokens(context.window)} · {context.percent}%
            </span>
          )}
          {running && (
            <button type="button" className="send stop" onClick={props.onStop} title={said.stopHint}>
              <Stop size={12} weight="fill" aria-hidden /> {said.stop}
            </button>
          )}
          {(!running || text.trim()) && (
            <button
              type="button"
              className="send"
              style={running ? { marginLeft: 0 } : undefined}
              onClick={() => void submit()}
              disabled={(!text.trim() && !files.length) || sending || !!disabled || !!props.blocked}
              title={running ? labels.queued : undefined}
            >
              <ArrowUp size={12} aria-hidden /> <span className="send-word">{said.send}</span>
            </button>
          )}
        </div>
      </div>
      {error && <div className="composer-error" role="alert">{error}</div>}
    </div>
  );
});
