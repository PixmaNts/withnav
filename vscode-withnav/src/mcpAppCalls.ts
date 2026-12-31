// The tool calls of one open MCP App. The server decides each one with the Captain's permission
// rules; where they leave it to him, it answers `mcp_approval_required`, and the question is asked
// here, one at a time, then the call is sent again with his answer. The browser page does the same
// in `webui/src/lib/mcpAppCalls.ts`.

/** The Captain's answer to a tool call an MCP App asks for. `closed`: the app closed while the
 *  question waited, so the Captain decided nothing. */
export type McpAppApproval = "once" | "while_open" | "refused" | "closed";

/** The `question` of a 409 `mcp_approval_required`; `permission` is the tool's name in the rules. */
export interface McpAppQuestion {
  server: string;
  tool: string;
  permission: string;
  why: string;
}

export const REFUSED = "The Captain refused this tool call.";
/** Calls that may wait for an answer at once: an app that polls must not pile up questions. */
const MAX_WAITING = 20;

/** A question on screen: what the server says of the call, with the arguments the app sent. */
export interface AskedCall extends McpAppQuestion {
  /** Unguessable: the page that answers also hosts the app's frame. */
  id: string;
  arguments: Record<string, unknown>;
}

export type SendCall = (name: string, args: Record<string, unknown>, approval?: McpAppApproval) => Promise<unknown>;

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
      if (answer !== "refused" && answer !== "closed") return this.send(name, args, answer);
      // Reported for the permission history only: the call does not run either way.
      void this.send(name, args, answer).catch(() => {});
      throw new Error(REFUSED);
    }
  }

  /** The Captain's answer to the question on screen. */
  answer(id: string, answer: McpAppApproval): void {
    const at = this.waiting.findIndex((w) => w.asked.id === id);
    const [answered] = at < 0 ? [] : this.waiting.splice(at, 1);
    if (!answered) return;
    answered.settle(answer);
    if (answer !== "once") {
      // Both answers are about the tool: its calls that already wait get the same one. Only
      // `while_open` is kept for its next calls.
      const { permission } = answered.asked;
      if (answer === "while_open") this.allowed.add(permission);
      const covered = this.waiting.filter((w) => w.asked.permission === permission);
      this.waiting = this.waiting.filter((w) => w.asked.permission !== permission);
      for (const call of covered) call.settle(answer);
    }
    this.show(this.waiting[0]?.asked ?? null);
  }

  /** The app is gone: everything that waits, and every question still to come, is refused. */
  close(): void {
    this.closed = true;
    if (!this.waiting.length) return;
    for (const call of this.waiting.splice(0)) call.settle("closed");
    this.show(null);
  }

  private async ask(question: McpAppQuestion, args: Record<string, unknown>): Promise<McpAppApproval> {
    if (this.closed) return "closed";
    if (this.allowed.has(question.permission)) return "while_open";
    // Not the Captain's refusal: it is not reported as his.
    if (this.waiting.length >= MAX_WAITING) throw new Error(`Refused: ${MAX_WAITING} calls of this app already wait for the Captain's answer.`);
    return new Promise((settle) => {
      this.waiting.push({ asked: { ...question, id: crypto.randomUUID(), arguments: args }, settle });
      if (this.waiting.length === 1) this.show(this.waiting[0]!.asked);
    });
  }
}

/** Read by shape: the backend's error class lives in another module than its interface. */
function questionOf(error: unknown): McpAppQuestion | undefined {
  const refusal = error as { reason?: unknown; question?: McpAppQuestion } | undefined;
  return refusal?.reason === "mcp_approval_required" ? refusal.question : undefined;
}
