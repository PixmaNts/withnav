/** Where the language server command came from. */
export type ServerSource = "setting" | "bundled" | "path";

export interface ServerChoice {
  command: string;
  source: ServerSource;
}

/** Executable shipped by a platform-specific package. */
export function bundledServerName(platform: string): string {
  return platform === "win32" ? "nav.exe" : "nav";
}

/**
 * Picks the server command: a path the user set wins, then the binary shipped inside a
 * platform-specific package, then `nav` from PATH. Kept free of the editor API so the order
 * is testable; a universal package has no bundled binary and so falls through to PATH.
 */
export function pickServerCommand(input: {
  configured: string;
  explicit: boolean;
  bundled: string;
  bundledExists: boolean;
}): ServerChoice {
  if (input.explicit) {
    return { command: input.configured, source: "setting" };
  }
  if (input.bundledExists) {
    return { command: input.bundled, source: "bundled" };
  }
  return { command: input.configured, source: "path" };
}

/** The release `x.y.z` of a build, without the branch and commit a local build adds. */
const release = (build: string) => build.split(/[-+]/)[0];

/**
 * The session server outlives the editor, so the one of the version before an update is still there,
 * and refuses the new `nav lsp`. Stops it unless it is a newer release; unforced, so a server with a
 * turn running refuses. `run` runs `nav` and gives its output. Returns the build that could not be stopped.
 */
export async function stopOldServer(run: (args: string[]) => Promise<string>): Promise<string | undefined> {
  let server: string | undefined;
  try {
    server = /, build ([^,\s]+),/.exec(await run(["serve", "status"]))?.[1];
    if (!server) return undefined;
    const own = (await run(["--version"])).trim().split(" ").pop()!;
    if (server === own || release(server).localeCompare(release(own), undefined, { numeric: true }) > 0) return undefined;
    await run(["serve", "stop"]);
    return undefined;
  } catch {
    // Without a `nav` to ask, starting the client says what is wrong.
    return server;
  }
}
