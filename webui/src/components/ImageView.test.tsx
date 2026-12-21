// @vitest-environment jsdom
// The session panel shows an image at full size outside the conversation's ImageProvider: it reads
// the bytes through the session client of the page.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SessionClientContext, type SessionClient } from "../session/client";
import { ImageView } from "./Images";

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

it("loads the full-size image through the session client when no ImageProvider is above it", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.stubGlobal("URL", { createObjectURL: () => "blob:full", revokeObjectURL: () => {} });
  const attachment = vi.fn(async () => new Blob(["x"]));
  const client = { attachment } as unknown as SessionClient;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () =>
    root.render(
      <SessionClientContext.Provider value={client}>
        <ImageView shown={{ sessionId: "s9", image: { attachment_id: "big", name: "big.png" } }} />
      </SessionClientContext.Provider>,
    ),
  );
  expect(attachment.mock.calls).toEqual([["s9", "big"]]);
  expect(host.querySelector("img")?.getAttribute("src")).toBe("blob:full");
  await act(async () => root.unmount());
});
