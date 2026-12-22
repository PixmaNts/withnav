// The tool calls of one open MCP App. The server decides each one with the Captain's permission
// rules; where they leave it to him, it answers `mcp_approval_required`, and the question is asked
// here, one at a time, then the call is sent again with his answer. The browser page does the same
// in `webui/src/lib/mcpAppCalls.ts`.

import type { McpAppApproval, McpAppQuestion } from "./chatProtocol";

export const REFUSED = "The Captain refused this tool call.";

/** A question on screen: what the server says of the call, with the arguments the app sent. */
export interface AskedCall extends McpAppQuestion {
  id: number;
  arguments: Record<string, unknown>;
}

export type SendCall = (name: string, args: Record<string, unknown>, approval?: McpAppApproval) => Promise<unknown>;

/** Never reused, so an answer to a question of a replaced document can match no other. */
let nextQuestion = 1;

export class McpAppCalls {
  private waiting: { asked: AskedCall; settle: (answer: McpAppApproval) => void }[] = [];
  private closed = false;

  /**
   * `allowed` holds the tools the Captain allowed while this app stays open, by permission name;
   * `show` draws the question to answer now, or removes it.
   */
  constructor(
    private readonly send: SendCall,
    private readonly allowed: Set<string>,
    private readonly show: (asked: AskedCall | null) => void,
  ) {}

  /** Runs one call of the app; rejects with what the app is told when it did not run. */
  async call(name: string, args: Record<string, unknown>): Promise<unknown> {
    try {
      return await this.send(name, args);
    } catch (error) {
      const question = questionOf(error);
      if (!question) throw error;
      const answer = await this.ask(question, args);
      if (answer !== "refused") return this.send(name, args, answer);
      // Reported for the permission history only: the call does not run either way.
      void this.send(name, args, "refused").catch(() => {});
      throw new Error(REFUSED);
    }
  }

  /** The Captain's answer to the question on screen. */
  answer(id: number, answer: McpAppApproval): void {
    const at = this.waiting.findIndex((w) => w.asked.id === id);
    const [answered] = at < 0 ? [] : this.waiting.splice(at, 1);
    if (!answered) return;
    answered.settle(answer);
    if (answer === "while_open") {
      const { permission } = answered.asked;
      this.allowed.add(permission);
      const covered = this.waiting.filter((w) => w.asked.permission === permission);
      this.waiting = this.waiting.filter((w) => w.asked.permission !== permission);
      for (const call of covered) call.settle("while_open");
    }
    this.show(this.waiting[0]?.asked ?? null);
  }

  /** The app is gone: everything that waits, and every question still to come, is refused. */
  close(): void {
    this.closed = true;
    if (!this.waiting.length) return;
    for (const call of this.waiting.splice(0)) call.settle("refused");
    this.show(null);
  }

  private ask(question: McpAppQuestion, args: Record<string, unknown>): Promise<McpAppApproval> {
    if (this.closed) return Promise.resolve("refused");
    if (this.allowed.has(question.permission)) return Promise.resolve("while_open");
    return new Promise((settle) => {
      this.waiting.push({ asked: { ...question, id: nextQuestion++, arguments: args }, settle });
      if (this.waiting.length === 1) this.show(this.waiting[0]!.asked);
    });
  }
}

/** Read by shape: the backend's error class lives in another module than its interface. */
function questionOf(error: unknown): McpAppQuestion | undefined {
  const refusal = error as { reason?: unknown; question?: McpAppQuestion } | undefined;
  return refusal?.reason === "mcp_approval_required" ? refusal.question : undefined;
}
