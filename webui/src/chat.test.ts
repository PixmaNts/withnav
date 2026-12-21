// The chat entry is built into another product's page (the assistant's, paired by cookie): no
// module it reaches may read nav's browser credential or send a bearer header.
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = dirname(new URL(import.meta.url).pathname);

function resolve(from: string, spec: string): string | null {
  if (!spec.startsWith(".")) return null;
  const base = join(dirname(from), spec);
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, join(base, "index.ts")]) if (existsSync(candidate) && candidate.match(/\.tsx?$/)) return candidate;
  throw new Error(`cannot resolve ${spec} from ${relative(SRC, from)}`);
}

/** A request made by the module itself: `fetch(`, `window.fetch(`, `globalThis.fetch(` or `self.fetch(`, never a method of
 * another object such as `client.fetch(`. */
const DIRECT_FETCH = /(?<![\w$.])(?:(?:window|globalThis|self)\s*\.\s*)?fetch\s*\(/;

/** Every module of webui/src reached from `entry` through runtime imports (type-only ones are erased). */
function reached(entry: string): Map<string, string> {
  const seen = new Map<string, string>();
  const todo = [entry];
  while (todo.length) {
    const file = todo.pop()!;
    if (seen.has(file)) continue;
    const text = readFileSync(file, "utf8");
    seen.set(file, text);
    const specs = [
      // import … from "x", export … from "x" (type-only ones are erased)
      ...[...text.matchAll(/^(?:import|export)\s+(?!type\s)[^;]*?from\s+"([^"]+)"/gms)].map((m) => m[1]!),
      // import "x": a module run for its side effects
      ...[...text.matchAll(/^import\s+"([^"]+)"/gm)].map((m) => m[1]!),
      // import("x"): loaded later, bundled all the same
      ...[...text.matchAll(/\bimport\(\s*"([^"]+)"\s*\)/g)].map((m) => m[1]!),
    ];
    for (const spec of specs) {
      const next = resolve(file, spec);
      if (next) todo.push(next);
    }
  }
  return seen;
}

describe("the chat entry", () => {
  const modules = reached(join(SRC, "chat.ts"));
  const names = [...modules.keys()].map((f) => relative(SRC, f));

  it("reaches none of nav's credential modules", () => {
    expect(names).toContain("session/useSessionChat.ts");
    expect(names).toContain("components/Transcript.tsx");
    for (const forbidden of ["api/http.ts", "api/client.ts", "api/queries.ts", "lib/storage.ts", "session/navClient.ts", "session/useChat.ts"]) expect(names).not.toContain(forbidden);
  });

  it("reads no browser storage or cookie, names no bearer or authorization, and makes no request itself", () => {
    for (const [file, text] of modules) {
      const name = relative(SRC, file);
      for (const word of ["sessionStorage", "localStorage", "withnav.token", "Bearer", "authHeaders", "document.cookie"]) {
        expect(text.includes(word), `${name} mentions ${word}`).toBe(false);
      }
      expect(/authorization/i.test(text), `${name} mentions authorization`).toBe(false);
      // Every request goes through the SessionClient the product provides.
      expect(DIRECT_FETCH.test(text), `${name} calls fetch`).toBe(false);
    }
  });

  it("recognizes every direct request, and no method of another object", () => {
    for (const call of ["fetch(url)", "await fetch (url)", "window.fetch(url)", "globalThis.fetch(url)", "globalThis . fetch(url)", "self.fetch(url)"]) {
      expect(DIRECT_FETCH.test(call), call).toBe(true);
    }
    for (const call of ["client.fetch(url)", "this.fetch(url)", "refetch(url)", "prefetchQuery(key)", "$fetch(url)", "fetchSkills(id)", "fetch"]) {
      expect(DIRECT_FETCH.test(call), call).toBe(false);
    }
  });

  it("follows side-effect and dynamic imports", () => {
    const dir = mkdtempSync(join(tmpdir(), "chat-walk-"));
    try {
      writeFileSync(join(dir, "entry.ts"), 'import "./side";\nexport const later = () => import("./lazy");\n');
      writeFileSync(join(dir, "side.ts"), "export {};\n");
      writeFileSync(join(dir, "lazy.ts"), "export {};\n");
      expect([...reached(join(dir, "entry.ts")).keys()].map((f) => relative(dir, f)).sort()).toEqual(["entry.ts", "lazy.ts", "side.ts"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
