// @vitest-environment jsdom
// What the picker says under the variants: nav explains where the agent's model comes from; a chat
// without agents (the assistant's) has no config.json to point at.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { AgentsBody, ModelEntry } from "../api/types";
import type { SessionChat } from "../session/useSessionChat";
import { ModelPicker } from "./ModelPicker";
import { BrowserFavorites } from "../lib/browserFavorites";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
Element.prototype.scrollIntoView ??= () => {};
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; document.body.replaceChildren(); });

const model = (variants: string[]): ModelEntry => ({ name: "mock/m", gateway: "mock", provider_group: "mock", upstream_id: "m", api: "chat", supports_tools: true, supports_parallel_tool_calls: null, context_window: 1000, variants });

function render(agents: AgentsBody | null, variants: string[]) {
  const chat = { agents, agentId: "coordinator", chatModels: [model(variants)], selection: { agent: "coordinator", model: "mock/m", variant: null }, error: null, pickModel: vi.fn(), pickVariant: vi.fn(), backToConfig: vi.fn() } as unknown as SessionChat;
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<ModelPicker chat={chat} onClose={() => {}} onSwitchAgent={() => {}} />));
  return host.querySelector(".variant-desc")?.textContent ?? null;
}

it("leaves the keyboard closed on a touch screen, and can be closed there", () => {
  for (const touch of [true, false]) {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: touch && query.includes("coarse") }));
    render(null, []);
    const dialog = document.querySelector<HTMLElement>(".picker")!;
    expect(document.activeElement).toBe(touch ? dialog : dialog.querySelector("input"));
    expect(dialog.querySelector('.picker-close[aria-label="Close"]')).toBeTruthy();
    act(() => root!.unmount());
    root = null;
    document.body.replaceChildren();
  }
  vi.unstubAllGlobals();
});

it("names no config.json without agents", () => {
  expect(render(null, [])).toBe("No variants for this model.");
  expect(render(null, ["high"])).toBeNull();
});

it("keeps nav's explanation for an agent without a model of its own", () => {
  const agents = { default_agent: "coordinator", agents: [{ id: "coordinator", description: "", mode: "primary", assignment: null, effective: null, warning: null, inherits_parent: false }] };
  expect(render(agents, [])).toBe("No variants for this model. coordinator has no model of its own in config.json.");
});

it("keeps nav web's stars in the browser and stars with Ctrl+Alt+F or a click", () => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  const picker = () => {
    const chat = { agents: null, agentId: "build", chatModels: [model([]), { ...model([]), name: "mock/n", upstream_id: "n" }], selection: { agent: "build", model: null, variant: null }, error: null, pickModel: vi.fn() } as unknown as SessionChat;
    const host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    act(() => root!.render(<BrowserFavorites><ModelPicker chat={chat} onClose={() => {}} onSwitchAgent={() => {}} /></BrowserFavorites>));
    return host;
  };
  /** The stars lit, one per row that shows a starred model, then every other star. */
  const stars = () => { const all = [...document.querySelectorAll(".picker .star")].map((s) => s.textContent); return all.includes("★") ? all.filter((s) => s === "★") : all.slice(0, 1); };
  const first = picker();
  expect(stars()).toEqual(["☆"]);
  act(() => void first.querySelector("input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })));
  act(() => void first.querySelector("input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "f", code: "KeyF", ctrlKey: true, altKey: true, bubbles: true })));
  expect(stars()).toEqual(["★", "★"]);
  // The highlight stays on the model it starred: the same keys unstar it, though its row moved.
  const again = () => act(() => void first.querySelector("input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "f", code: "KeyF", ctrlKey: true, altKey: true, bubbles: true })));
  again();
  expect(stars()).toEqual(["☆"]);
  again();
  expect(stars()).toEqual(["★", "★"]);
  act(() => root!.unmount());
  document.body.replaceChildren();
  picker();
  expect(stars()).toEqual(["★", "★"]);
  act(() => void document.querySelector<HTMLElement>(".picker .star")!.click());
  expect(stars()).toEqual(["☆"]);
  localStorage.clear();
  vi.unstubAllGlobals();
});
