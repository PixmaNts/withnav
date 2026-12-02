import { describe, expect, it } from "vitest";
import { formatRoute, parseRoute } from "./router";

describe("routes", () => {
  it("round-trip every screen", () => {
    for (const hash of ["#/today", "#/work", "#/work?tab=done", "#/work/inv-nov", "#/workflows", "#/workflows/childcare?tab=runs", "#/team", "#/ask"]) {
      expect(formatRoute(parseRoute(hash))).toBe(hash);
    }
  });
  it("fall back to Today", () => {
    expect(parseRoute("").screen).toBe("today");
    expect(parseRoute("#/nope").screen).toBe("today");
  });
});
