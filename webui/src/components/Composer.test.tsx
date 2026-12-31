// @vitest-environment jsdom
import { act, StrictMode, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { Composer } from "./Composer";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const MAX_IMAGE_BYTES = 3_932_160;
let root: Root | null = null;
afterEach(() => {
  if (root) act(() => root!.unmount());
  root = null;
  document.body.innerHTML = "";
});

function mount(overrides: Partial<ComponentProps<typeof Composer>> = {}) {
  const props: ComponentProps<typeof Composer> = {
    agent: "build", modelLabel: "model", pickerOpen: false, running: false, context: null, serverCommands: [], error: null,
    onOpenModels: vi.fn(), onToggleAgent: vi.fn(), onSend: vi.fn(async () => true), onServerCommand: vi.fn(async () => undefined),
    onClientCommand: vi.fn(), onStop: vi.fn(), onError: vi.fn(), ...overrides,
  };
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<StrictMode><Composer {...props} /></StrictMode>));
  const area = host.querySelector("textarea")!;
  const send = () => [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Send"))!;
  const chips = () => [...host.querySelectorAll(".pending-images li")].map((li) => li.textContent);
  return { host, props, area, send, chips };
}

function type(area: HTMLTextAreaElement, text: string) {
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, text);
  area.dispatchEvent(new Event("input", { bubbles: true }));
}

function image(name: string, size: number): File {
  const file = new File(["x"], name, { type: "image/png" });
  Object.defineProperty(file, "size", { value: size });
  return file;
}

function pick(host: HTMLElement, files: File[]) {
  const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(input, "files", { value: files, configurable: true });
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

it("unlocks and keeps the draft when a server command rejects", async () => {
  const { area, send, props } = mount({ onServerCommand: vi.fn(async () => { throw new Error("server unreachable"); }) });
  act(() => type(area, "/compact"));
  await act(async () => send().click());
  expect(props.onServerCommand).toHaveBeenCalledWith("compact", "");
  expect(props.onError).toHaveBeenLastCalledWith("server unreachable");
  expect(send().disabled).toBe(false);
  expect(area.value).toBe("/compact");
});

it("unlocks and keeps the draft and images when sending rejects", async () => {
  const { host, area, send, chips, props } = mount({ onSend: vi.fn(async () => { throw new Error("offline"); }) });
  act(() => type(area, "hello"));
  act(() => pick(host, [image("a.png", 10)]));
  await act(async () => send().click());
  expect(props.onError).toHaveBeenLastCalledWith("offline");
  expect(send().disabled).toBe(false);
  expect(area.value).toBe("hello");
  expect(chips()).toHaveLength(1);
});

it("refuses an image above the server's byte cap before it is listed or uploaded", async () => {
  const { host, send, chips, props } = mount();
  act(() => pick(host, [image("big.png", MAX_IMAGE_BYTES + 1), image("edge.png", MAX_IMAGE_BYTES)]));
  expect(props.onError).toHaveBeenCalledTimes(1);
  expect(props.onError).toHaveBeenCalledWith("big.png: larger than 3.75 MiB, not attached.");
  expect(chips()).toHaveLength(1);
  expect(chips()[0]).toContain("edge.png");
  await act(async () => send().click());
  expect((props.onSend as ReturnType<typeof vi.fn>).mock.calls[0]![1].map((f: File) => f.name)).toEqual(["edge.png"]);
});

it("applies the byte cap to pasted images and keeps the count cap", () => {
  const { host, area, chips, props } = mount();
  act(() => pick(host, Array.from({ length: 7 }, (_, i) => image(`p${i}.png`, 10))));
  const paste = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(paste, "clipboardData", { value: { files: [image("huge.png", MAX_IMAGE_BYTES + 1), image("q1.png", 10), image("q2.png", 10)] } });
  act(() => { area.dispatchEvent(paste); });
  expect(props.onError).toHaveBeenLastCalledWith("huge.png: larger than 3.75 MiB, not attached. A message carries at most 8 images.");
  expect(chips()).toHaveLength(8);
  expect(chips().some((c) => c?.includes("huge.png"))).toBe(false);
});

// A text-only chat (the assistant's): what its server does not offer is neither shown nor sent.
const TEXT_ONLY = { images: false, agents: false, themes: false, delegate: false, serverCommands: false };

function key(area: HTMLTextAreaElement, name: string) {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true });
  act(() => { area.dispatchEvent(event); });
  return event;
}

it("offers no image, agent or delegate control when they are not available", () => {
  const { host } = mount({ capabilities: TEXT_ONLY });
  const labels = [...host.querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent ?? "");
  expect(host.querySelector('input[type="file"]')).toBeNull();
  expect(labels.some((l) => l.includes("Attach images"))).toBe(false);
  expect(labels.some((l) => l.includes("Delegate"))).toBe(false);
  expect(labels.some((l) => l.includes("▾") && !l.includes("model"))).toBe(false);
  expect(labels.filter((l) => l.includes("▾"))).toEqual(["model ▾"]);
});

