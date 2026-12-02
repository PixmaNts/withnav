import { describe, expect, it } from "vitest";
import { createMockApi } from "./server";

// The rules of ASSISTANT.md ("Interactions and state") the real API must keep too: these tests
// pin them on the mock so the screens are built against the right behaviour.

const find = <T extends { id: string }>(list: T[], id: string) => {
  const x = list.find((y) => y.id === id);
  if (!x) throw new Error(`missing ${id}`);
  return x;
};

describe("decisions", () => {
  it("are one record answered once: a second answer, from either surface, changes nothing", async () => {
    const api = createMockApi();
    const first = await api.answerDecision("repair", "approve");
    expect(first.state).toBe("answered");
    expect(first.answer).toMatchObject({ option_id: "approve", via: "web" });
    const late = await api.answerDecision("repair", "decline");
    expect(late.answer?.option_id).toBe("approve");
    expect((await api.dev!.state()).available.service_recovers).toBe(false);
  });

  it("record the surface that answered: an answer given in Telegram shows on the web with its origin", async () => {
    const api = createMockApi();
    await api.dev!.simulate("telegram_answer");
    const repair = find(await api.decisions(), "repair");
    expect(repair.state).toBe("answered");
    expect(repair.answer?.via).toBe("telegram");
    expect(repair.outcome?.text).toBe("Approved in Telegram");
  });

  it("are withdrawn, with the reason, when a recovery makes the question moot", async () => {
    const api = createMockApi();
    await api.dev!.simulate("service_recovers");
    const repair = find(await api.decisions(), "repair");
    expect(repair.state).toBe("withdrawn");
    expect(repair.withdrawn?.reason).toBe("Recovered without intervention");
    expect(repair.answer).toBeNull();
    const photo = await api.workItem("photo");
    expect(photo.domain_block?.kind === "incident" && photo.domain_block.proposal).toBeNull();
  });

  it("can be taken back while nothing depends on the answer yet", async () => {
    const api = createMockApi();
    const paid = await api.answerDecision("pay", "paid");
    expect(paid.undoable).toBe(true);
    const undone = await api.undoDecision("pay");
    expect(undone.state).toBe("open");
  });
});

describe("work items", () => {
  it("close by their own condition: a late receipt attaches to the done bill without reopening it", async () => {
    const api = createMockApi();
    await api.answerDecision("pay", "paid");
    expect((await api.workItem("inv-nov")).group).toBe("done");
    await api.dev!.simulate("receipt_clear");
    const bill = await api.workItem("inv-nov");
    expect(bill.group).toBe("done");
    expect(bill.status).toBe("Done · receipt filed");
    expect(find(await api.decisions(), "pay").undoable).toBe(false);
  });

  it("ask one question for an ambiguous receipt, answered once for both bills", async () => {
    const api = createMockApi();
    await api.answerDecision("pay", "paid");
    await api.dev!.simulate("receipt_ambiguous");
    const q = find(await api.decisions(), "rcpt");
    expect(q.state).toBe("open");
    expect(q.related_item_ids).toContain("canteen-nov");
    await api.answerDecision("rcpt", "canteen");
    expect(find(await api.decisions(), "rcpt").state).toBe("answered");
    expect((await api.workItem("canteen-nov")).status).toBe("Done · receipt filed");
    expect((await api.workItem("inv-nov")).group).toBe("done");
  });
});

describe("suggestions", () => {
  it("expire silently and keep the watch active", async () => {
    const api = createMockApi();
    expect(find(await api.suggestions(), "kestrel-offer").state).toBe("active");
    await api.dev!.simulate("advance_days");
    expect(find(await api.suggestions(), "kestrel-offer").state).toBe("expired");
    expect((await api.workItem("bike")).group).toBe("watching");
    expect((await api.decisions()).some((d) => d.item_id === "bike")).toBe(false);
  });
});

describe("source health", () => {
  it("keeps couldn't check apart from nothing new, with the last success", async () => {
    const api = createMockApi();
    const portal = find(await api.sources(), "portal");
    expect(portal.state).toBe("couldnt_check");
    expect(portal.last_ok_at).toBe("2026-11-30T18:04:00+01:00");
    expect(find(await api.sources(), "mailbox")).toMatchObject({ state: "ok", summary: "nothing new" });
    await api.fixSource("portal", "reconnect");
    expect(find(await api.sources(), "portal").state).toBe("ok");
    expect(find(await api.workflows(), "portal").state).toBe("active");
  });
});

describe("workflow edits", () => {
  it("activate an ordinary change as a new version with a diff and passing tests", async () => {
    const api = createMockApi();
    const e = await api.startEdit("childcare", "earlier");
    expect(e.phase).toBe("clarify");
    const review = await api.answerEdit(e.id, "all");
    expect(review.proposal?.classification).toBe("ordinary");
    expect(review.proposal?.permission_delta).toEqual([]);
    expect(review.proposal?.tests.every((t) => t.pass)).toBe(true);
    const done = await api.activateEdit(e.id, false);
    expect(done.phase).toBe("active");
    expect((await api.workflow("childcare")).version).toBe("v4");
    expect((await api.workItem("inv-nov")).facts.find((f) => f.key === "Reminder")?.value).toContain("moved by v4");
  });

  it("need an explicit grant when the permission delta is not empty", async () => {
    const api = createMockApi();
    const e = await api.startEdit("childcare", "delete");
    const review = await api.answerEdit(e.id, "trash");
    expect(review.proposal?.classification).toBe("new_permission");
    expect(review.proposal?.permission_delta.length).toBeGreaterThan(0);
    expect((await api.activateEdit(e.id, false)).phase).toBe("review");
    expect((await api.activateEdit(e.id, true)).phase).toBe("active");
    const wf = await api.workflow("childcare");
    expect(wf.permissions.may.find((p) => p.new)?.text).toBe("Move Régie confirmations to Trash");
  });

  it("revert to the previous version", async () => {
    const api = createMockApi();
    const e = await api.startEdit("childcare", "earlier");
    await api.answerEdit(e.id, "all");
    await api.activateEdit(e.id, false);
    await api.revertEdit(e.id);
    expect((await api.workflow("childcare")).version).toBe("v3");
  });
});

describe("datasets", () => {
  it("worst case rewrites prose but never identifiers or times", async () => {
    const api = createMockApi({ dataset: "worst" });
    const bill = await api.workItem("inv-nov");
    expect(bill.id).toBe("inv-nov");
    expect(bill.title).toBe("After-school care and canteen, Jean-Jaurès elementary · November 2026");
    expect(bill.facts.find((f) => f.key === "Amount")?.value).toBe("€1,148.60");
    expect(find(await api.sources(), "mailbox").label).toContain("@messagerie-familiale.example");
  });

  it("empty has no work, no decision and every source checked", async () => {
    const api = createMockApi({ dataset: "empty" });
    expect(await api.workItems()).toEqual([]);
    expect(await api.decisions()).toEqual([]);
    expect((await api.sources()).every((x) => x.state === "ok")).toBe(true);
    expect((await api.today()).needs_count).toBe(0);
  });

  it("notifies subscribers on every change, whoever made it", async () => {
    const api = createMockApi();
    let n = 0;
    const off = api.subscribe(() => n++);
    await api.dev!.simulate("advance_days");
    await api.answerDecision("pay", "paid");
    off();
    await api.dev!.simulate("reset");
    expect(n).toBe(2);
  });
});
