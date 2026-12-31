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
 * and refuses the new `nav lsp`. Stops it when its version is older: the editor shares that server
 * with the terminal and nav web, so another build of this version or a newer one is theirs to stop.
 * Unforced: `serve stop` refuses while a turn runs or waits for an authorisation. `run` runs `nav`
 * and gives its output. Returns what to tell when a server of another build stays.
 */
export async function stopOldServer(run: (args: string[]) => Promise<string>, nav: string): Promise<string | undefined> {
  let server: string | undefined;
  let older = false;
  try {
    server = /, build ([^,\s]+),/.exec(await run(["serve", "status"]))?.[1];
    if (!server) return undefined;
    const own = (await run(["--version"])).trim().split(" ").pop()!;
    if (server === own) return undefined;
    older = release(server).localeCompare(release(own), undefined, { numeric: true }) < 0;
    if (!older) return `the running server is nav ${server}, not ${own}. Run "${nav}" serve stop, then reload the window.`;
    await run(["serve", "stop"]);
    return undefined;
  } catch {
    // Without a `nav` to ask, starting the client says what is wrong.
    return server && `the server of nav ${server} is working or waits for an authorisation. Reload the window once it has finished, or stop it now with "${nav}" serve stop --force`;
  }
}
