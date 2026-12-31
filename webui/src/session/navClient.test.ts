import { afterEach, expect, it, vi } from "vitest";
import { navSessionClient } from "./navClient";

afterEach(() => vi.unstubAllGlobals());

it("asks for an editor's session only where there is an editor, and never on a resume", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("sessionStorage", { getItem: () => null });
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    bodies.push(JSON.parse(String(init.body)));
    return new Response('{"session_id":"A"}');
  });
  await navSessionClient("/w").create({ agent: "plan" });
  await navSessionClient("/w", true).create({});
  await navSessionClient("/w", true).resume("A");
  expect(bodies).toEqual([{ workspace: "/w", agent: "plan" }, { workspace: "/w", editor: true }, { workspace: "/w", resume: "A" }]);
});
