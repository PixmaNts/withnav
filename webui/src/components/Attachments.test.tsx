// @vitest-environment jsdom
// What a product other than nav may turn on in the shared chat: files beside images, previews, the
// camera, a notice that holds the message back, its own words, and opening at one message. nav's
// own composer shows none of it.
import { act, type ComponentProps, type ReactNode, type RefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { SessionClient } from "../session/client";
import { ChatLabelsContext, NAV_ATTACHMENTS, NAV_LABELS } from "../session/labels";
import { emptyView, reduce, type SessionView } from "../session/reducer";
import { useSessionChat, type SessionChat } from "../session/useSessionChat";
import { Composer, type ComposerHandle } from "./Composer";
import { Transcript } from "./Transcript";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
const revoked: string[] = [];
beforeEach(() => {
  revoked.length = 0;
  let n = 0;
  Object.assign(URL, { createObjectURL: () => `blob:${++n}`, revokeObjectURL: (url: string) => revoked.push(url) });
});
afterEach(() => {
  if (root) act(() => root!.unmount());
  root = null;
  document.body.innerHTML = "";
});

function render(node: ReactNode): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}

type Overrides = Partial<ComponentProps<typeof Composer>>;
const WORDS = { ...NAV_LABELS, attachments: { ...NAV_ATTACHMENTS, attachFiles: "Joindre un fichier", takePhoto: "Prendre une photo", remove: (name: string) => `Retirer ${name}` } };