it("leaves Tab alone on an empty message when agents cannot be switched", () => {
  const { area, props } = mount({ capabilities: TEXT_ONLY });
  const tab = key(area, "Tab");
  expect(props.onToggleAgent).not.toHaveBeenCalled();
  expect(tab.defaultPrevented).toBe(false);
});

it("lets a pasted picture fall through as plain paste and refuses a dropped one", () => {
  const { host, area, chips, props } = mount({ capabilities: TEXT_ONLY });
  const paste = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(paste, "clipboardData", { value: { files: [image("q.png", 10)] } });
  act(() => { area.dispatchEvent(paste); });
  expect(paste.defaultPrevented).toBe(false);
  const drop = new Event("drop", { bubbles: true, cancelable: true });
  Object.defineProperty(drop, "dataTransfer", { value: { files: [image("d.png", 10)], types: ["Files"] } });
  act(() => { host.querySelector(".composer")!.dispatchEvent(drop); });
  expect(drop.defaultPrevented).toBe(true);
  expect(props.onError).toHaveBeenLastCalledWith("This conversation takes text only: images are not sent.");
  expect(chips()).toHaveLength(0);
});

it("refuses an unknown command locally and sends /model <id> on", async () => {
  const { area, send, props } = mount({ capabilities: TEXT_ONLY });
  act(() => type(area, "/compact"));
  await act(async () => send().click());
  expect(props.onServerCommand).not.toHaveBeenCalled();
  expect(props.onError).toHaveBeenLastCalledWith("/compact is not a command here. Start the line with // to send it as text.");
  expect(area.value).toBe("/compact");
  act(() => type(area, "/model mock/other"));
  await act(async () => send().click());
  expect(props.onServerCommand).toHaveBeenCalledWith("model", "mock/other");
  expect(area.value).toBe("");
});

it("refuses /theme and /new <agent> and suggests neither", async () => {
  const { host, area, send, props } = mount({ capabilities: TEXT_ONLY });
  act(() => type(area, "/"));
  const offered = [...host.querySelectorAll(".slash .hint")].map((h) => h.textContent);
  expect(offered).toEqual(["/new", "/model", "/skill", "/skills"]);
  act(() => type(area, "/theme"));
  await act(async () => send().click());
  expect(props.onClientCommand).not.toHaveBeenCalled();
  expect(props.onError).toHaveBeenLastCalledWith("/theme is not a command here. Start the line with // to send it as text.");
  act(() => type(area, "/new build"));
  await act(async () => send().click());
  expect(props.onClientCommand).not.toHaveBeenCalled();
  expect(props.onError).toHaveBeenLastCalledWith("/new takes no arguments");
  act(() => type(area, "/new"));
  await act(async () => send().click());
  expect(props.onClientCommand).toHaveBeenCalledWith("new", "");
});

it("empties the message once a command chosen from the list has run", async () => {
  const { host, area, props } = mount({ serverCommands: [{ name: "context", description: "Show the context", args_hint: "" }] });
  act(() => type(area, "/cont"));
  await act(async () => host.querySelector<HTMLButtonElement>(".slash [role=option]")!.click());
  expect(props.onServerCommand).toHaveBeenCalledWith("context", "");
  expect(area.value).toBe("");
});

it("keeps every control and path by default", () => {
  const { host, area, props } = mount();
  expect(host.querySelector('input[type="file"]')).not.toBeNull();
  const tab = key(area, "Tab");
  expect(props.onToggleAgent).toHaveBeenCalledTimes(1);
  expect(tab.defaultPrevented).toBe(true);
  act(() => type(area, "/"));
  expect([...host.querySelectorAll(".slash .hint")].map((h) => h.textContent)).toEqual(["/new", "/model", "/skill", "/skills", "/theme"]);
});

it("refuses an empty image and a file that is not an image, and names them", () => {
  const { host, chips, props } = mount();
  act(() => pick(host, [image("empty.png", 0)]));
  expect(props.onError).toHaveBeenLastCalledWith("empty.png: empty, not attached.");
  act(() => pick(host, [new File(["%PDF"], "report.pdf", { type: "application/pdf" })]));
  expect(props.onError).toHaveBeenLastCalledWith("report.pdf is not an image: attach a PNG, JPEG, GIF, WebP or SVG file.");
  expect(chips()).toEqual([]);
});

/** A send that answers when told. */
function held() {
  let accept!: () => void;
  const onSend = vi.fn(() => new Promise<boolean>((resolve) => (accept = () => resolve(true))));
  return { onSend, accept: () => act(async () => accept()) };
}

it("an accepted send removes only what it sent: text and images added meanwhile stay", async () => {
  const { onSend, accept } = held();
  const { host, area, send, chips } = mount({ onSend });
  act(() => type(area, "first"));
  act(() => pick(host, [image("a.png", 10)]));
  await act(async () => send().click());
  act(() => type(area, "first and then more"));
  act(() => pick(host, [image("b.png", 10)]));
  await accept();
  expect(area.value).toBe("and then more");
  expect(chips()).toHaveLength(1);
  expect(chips()[0]).toContain("b.png");

  await act(async () => send().click());
  act(() => type(area, "something else"));
  await accept();
  expect(area.value).toBe("something else");
  expect(chips()).toEqual([]);
});
