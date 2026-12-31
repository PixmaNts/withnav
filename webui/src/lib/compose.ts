// How a typed line is sent, with the server's rule (same as the terminal
// client, `crates/withnav-tui/src/commands.rs::route`): only a line whose very first
// character is `/` is a command, `//text` sends the literal `/text`, the name
// runs to the first whitespace and the rest, trimmed, is the arguments.
// `/skill <name> [request]` is a message carrying a skill selection.

import type { ContentBlock } from "../api/types";
import { NAV_WORDS, type ChatWords } from "../session/words";

/** Client commands: opened locally rather than sent to the server. */
export const CLIENT_COMMANDS = ["new", "model", "skills", "theme"] as const;
export type ClientCommand = (typeof CLIENT_COMMANDS)[number];

export type Routed =
  | { type: "message"; content: ContentBlock[]; text: string }
  | { type: "client"; name: ClientCommand; arguments: string }
  | { type: "server"; name: string; arguments: string }
  | { type: "refused"; reason: string };

/**
 * The first line of a delegated message. Cognition guides by default and only
 * implements when the Captain explicitly delegates (`src/navigator/cognition.md`);
 * the Delegate toggle states that in so many words, and the transcript reads it
 * back to label the message.
 */
export const DELEGATION_LINE = "Delegation: do this work yourself.";

export function route(line: string, delegate = false, words: ChatWords["composer"] = NAV_WORDS.composer): Routed {
  const message = (text: string, skill?: string): Routed => {
    const body = delegate ? `${DELEGATION_LINE}\n\n${text}` : text;
    const content: ContentBlock[] = [{ type: "text", text: body }];
    if (skill) content.push({ type: "skill", name: skill });
    return { type: "message", content, text: body };
  };
  if (line.startsWith("//")) {
    const rest = line.slice(2);
    // `//skill …` stays escaped all the way: it must never become a selection.
    if (rest === "skill" || /^skill\s/.test(rest)) return message(line);
    return message(`/${rest}`);
  }
  if (!line.startsWith("/")) return message(line);
  const rest = line.slice(1);
  const split = /\s/.exec(rest);
  const name = split ? rest.slice(0, split.index) : rest;
  const args = split ? rest.slice(split.index).trim() : "";
  if (!name) return message(line);
  if (name === "skill") {
    if (!args) return { type: "refused", reason: words.skillUsage };
    const at = /\s/.exec(args);
    const skill = at ? args.slice(0, at.index) : args;
    const request = at ? args.slice(at.index).trim() : "";
    return message(request || words.applySkill(skill), skill);
  }
  if ((CLIENT_COMMANDS as readonly string[]).includes(name)) {
    // With an argument `/model <id>` switches straight away on the server.
    if (name === "model" && args) return { type: "server", name, arguments: args };
    if (name === "new" && args) return { type: "client", name: "new", arguments: args };
    if (args) return { type: "refused", reason: words.takesNoArguments(name) };
    return { type: "client", name: name as ClientCommand, arguments: "" };
  }
  return { type: "server", name, arguments: args };
}

/**
 * The title to show for a session. The server titles a session after its first
 * message, so a delegated first message would otherwise show the delegation line.
 */
export function sessionTitle(title: string | null | undefined, untitled = "Untitled session"): string {
  const text = title ? readDelegation(title).text : "";
  return text || untitled;
}

/**
 * Splits a message into its words and a short label of the block the VS Code panel appended to say
 * what the editor showed (`vscode-withnav/src/editorContext.ts`): `src/a.py:9-14 selected`.
 */
export function readEditorContext(text: string): { text: string; context?: string } {
  const trimmed = text.trimEnd();
  if (!trimmed.endsWith("</editor-context>")) return { text };
  // The first block opening on its own line is the panel's: selected text can only come after it.
  const at = trimmed.startsWith("<editor-context>\n") ? 0 : trimmed.indexOf("\n<editor-context>\n");
  if (at < 0) return { text };
  const lines = trimmed.slice(at).split("\n").filter(Boolean).slice(1, -1);
  const focused = /^focused: (.+) \([^()]*\) line (\d+), column \d+$/.exec(lines[0] ?? "");
  const selected = /^selection: lines? (\d+(?:-\d+)?)/.exec(lines[1] ?? "");
  const open = Number(/^open files \((\d+)\):/.exec(lines.at(-1) ?? "")?.[1] ?? 0);
  const files = `${open} ${open === 1 ? "file" : "files"} open`;
  const context = !focused ? files
    : selected ? `${focused[1]}:${selected[1]} selected`
    : `${focused[1]}:${focused[2]}${open > 1 ? ` · ${files}` : ""}`;
  return { text: trimmed.slice(0, at).trimEnd(), context };
}

/** Splits a stored Captain message back into its delegation flag and text. */
export function readDelegation(text: string): { delegated: boolean; text: string } {
  if (text.startsWith(DELEGATION_LINE)) return { delegated: true, text: text.slice(DELEGATION_LINE.length).replace(/^\s*\n/, "").trimStart() };
  return { delegated: false, text };
}
