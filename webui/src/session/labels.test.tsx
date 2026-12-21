// @vitest-environment jsdom
// The words a chat uses for its own agent and conversations: nav's by default, the product's where
// it provides its own (the assistant's in French).
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HttpError, permissionAnswerError } from "../api/errors";
import { Composer } from "../components/Composer";
import { PermissionCard } from "../components/PermissionCard";
import { SessionRows } from "../components/SessionRows";
import { ChatLabelsContext, NAV_LABELS, type ChatLabels } from "./labels";
import type { Permission } from "./reducer";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { if (root) act(() => root!.unmount()); root = null; document.body.replaceChildren(); });

const OTHER: ChatLabels = {
  placeholder: "Votre message…  /skill",
  queued: "En file : lu à la fin de ce tour",
  reviewing: "Relecture en cours…",
  allowedByReview: "Autorisé une fois par la relecture.",
  deniedFollowUp: "Une autre voie sera proposée.",
  alreadyStarted: "Déjà lancé par la relecture.",
  untitled: "Conversation sans titre",
  deleteConversation: "Supprimer la conversation",
};

function render(node: ReactNode, labels?: ChatLabels) {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(labels ? <ChatLabelsContext.Provider value={labels}>{node}</ChatLabelsContext.Provider> : node));
  return host;
}

const composer = (running: boolean) => (
  <Composer agent="build" modelLabel="m" pickerOpen={false} running={running} context={null} serverCommands={[]} error={null}
    onOpenModels={vi.fn()} onToggleAgent={vi.fn()} onSend={vi.fn(async () => true)} onServerCommand={vi.fn(async () => {})} onClientCommand={vi.fn()} onStop={vi.fn()} onError={vi.fn()} />
);

it("keeps nav's composer words by default and takes the product's", () => {
  expect(render(composer(false)).querySelector("textarea")!.placeholder).toBe("What course would you like to set?  /skill  /command");
  act(() => root!.unmount()); root = null;
  const host = render(composer(false), OTHER);
  expect(host.querySelector("textarea")!.placeholder).toBe("Votre message…  /skill");
});

const perm: Permission = { requestId: "r", toolCallId: "c", tool: "skill", agent: "coordinator", reason: "", scope: { kind: "", value: "" }, arguments: "{}" };

it("words the review and a denial after the product's agent", () => {
  const nav = render(<><PermissionCard perm={{ ...perm, review: { state: "reviewing" } } as Permission} onAnswer={async () => {}} /><PermissionCard perm={{ ...perm, resolution: "reject" } as Permission} onAnswer={async () => {}} /></>);
  expect(nav.textContent).toContain("Metacognition is reviewing…");
  expect(nav.textContent).toContain("Denied. Nav proposes an alternative.");
  act(() => root!.unmount()); root = null;
  const other = render(<><PermissionCard perm={{ ...perm, review: { state: "reviewing" } } as Permission} onAnswer={async () => {}} /><PermissionCard perm={{ ...perm, resolution: "allow_once", approvedBy: "metacognition" } as Permission} onAnswer={async () => {}} /><PermissionCard perm={{ ...perm, resolution: "reject" } as Permission} onAnswer={async () => {}} /></>, OTHER);
  expect(other.textContent).toContain("Relecture en cours…");
  expect(other.textContent).toContain("Autorisé une fois par la relecture.");
  expect(other.textContent).toContain("Denied. Une autre voie sera proposée.");
  expect(other.textContent).not.toMatch(/Metacognition|Nav /);
});

it("names an untitled conversation and its delete button with the product's words", () => {
  const row = { id: "c1", title: null, created_at: "", updated_at: "", message_count: 1, agent: "coordinator", model: "m", variant: null, live: true, read_only: false, resume_disabled_reason: null };
  const nav = render(<SessionRows rows={[row]} selected={null} onOpen={vi.fn()} onDelete={vi.fn()} />);
  expect(nav.querySelector(".sess .title")!.textContent).toBe("Untitled session");
  expect(nav.querySelector(".sess-del")!.getAttribute("aria-label")).toBe("Delete session Untitled session");
  act(() => root!.unmount()); root = null;
  const other = render(<SessionRows rows={[row]} selected={null} onOpen={vi.fn()} onDelete={vi.fn()} />, OTHER);
  expect(other.querySelector(".sess .title")!.textContent).toBe("Conversation sans titre");
  expect(other.querySelector(".sess-del")!.getAttribute("aria-label")).toBe("Supprimer la conversation Conversation sans titre");
  expect(other.querySelector(".sess-del")!.getAttribute("title")).toBe("Supprimer la conversation (Del)");
});

it("tells an already-started call in the product's words", () => {
  const started = new HttpError(409, "x", "permission_already_started");
  expect(permissionAnswerError(started).message).toBe("Already started by Metacognition — it ran once.");
  expect(permissionAnswerError(started, OTHER).message).toBe("Déjà lancé par la relecture.");
  expect(NAV_LABELS.alreadyStarted).toBe("Already started by Metacognition — it ran once.");
});
