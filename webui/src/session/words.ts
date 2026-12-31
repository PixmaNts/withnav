// Every other word of the chat: the composer, the model picker, the skill palette, tool rows, the
// transcript, permission and question cards, and the lines the stream adds. nav web keeps its own
// (NAV_WORDS, the default); another product provides all of them through `ChatLabels.words`.

/** Where a model or variant assignment comes from, as the server names it. */
export type AssignmentSource = string;

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

const SOURCE_LABEL: Record<string, string> = {
  config: "config.json",
  header: "its agent file",
  default_agent: "the default agent",
  parent: "its parent session",
  layer_preference: "the layer preference",
  model_default: "the model's default",
  override: "a session override",
};

import type { ContextSnapshot } from "../api/types";
import { elapsed, tokens } from "../lib/format";

export const NAV_WORDS = {
  /** An agent's name where the product has its own; null keeps nav's crew badge. */
  agentName: (_id: string): string | null => null,
  cancel: "Cancel",
  /** A code block's button, colours and label; null: the block stays plain. */
  code: { copy: "Copy", copied: "Copied", mermaid: "Mermaid diagram source" } as { copy: string; copied: string; mermaid: string } | null,
  composer: {
    commands: "Commands",
    commandRows: {
      new: { description: "Start a new session in this workspace", args: "[agent]" },
      model: { description: "Choose the model and variant for this session", args: "[model]" },
      skill: { description: "Load a skill with your message", args: "<name> [request]" },
      skills: { description: "Browse the skills of this session", args: "" },
      theme: { description: "Choose the colour theme", args: "" },
    },
    message: "Message cognition",
    notHere: (name: string) => `/${name} is not a command here. Start the line with // to send it as text.`,
    takesNoArguments: (name: string) => `/${name} takes no arguments`,
    skillUsage: "usage: /skill <name> [request]",
    /** The message sent for `/skill <name>` without a request. */
    applySkill: (skill: string) => `Apply the ${skill} skill.`,
    switchAgent: "Choose the agent (Tab on an empty message switches between work and route planning)",
    model: "Model and variant for this session",
    delegate: "Delegate",
    delegateHint: "Ask Nav to do this work itself instead of guiding you through it",
    contextHint: (estimate: string, window: string, budget: string) => `Estimate of the next request: ${estimate} of a ${window} window (input budget ${budget}).`,
    /** What the gauge's hover adds; `null` where the product keeps to the one line. */
    contextDetail: ((context: ContextSnapshot) => {
      const b = context.breakdown;
      const used = context.last_usage;
      return [
        `System: ${tokens(b.system ?? 0)}`, `Rules: ${tokens(b.rules ?? 0)}`, `Skills catalog: ${tokens(b.skills_catalog ?? 0)}`, `Tools: ${tokens(b.tools ?? 0)}`, `Messages: ${tokens(b.messages ?? 0)}`,
        `Output reserve: ${tokens(context.output_reserve ?? 0)}`, `Safety margin: ${tokens(context.margin ?? 0)}`,
        `Last request · provider count: ${used ? `${tokens(used.prompt_tokens)} prompt + ${tokens(used.completion_tokens)} completion` : "—"}`,
      ].join("\n");
    }) as ((context: ContextSnapshot) => string) | null,
    stop: "Stop",
    stopHint: "Stop the session (the next message resumes it)",
    send: "Send",
    imagesRefused: "Images cannot be sent in this conversation.",
    readOnly: "This conversation is read-only.",
  },
  picker: {
    title: "Model for this session",
    search: "Search models",
    close: "Close",
    list: "Chat models",
    noMatch: "No model matches this search.",
    noModels: "The server lists no chat models.",
    groupCount: (count: number) => `${count} models`,
    direct: "(direct)",
    variants: (names: string) => `variants: ${names}`,
    noVariants: "no variants",
    tools: "tools",
    parallel: "parallel",
    active: "Active",
    unassigned: "unassigned",
    variant: "Variant",
    off: "off",
    offHint: "No variant",
    noneOffered: "none offered",
    noneForModel: "No variants for this model.",
    source: (source: AssignmentSource) => SOURCE_LABEL[source] ?? source,
    switchToEdit: (agent: string) => `Switch the session to ${agent} to change its model here.`,
    noOwnModel: (agent: string) => `${agent} has no model of its own in config.json.`,
    overriddenDetail: (agent: string, model: string) => `Session override for ${agent}; config.json keeps ${model}.`,
    sameAs: (source: string, agent: string) => `Same as ${source} → agents.${agent}.`,
    overriddenFoot: (agent: string) => `session override · agent ${agent} · config.json unchanged`,
    foot: (agent: string, source: string | null, configured: boolean) => `agent ${agent} · from ${source ?? "the server"}${configured ? ` → agents.${agent}.model` : ""}`,
    backToConfig: "Back to config",
    notActive: (agent: string) => `agent ${agent} · not active in this session`,
    switchTo: (agent: string) => `Switch to ${agent}`,
  },
  palette: {
    back: "Back",
    escape: "esc",
    noMatch: "Nothing matches.",
    nothing: "Nothing here.",
  },
  tools: {
    lines: (count: number) => plural(count, "line", "lines"),
    matches: (count: number) => plural(count, "match", "matches"),
    files: (count: number) => plural(count, "file", "files"),
    tools: (count: number) => plural(count, "tool", "tools"),
    done: "done",
    running: "running",
    denied: "denied",
    interrupted: "interrupted",
    failed: "failed",
    instinct: "auto · instinct",
    metacognition: "auto · metacognition",
    captain: "approved · Captain",
    openApp: "Open App",
    openAppHint: (server: string, tool: string) => `Open ${server} (${tool}) in side panel`,
    preview: (name: string, index: number) => `Enlarge ${name} preview ${index}`,
    enlarge: "Enlarge",
    shrink: "Shrink",
    openChild: (agent: string) => `Open @${agent}`,
  },
  transcript: {
    /** How long a finished turn took; null: not shown. */
    duration: elapsed as ((ms: number) => string) | null,
    delegation: "Delegation",
    skill: (name: string) => `skill ${name}`,
    thinking: "Thinking. This can take a minute.",
    reasoning: "Reasoning",
    question: "Question",
    failed: (error: string | undefined) => error || "The turn failed.",
    stopped: "Stopped.",
    model: (model: string) => `Model: ${model}`,
    variant: (variant: string | null) => `Variant: ${variant ?? "off"}`,
    agent: (agent: string, model: string) => `Agent: ${agent} · ${model}`,
    compacted: (before: string, after: string) => `Context compacted: about ${before} → ${after} tokens`,
    outOfSteps: (limit: number | undefined) => `Paused: this turn used all its steps${limit === undefined ? "" : ` (limit: ${limit})`}.`,
    watchdog: (reason: string) => `Paused by the watchdog: ${reason}`,
  },
  permission: {
    /** The runtime's reason for a question, as the product says it. */
    reason: (reason: string) => reason,
    group: (agent: string, tool: string) => `Permission: ${agent} wants to use ${tool}`,
    shortened: "Arguments shortened by the server; the full call is not shown.",
    replaceAll: "Replaces every occurrence of the old text.",
    run: "Run",
    write: "Write",
    edit: "Edit",
    once: "Allow once",
    reject: "Reject",
    rejectMessage: "Reject message (optional)",
    tooLong: "Reject message must be at most 2048 UTF-8 bytes",
    bytes: (used: number) => `${used} / 2048 UTF-8 bytes`,
    hold: "Hold for me",
    ignore: "Ignore",
    sending: "Sending…",
    inParent: "Waiting for an answer in the parent conversation.",
    reviewCancelled: "Review cancelled: you answered first.",
    reliedOn: (basis: string) => `Relied on: ${basis}`,
    consequence: (consequence: string) => `Consequence: ${consequence}`,
    waitingForYou: "Waiting for you",
    held: "Held for you: the review stopped.",
    noReview: "No review; your call.",
    allowedOnce: "Allowed once.",
    allowedSkill: "Allowed this user skill's script on this machine.",
    allowedConfig: "Allowed WithNav config for this session.",
    allowedSite: "Allowed for this site.",
    allowedFolder: "Allowed for this folder.",
    notSaved: (why: string | undefined) => `Always not saved: ${why ?? "unknown error"}; ran once`,
    allowedAlways: "Allowed always.",
    denied: "Denied.",
    cancelled: "Cancelled: the turn stopped before an answer.",
    expired: "Expired: the session restarted.",
    ignored: "Not answered: the call did not run.",
    stale: "This request is no longer waiting: it was answered, cancelled or expired.",
  },
  question: {
    title: "Question",
    answered: "Answered",
    recommended: "Recommended",
    other: "Other answer…",
    send: "Send",
    ignore: "Ignore",
    ignored: "Not answered.",
    sending: "Sending…",
    inParent: "Waiting for an answer in the parent conversation.",
    readOnly: "This conversation is read-only.",
  },
};

export type ChatWords = typeof NAV_WORDS;
