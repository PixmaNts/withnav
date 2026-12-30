// @vitest-environment jsdom
// A subagent can be opened from the transcript only where the chat can show it (nav web); the
// assistant's chat passes no opener and gets no open affordance.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { Envelope } from "../api/types";
import { emptyView, reduceAll } from "../session/reducer";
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