function composer(overrides: Overrides = {}, handle?: RefObject<ComposerHandle | null>) {
  const props: ComponentProps<typeof Composer> = {
    agent: "a", modelLabel: "m", pickerOpen: false, running: false, context: null, serverCommands: [], error: null,
    onOpenModels: vi.fn(), onToggleAgent: vi.fn(), onSend: vi.fn(async () => true), onServerCommand: vi.fn(async () => undefined),
    onClientCommand: vi.fn(), onStop: vi.fn(), onError: vi.fn(), ...overrides,
  };
  const element = (more: Overrides = {}) => <ChatLabelsContext.Provider value={WORDS}><Composer ref={handle} {...props} {...more} /></ChatLabelsContext.Provider>;
  const host = render(element());
  const update = (more: Overrides) => act(() => root!.render(element(more)));
  const send = () => [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Send"))!;
  const pending = () => [...host.querySelectorAll(".pending-images li")];
  return { host, props, send, pending, update };
}

function file(name: string, type: string, size = 10): File {
  const made = new File(["x"], name, { type });
  Object.defineProperty(made, "size", { value: size });
  return made;
}

function drop(host: HTMLElement, files: File[]) {
  const event = new Event("drop", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "dataTransfer", { value: { files, types: ["Files"] } });
  act(() => { host.querySelector(".composer")!.dispatchEvent(event); });
}

const ALL = { images: true, files: true, previews: true, camera: true };

it("keeps nav's composer to images alone, without preview, camera or file control", () => {
  const { host, pending, send } = composer();
  drop(host, [file("a.png", "image/png"), file("notes.pdf", "application/pdf")]);
  expect(pending()).toHaveLength(1);
  expect(host.querySelectorAll('input[type="file"]')).toHaveLength(1);
  expect(host.querySelector(".pending-images img")).toBeNull();
  expect(host.querySelector('[aria-label="Joindre un fichier"], [aria-label="Prendre une photo"]')).toBeNull();
  expect(send().disabled).toBe(false);
});

it("takes images and files, previews the images, and removes one before sending", async () => {
  const onAttachments = vi.fn();
  const { host, pending, props, send } = composer({ capabilities: ALL, onAttachments });
  const photo = file("photo.jpg", "image/jpeg");
  // An SVG is a document here: only the four image types a model reads are images.
  const drawing = file("plan.svg", "image/svg+xml");
  drop(host, [photo, drawing, file("notes.pdf", "application/pdf")]);
  expect(pending().map((li) => !!li.querySelector("img"))).toEqual([true, false, false]);
  expect(onAttachments.mock.lastCall![0].map((f: File) => f.name)).toEqual(["photo.jpg", "plan.svg", "notes.pdf"]);
  act(() => host.querySelector<HTMLButtonElement>('[aria-label="Retirer photo.jpg"]')!.click());
  expect(revoked).toEqual(["blob:1"]);
  await act(async () => send().click());
  expect((props.onSend as ReturnType<typeof vi.fn>).mock.calls[0]![1].map((f: File) => f.name)).toEqual(["plan.svg", "notes.pdf"]);
  expect(pending()).toHaveLength(0);
  expect(onAttachments.mock.lastCall![0]).toEqual([]);
});

it("opens the camera from its own labelled control", () => {
  const { host } = composer({ capabilities: ALL });
  const camera = host.querySelector<HTMLInputElement>("input[capture]")!;
  expect([camera.getAttribute("capture"), camera.accept]).toEqual(["environment", "image/jpeg,image/png"]);
  const opened = vi.spyOn(camera, "click").mockImplementation(() => {});
  act(() => host.querySelector<HTMLButtonElement>('[aria-label="Prendre une photo"]')!.click());
  expect(opened).toHaveBeenCalledTimes(1);
});

it("refuses an empty file, one over 20 MB and an image over the image limit, saying why", () => {
  const { host, pending, props } = composer({ capabilities: ALL });
  drop(host, [file("void.txt", "text/plain", 0), file("film.mp4", "video/mp4", 20_000_001), file("big.png", "image/png", 3_932_161), file("max.bin", "", 20_000_000)]);
  expect(pending().map((li) => li.textContent)).toHaveLength(1);
  const said = (props.onError as ReturnType<typeof vi.fn>).mock.lastCall![0] as string;
  for (const name of ["void.txt", "film.mp4", "big.png"]) expect(said).toContain(name);
  expect(said).not.toContain("max.bin");
});

it("holds the message back while the product says so, with the reason in view", async () => {
  const { host, props, send, update } = composer({ capabilities: ALL, notice: <p>Not this model</p>, blocked: true });
  drop(host, [file("a.png", "image/png")]);
  expect(host.textContent).toContain("Not this model");
  expect(send().disabled).toBe(true);
  act(() => { host.querySelector("textarea")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
  expect(props.onSend).not.toHaveBeenCalled();
  update({ notice: null, blocked: false });
  await act(async () => send().click());
  expect(props.onSend).toHaveBeenCalledTimes(1);
});

function chatOf(client: Partial<SessionClient>): () => SessionChat {
  let chat!: SessionChat;
  const full = { scope: "s", bypass: false, list: async () => [], summary: async () => ({ session_id: "s1", actor_state: "idle" }), models: async () => ({ models: [] }), context: async () => ({}), events: async () => new Response(""), onUnauthorized() {}, ...client } as unknown as SessionClient;
  function Harness() { chat = useSessionChat(full, "s1", () => {}); return null; }
  render(<QueryClientProvider client={new QueryClient()}><Harness /></QueryClientProvider>);
  return () => chat;
}

it("stores the files, then names them in the message's text beside the images", async () => {
  const send = vi.fn(async () => ({ accepted: true, actor_state: "running" }));
  const upload = vi.fn(async () => ({ attachment_id: "img" }));
  const attachFile = vi.fn(async (_id: string, f: File) => `Joined: ${f.name}`);
  const chat = chatOf({ send, upload, attachFile });
  await act(async () => {
    expect(await chat().send([{ type: "text", text: "Look" }], [file("a.png", "image/png"), file("b.pdf", ""), file("c.csv", "text/csv")])).toBe(true);
  });
  expect(send).toHaveBeenCalledWith("s1", [{ type: "text", text: "Look\n\nJoined: b.pdf\nJoined: c.csv" }, { type: "image", attachment_id: "img" }]);
  await act(async () => { await chat().send([], [file("d.txt", "text/plain")]); });
  expect(send).toHaveBeenLastCalledWith("s1", [{ type: "text", text: "Joined: d.txt" }]);
});

it("sends nothing when a file is refused, and stores each file once across the retry", async () => {
  const send = vi.fn(async () => ({ accepted: true, actor_state: "running" }));
  let refuse = true;
  const attachFile = vi.fn(async (_id: string, f: File) => {
    if (f.name === "b.txt" && refuse) throw new Error("refused");
    return f.name;
  });
  const chat = chatOf({ send, attachFile });
  const files = [file("a.txt", "text/plain"), file("b.txt", "text/plain")];
  await act(async () => { expect(await chat().send([{ type: "text", text: "x" }], files)).toBe(false); });
  expect(chat().error).toBe("refused");
  expect(send).not.toHaveBeenCalled();
  refuse = false;
  await act(async () => { await chat().send([{ type: "text", text: "x" }], files); });
  expect(attachFile.mock.calls.map(([, f]) => f.name)).toEqual(["a.txt", "b.txt", "b.txt"]);
  expect(send).toHaveBeenCalledTimes(1);
});

const event = (seq: number, kind: string, payload: unknown) => ({ seq, kind, payload, occurred_at: "" }) as unknown as Parameters<typeof reduce>[1];
const view = [
  event(1, "message.received", { source: "user:http", content: "first" }),
  event(2, "turn.start", { turn_id: "t1", task_id: "k" }),
  event(3, "llm.response", { turn_id: "t1", step_id: "s", message: { text: "answer" } }),
  event(4, "turn.end", { turn_id: "t1", outcome: "done" }),
].reduce<SessionView>((v, e) => reduce(v, e), emptyView());

it("marks the message a transcript is opened at, once it has arrived, and only that one", () => {
  const transcript = (v: SessionView, focus: string | null) => <Transcript view={v} onAnswer={async () => {}} focus={focus} />;
  const host = render(transcript(emptyView(), "turn:t1"));
  expect(host.querySelector("[data-found]")).toBeNull();
  act(() => root!.render(transcript(view, "turn:t1")));
  expect([...host.querySelectorAll("[data-found]")].map((e) => e.textContent)).toEqual([expect.stringContaining("answer")]);
  act(() => root!.render(transcript(view, "m:1")));
  expect([...host.querySelectorAll("[data-found]")].map((e) => e.textContent)).toEqual([expect.stringContaining("first")]);
  act(() => root!.render(transcript(view, null)));
  expect(host.querySelector("[data-found]")).toBeNull();
});

it("keeps what each conversation's draft carries apart, and the text as it was", async () => {
  const { host, pending, props, send, update } = composer({ capabilities: ALL, scope: "a" });
  drop(host, [file("secret.pdf", "application/pdf")]);
  const area = host.querySelector("textarea")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "hello");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  update({ scope: "b" });
  expect(pending()).toHaveLength(0);
  expect(area.value).toBe("hello");
  await act(async () => send().click());
  expect((props.onSend as ReturnType<typeof vi.fn>).mock.calls[0]![1]).toEqual([]);
  update({ scope: "a" });
  expect(pending().map((li) => li.textContent)).toEqual([expect.stringContaining("secret.pdf")]);
});

it("attaches what the product made of the chosen files, to the conversation they were chosen in", async () => {
  let ready!: (files: File[]) => void;
  const prepareFiles = vi.fn(() => new Promise<File[]>((resolve) => { ready = resolve; }));
  const { host, pending, props, update } = composer({ capabilities: ALL, scope: "a", prepareFiles });
  drop(host, [file("big.png", "image/png", 9_000_000)]);
  expect(prepareFiles.mock.calls[0]!.slice(1)).toEqual(["a"]);
  update({ scope: "b", prepareFiles });
  await act(async () => ready([file("big.jpg", "image/jpeg", 1_000)]));
  expect(pending()).toHaveLength(0);
  update({ scope: "a", prepareFiles });
  expect(pending().map((li) => li.textContent)).toEqual([expect.stringContaining("big.jpg")]);
  expect(props.onError).not.toHaveBeenCalled();
});

it("lets the product attach and take back a file itself", () => {
  const handle: { current: ComposerHandle | null } = { current: null };
  const kept = file("a.pdf", "application/pdf");
  const { pending } = composer({ capabilities: ALL }, handle);
  act(() => handle.current!.attach([kept, file("b.pdf", "application/pdf")]));
  expect(pending()).toHaveLength(2);
  act(() => handle.current!.detach(kept));
  expect(pending().map((li) => li.textContent)).toEqual([expect.stringContaining("b.pdf")]);
});
