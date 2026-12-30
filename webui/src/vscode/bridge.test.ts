// @vitest-environment jsdom
// The webview's `fetch`, carried to the extension host, against a fake `acquireVsCodeApi`.
import { beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => {
  const posted: any[] = [];
  (globalThis as any).acquireVsCodeApi = () => ({ postMessage: (message: unknown) => posted.push(message) });
  return { posted };
});

const { bridgedFetch } = await import("./bridge");

const answer = (data: unknown) => window.dispatchEvent(new MessageEvent("message", { data }));
/** The number of the call just posted. */
const sent = async () => {
  await vi.waitFor(() => expect(host.posted.length).toBeGreaterThan(0));
  return host.posted.at(-1);
};
const bytes = (text: string) => new TextEncoder().encode(text);

beforeEach(() => (host.posted.length = 0));

it("posts the request and builds the response from what the host sends back", async () => {
  const response = bridgedFetch("/v1/sessions", { method: "POST", headers: { "content-type": "application/json" }, body: "{}" });
  const call = await sent();
  expect(call).toMatchObject({ type: "fetch", url: "/v1/sessions", method: "POST", headers: [["content-type", "application/json"]], body: "{}" });
  answer({ id: call.id, type: "head", status: 409, headers: [["content-type", "application/json"]] });
  answer({ id: call.id, type: "chunk", data: bytes('{"error":"no"}') });
  answer({ id: call.id, type: "end" });
  const got = await response;
  expect(got.status).toBe(409);
  expect(await got.json()).toEqual({ error: "no" });
});

it("streams chunks as they arrive, and sends a file as its bytes", async () => {
  const response = bridgedFetch("/v1/sessions/A/attachments", { method: "POST", body: new Blob([new Uint8Array([0, 255, 7])]) });
  const call = await sent();
  expect([...call.body]).toEqual([0, 255, 7]);
  answer({ id: call.id, type: "head", status: 200, headers: [] });
  const reader = (await response).body!.getReader();
  answer({ id: call.id, type: "chunk", data: bytes("one") });
  expect(new TextDecoder().decode((await reader.read()).value)).toBe("one");
  answer({ id: call.id, type: "chunk", data: bytes("two") });
  answer({ id: call.id, type: "end" });
  expect(new TextDecoder().decode((await reader.read()).value)).toBe("two");
  expect((await reader.read()).done).toBe(true);
});

it("tells the host of a call the page gives up, before and after the answer started", async () => {
  const early = new AbortController();
  const first = bridgedFetch("/v1/models", { signal: early.signal });
  const one = await sent();
  early.abort();
  await expect(first).rejects.toThrow("aborted");
  expect(host.posted.at(-1)).toEqual({ type: "abort", id: one.id });

  host.posted.length = 0;
  const second = bridgedFetch("/v1/sessions/A/events");
  const two = await sent();
  answer({ id: two.id, type: "head", status: 200, headers: [] });
  await (await second).body!.cancel();
  expect(host.posted.at(-1)).toEqual({ type: "abort", id: two.id });
  answer({ id: two.id, type: "chunk", data: bytes("late") });
});

it("fails the request, or the stream already started, with what the host says", async () => {
  const refused = bridgedFetch("/v1/settings");
  const one = await sent();
  answer({ id: one.id, type: "fail", message: "Not a chat route: /v1/settings" });
  await expect(refused).rejects.toThrow("Not a chat route");

  host.posted.length = 0;
  const cut = bridgedFetch("/v1/sessions/A/events");
  const two = await sent();
  answer({ id: two.id, type: "head", status: 200, headers: [] });
  const body = (await cut).text();
  answer({ id: two.id, type: "fail", message: "socket hang up" });
  await expect(body).rejects.toThrow("socket hang up");
});
