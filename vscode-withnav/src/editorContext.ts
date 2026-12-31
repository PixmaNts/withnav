import * as vscode from "vscode";

// The editor-context block rides at the end of the Captain's message text so
// the cognition can read it.

const OPEN = "<editor-context>";
const CLOSE = "</editor-context>";
const MAX_OPEN_FILES = 10;
const MAX_SELECTION_CHARS = 2000;
/** Document schemes that are real files the Captain works on (not output panes). */
const SCHEMES = new Set(["file", "untitled", "vscode-remote", "vscode-vfs"]);

/** The editor-context block of the current editor state, or undefined when no editor is open. */
export function buildEditorContext(): string | undefined {
  const focused = focusedEditor();
  const open = openFiles(focused);
  if (!focused && open.length === 0) return undefined;

  const lines: string[] = [OPEN];
  if (focused) {
    const document = focused.document;
    const cursor = focused.selection.active;
    const path = displayPath(document.uri);
    const traits = document.isDirty ? `${document.languageId}, unsaved` : document.languageId;
    lines.push(`focused: ${path} (${traits}) line ${cursor.line + 1}, column ${cursor.character + 1}`);

    const selection = focused.selection;
    if (!selection.isEmpty) {
      const start = selection.start.line + 1;
      // A selection ending at column 1 does not include that last line.
      const end = selection.end.character === 0 && selection.end.line > selection.start.line
        ? selection.end.line
        : selection.end.line + 1;
      let text = document.getText(selection);
      const truncated = text.length > MAX_SELECTION_CHARS;
      if (truncated) text = text.slice(0, MAX_SELECTION_CHARS);
      const fence = "`".repeat(Math.max(3, longestBacktickRun(text) + 1));
      lines.push(`selection: ${start === end ? `line ${start}` : `lines ${start}-${end}`}${truncated ? ` (first ${MAX_SELECTION_CHARS} characters)` : ""}`);
      lines.push(`${fence}${document.languageId}`, text.replace(/\n$/, ""), fence);
    }
  } else {
    lines.push("focused: none");
  }

  const shown = open.slice(0, MAX_OPEN_FILES).map(file => file.dirty ? `${file.path} (unsaved)` : file.path);
  const more = open.length > MAX_OPEN_FILES ? `, and ${open.length - MAX_OPEN_FILES} more` : "";
  lines.push(`open files (${open.length}): ${shown.join(", ")}${more}`);
  lines.push(CLOSE);
  return lines.join("\n");
}

/** Last file editor the Captain used, kept while focus sits in an output or terminal pane. */
let lastFocused: vscode.TextEditor | undefined;

function focusedEditor(): vscode.TextEditor | undefined {
  const active = vscode.window.activeTextEditor;
  if (active && SCHEMES.has(active.document.uri.scheme)) return (lastFocused = active);
  if (lastFocused && !lastFocused.document.isClosed && vscode.window.visibleTextEditors.includes(lastFocused)) return lastFocused;
  return (lastFocused = undefined);
}

/** Open text files: the focused one, then other visible editors, then remaining tabs. */
function openFiles(focused: vscode.TextEditor | undefined): { path: string; dirty: boolean }[] {
  const seen = new Map<string, { path: string; dirty: boolean }>();
  const add = (uri: vscode.Uri, dirty: boolean): void => {
    if (!SCHEMES.has(uri.scheme)) return;
    const key = uri.toString();
    const existing = seen.get(key);
    if (existing) existing.dirty ||= dirty;
    else seen.set(key, { path: displayPath(uri), dirty });
  };
  if (focused) add(focused.document.uri, focused.document.isDirty);
  for (const editor of vscode.window.visibleTextEditors) add(editor.document.uri, editor.document.isDirty);
  for (const group of vscode.window.tabGroups.all) {
    for (const tab of group.tabs) {
      const input = tab.input;
      if (input instanceof vscode.TabInputText) add(input.uri, tab.isDirty);
      else if (input instanceof vscode.TabInputTextDiff) add(input.modified, tab.isDirty);
    }
  }
  return [...seen.values()];
}

function displayPath(uri: vscode.Uri): string {
  if (uri.scheme === "untitled") return uri.path;
  return vscode.workspace.asRelativePath(uri, (vscode.workspace.workspaceFolders?.length ?? 0) > 1);
}

function longestBacktickRun(text: string): number {
  let longest = 0;
  for (const run of text.match(/`+/g) ?? []) longest = Math.max(longest, run.length);
  return longest;
}
