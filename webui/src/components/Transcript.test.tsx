// @vitest-environment jsdom
// A subagent can be opened from the transcript only where the chat can show it (nav web); the
// assistant's chat passes no opener and gets no open affordance.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { Envelope } from "../api/types";
import { emptyView, reduceAll } from "../session/reducer";
import { ChatLabelsContext, NAV_LABELS, NAV_WORDS } from "../session/labels";
import { DiffLines } from "./Markdown";
import { Transcript } from "./Transcript";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; document.body.replaceChildren(); });

let seq = 0;
const env = (kind: string, payload: object) => ({ seq: seq++, kind, occurred_at: "2026-12-11T08:00:00Z", payload }) as unknown as Envelope;
const view = reduceAll(emptyView(), [
  env("turn.start", { turn_id: "t1" }),
  env("tool.pre_call", { tool_call_id: "k1", name: "task", args: { agent: "vigie", prompt: "look" } }),
  env("subagent.spawned", { child_session_id: "child1", agent: "vigie", tool_call_id: "k1" }),
  env("message.received", { source: "subagent:vigie", content: "found it", child_session_id: "child1", agent: "vigie", outcome: "done" }),
]);

function render(onOpenChild?: (id: string) => void) {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<Transcript view={view} onAnswer={async () => {}} onOpenChild={onOpenChild} />));
  return host;
}

it("opens a subagent from its result and its spawn where the chat can show it", () => {
  const open = vi.fn();
  const host = render(open);
  const spawn = host.querySelector<HTMLButtonElement>(".tool.spawn")!;
  expect(spawn.disabled).toBe(false);
  act(() => spawn.click());
  act(() => [...host.querySelectorAll("button")].find((b) => b.textContent === "Open")!.click());
  expect(open.mock.calls).toEqual([["child1"], ["child1"]]);
});

it("offers no way to open a subagent without an opener", () => {
  const host = render();
  expect([...host.querySelectorAll("button")].some((b) => b.textContent === "Open")).toBe(false);
  const spawn = host.querySelector<HTMLButtonElement>(".tool.spawn")!;
  expect(spawn.disabled).toBe(true);
  expect(spawn.title).toBe("");
});

it("leaves paths as plain text where the chat has no editor", () => {
  const host = document.createElement("div");
  root = createRoot(host);
  const said = reduceAll(emptyView(), [env("message.received", { source: "user:http", content: "see `src/a.py:6` and src/b.py" })]);
  act(() => root!.render(<Transcript view={said} onAnswer={async () => {}} />));
  expect(host.querySelector("button, a")).toBeNull();
  expect(host.textContent).toContain("src/b.py");
});

const FENCED = "```diff\n-old\n+new\n same\n```\n\n```mermaid\ngraph TD\n```";
/** A turn cut by an authorisation: it yields, then goes on for the same task once answered. */
const timed = reduceAll(emptyView(), [
  env("turn.start", { turn_id: "a", task_id: "k" }),
  env("turn.end", { turn_id: "a", outcome: "yielded", duration_ms: 3000 }),
  env("turn.start", { turn_id: "b", task_id: "k" }),
  env("llm.response", { turn_id: "b", step_id: "s", message: { text: FENCED } }),
  env("turn.end", { turn_id: "b", outcome: "completed", duration_ms: 62_000 }),
]);
const mounted = (node: React.ReactNode) => {
  const host = document.createElement("div");
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
};

it("shows what a finished turn took, colours a diff, names a diagram's source and copies a block", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const host = mounted(<Transcript view={timed} onAnswer={async () => {}} />);
  expect(host.querySelector(".msg-cog > .byline")!.textContent).toContain("1:05");
  expect(host.querySelector("pre .del")!.textContent).toBe("-old");
  expect(host.querySelector("pre .add")!.textContent).toBe("+new");
  expect(host.textContent).toContain("Mermaid diagram source");
  await act(async () => host.querySelector<HTMLButtonElement>(".code-head button")!.click());
  expect(writeText).toHaveBeenCalledWith("-old\n+new\n same");
  vi.unstubAllGlobals();
});

it("shows none of it in a product whose words leave them out", () => {
  const words = { ...NAV_WORDS, code: null, transcript: { ...NAV_WORDS.transcript, duration: null } };
  const host = mounted(<ChatLabelsContext.Provider value={{ ...NAV_LABELS, words }}><Transcript view={timed} onAnswer={async () => {}} /></ChatLabelsContext.Provider>);
  expect(host.textContent).not.toContain("1:05");
  expect(host.textContent).not.toContain("Mermaid diagram source");
  expect(host.querySelector(".add, .del, button")).toBeNull();
});

it("colours a line that starts like a file header inside a hunk, and leaves the headers plain", () => {
  const diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n---counter;\n+++counter;\n--- old comment\ndiff --git a/y b/y\n--- a/y\n+++ b/y";
  const host = mounted(<DiffLines diff={diff} />);
  const lines = (kind: string) => [...host.querySelectorAll(`.${kind}`)].map((line) => line.textContent);
  expect([lines("add"), lines("del")]).toEqual([["+++counter;"], ["---counter;", "--- old comment"]]);
});

it("colours ++ and -- lines of a diff written without hunks", () => {
  const host = mounted(<DiffLines diff={"+++counter;\n---counter;"} />);
  expect([host.querySelector(".add")?.textContent, host.querySelector(".del")?.textContent]).toEqual(["+++counter;", "---counter;"]);
});
