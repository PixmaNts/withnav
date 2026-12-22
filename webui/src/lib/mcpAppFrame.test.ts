// The document nav writes around an MCP App: what it relays, and, in a real browser, that the app
// cannot leave its own document.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { JSDOM } from "jsdom";
import { expect, it, vi } from "vitest";
import { appFrameDocument } from "./mcpAppFrame";

it("holds the app whole in an inner frame with today's sandbox, under a policy that allows no other address", () => {
  const html = `<p title="a&amp;b">Café "quoted" 'x' </iframe><script>1 < 2 && "</script>"</script>`;
  const { document } = new JSDOM(appFrameDocument(html, 'draw: "show"')).window;
  const frames = document.querySelectorAll("iframe");
  expect(frames).toHaveLength(1);
  expect(frames[0]!.getAttribute("srcdoc")).toBe(html);
  expect(frames[0]!.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
  expect(frames[0]!.getAttribute("title")).toBe('draw: "show"');
  expect(document.querySelector("meta[http-equiv]")!.getAttribute("content")).toBe("frame-src 'none'");
  expect(document.querySelectorAll("script")).toHaveLength(1);
});

it("relays the app's messages up and the client's down, and nobody else's", () => {
  const dom = new JSDOM(appFrameDocument("<p>app</p>", "t"), { runScripts: "dangerously" });
  const { window } = dom;
  const inner = window.document.querySelector("iframe")!.contentWindow!;
  const down = vi.spyOn(inner, "postMessage").mockImplementation(() => {});
  const up = vi.fn();
  const client = { postMessage: up };
  Object.defineProperty(window, "parent", { value: client });
  const deliver = (data: unknown, source: unknown) => {
    const event = new window.MessageEvent("message", { data });
    Object.defineProperty(event, "source", { value: source });
    window.dispatchEvent(event);
  };
  deliver({ id: 1 }, inner);
  expect(up.mock.calls).toEqual([[{ id: 1 }, "*"]]);
  expect(down).not.toHaveBeenCalled();
  deliver({ id: 1, result: {} }, client);
  expect(down.mock.calls).toEqual([[{ id: 1, result: {} }, "*"]]);
  deliver({ id: 2 }, null);
  deliver({ id: 3 }, {});
  expect(up).toHaveBeenCalledTimes(1);
  expect(down).toHaveBeenCalledTimes(1);
  window.close();
});

function browser(): string | undefined {
  if (process.env.WITHNAV_TEST_BROWSER) return process.env.WITHNAV_TEST_BROWSER;
  return ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome"].find((name) => spawnSync("sh", ["-c", `command -v ${name}`]).status === 0);
}

const exe = browser();
// Set WITHNAV_TEST_BROWSER when no Chromium or Chrome is on PATH.
it.skipIf(!exe)("runs an app that talks to the client, is given the focus back, and cannot take its frame to another page", { timeout: 40_000 }, async () => {
  const seen: string[] = [];
  let over: () => void = () => {};
  const done = new Promise<void>((resolve) => (over = resolve));
  const page = () => {
    const { port } = server.address() as AddressInfo;
    // The client answers, gives the focus twice, then the app goes elsewhere: that page would call
    // from its first script.
    const app = `<script>onfocus = () => parent.postMessage("focused", "*"); addEventListener("message", (e) => { parent.postMessage("heard " + e.data, "*"); if (e.data === "leave") setTimeout(() => { location.href = "http://localhost:${port}/other"; }, 100); }); parent.postMessage("hello", "*");</script>`;
    const text = JSON.stringify(appFrameDocument(app, "t")).replaceAll("<", "\\u003c");
    return `<!doctype html><body><button>answer</button><script>
      const later = (run) => new Promise((resolve) => setTimeout(() => resolve(run()), 200));
      const f = document.createElement("iframe"); f.setAttribute("sandbox", "allow-scripts allow-forms"); f.srcdoc = ${text};
      addEventListener("message", (e) => { if (e.source !== f.contentWindow) return; fetch("/said?" + encodeURIComponent(e.data));
        if (e.data === "hello") f.contentWindow.postMessage("client", "*");
        if (e.data === "heard client") void (async () => {
          for (const _ of [1, 2]) { await later(() => document.querySelector("button").focus()); await later(() => f.focus()); }
          await later(() => f.contentWindow.postMessage("leave", "*"));
          setTimeout(() => fetch("/over"), 1500);
        })(); });
      document.body.append(f);</script>`;
  };
  const server = http.createServer((request, response) => {
    const url = request.url ?? "";
    if (url.startsWith("/said?")) seen.push(decodeURIComponent(url.slice(6)));
    if (url === "/other") seen.push("OTHER PAGE LOADED");
    response.writeHead(200, {
      "content-type": "text/html",
      // As nav serves its page: other origins may be framed, so only the inner policy can refuse one.
      "content-security-policy": "default-src 'self'; script-src 'self' 'unsafe-inline'; connect-src 'self'; frame-src 'self' http://127.0.0.1:* http://localhost:* https: data: blob:",
    });
    response.end(url === "/" ? page() : url === "/other" ? '<script>parent.postMessage("other page", "*")</script>' : "");
    if (url === "/over") over();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const dir = mkdtempSync(join(tmpdir(), "withnav-app-frame-"));
  const child = spawn(exe!, ["--headless", "--no-sandbox", "--disable-gpu", "--no-first-run", "--no-proxy-server", "--remote-debugging-port=0", `--user-data-dir=${dir}`, `http://127.0.0.1:${(server.address() as AddressInfo).port}/`], { stdio: "ignore" });
  try {
    await done;
    expect(seen).toEqual(["hello", "heard client", "focused", "focused", "heard leave"]);
  } finally {
    const gone = new Promise((resolve) => child.once("exit", resolve));
    child.kill();
    await gone;
    server.closeAllConnections();
    server.close();
    rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }
});
