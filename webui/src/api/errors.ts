// The error of a refused or unreachable request, shared by every transport of the chat: nav's
// bearer client and the assistant's cookie client both throw it, so `instanceof` checks (resume,
// permission refusals, query retries) hold whichever client made the request.

export class HttpError extends Error {
  constructor(
    readonly status: number,
    message: string,
    readonly reason?: string,
    /** The parsed JSON error body, for routes that answer with more than `error` and `reason`. */
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    readonly body?: any,
  ) {
    super(message);
  }
}

/**
 * What an answer's refusal tells the Captain. A request answered elsewhere is stale; a call the
 * review already allowed is never described as undone.
 */
export function permissionAnswerError(error: unknown, labels: { alreadyStarted: string; words?: { permission: { stale: string } } } = { alreadyStarted: "Already started by Metacognition — it ran once." }): Error {
  if (!(error instanceof HttpError) || error.status !== 409) return error instanceof Error ? error : new Error(String(error));
  if (error.reason === "permission_stale") return new Error(labels.words?.permission.stale ?? "This request is no longer waiting: it was answered, cancelled or expired.");
  if (error.reason === "permission_already_started") return new Error(labels.alreadyStarted);
  return error;
}
