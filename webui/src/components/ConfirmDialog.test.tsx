// @vitest-environment jsdom
// A confirmation shown in a shadow root (the assistant's Conversation tab) gives the focus back to
// the button that opened it, as it does in nav web.
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ConfirmDialog } from "./ConfirmDialog";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; document.body.replaceChildren(); vi.unstubAllGlobals(); });

function Opener() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" id="opener" onClick={() => setOpen(true)}>Delete…</button>
      {open && <ConfirmDialog title="Delete" icon={null} danger error={null} busy={false} confirmLabel="Delete" onConfirm={() => {}} onDismiss={() => setOpen(false)}>sure?</ConfirmDialog>}
    </>
  );
}

async function openAndCancel(container: HTMLElement, rootNode: Document | ShadowRoot) {
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; });
  root = createRoot(container);
  act(() => root!.render(<Opener />));
  const opener = rootNode.getElementById?.("opener") ?? container.querySelector<HTMLButtonElement>("#opener")!;
  act(() => { (opener as HTMLButtonElement).focus(); (opener as HTMLButtonElement).click(); });
  expect(rootNode.activeElement?.textContent).toBe("Cancel");
  act(() => [...container.querySelectorAll("button")].find((b) => b.textContent === "Cancel")!.click());
  return { opener, active: rootNode.activeElement };
}

it("returns the focus to its opener in the document", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const { opener, active } = await openAndCancel(container, document);
  expect(active).toBe(opener);
});

it("returns the focus to its opener inside a shadow root", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const shadow = host.attachShadow({ mode: "open" });
  const container = document.createElement("div");
  shadow.append(container);
  const { opener, active } = await openAndCancel(container, shadow);
  expect(active).toBe(opener);
});
