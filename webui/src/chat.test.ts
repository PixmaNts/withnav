// The chat entry is built into another product's page (the assistant's, paired by cookie): no
// module it reaches may read nav's browser credential or send a bearer header.
import { readFileSync, existsSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = dirname(new URL(import.meta.url).pathname);

function resolve(from: string, spec: string): string | null {
  if (!spec.startsWith(".")) return null;
  const base = join(dirname(from), spec);
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, join(base, "index.ts")]) if (existsSync(candidate) && candidate.match(/\.tsx?$/)) return candidate;
  throw new Error(`cannot resolve ${spec} from ${relative(SRC, from)}`);
}

/** Every module of webui/src reached from `entry` through runtime imports (type-only ones are erased). */
function reached(entry: string): Map<string, string> {
  const seen = new Map<string, string>();
  const todo = [entry];
  while (todo.length) {
    const file = todo.pop()!;
    if (seen.has(file)) continue;
    const text = readFileSync(file, "utf8");
    seen.set(file, text);
    for (const match of text.matchAll(/^(?:import|export)\s+(?!type\s)[^;]*?from\s+"([^"]+)"/gms)) {
      const next = resolve(file, match[1]!);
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

  it("reads no browser storage and names no bearer", () => {
    for (const [file, text] of modules) {
      for (const word of ["sessionStorage", "localStorage", "withnav.token", "Bearer", "authHeaders"]) {
        expect(text.includes(word), `${relative(SRC, file)} mentions ${word}`).toBe(false);
      }
    }
  });
});
