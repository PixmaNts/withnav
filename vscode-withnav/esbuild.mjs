import esbuild from "esbuild";

const production = process.argv.includes("--production");
const watch = process.argv.includes("--watch");

async function main() {
  const ctx = await esbuild.context({
    entryPoints: ["src/extension.ts"],
    bundle: true,
    format: "cjs",
    minify: production,
    sourcemap: !production,
    sourcesContent: false,
    platform: "node",
    outfile: "out/extension.js",
    external: ["vscode"],
    logLevel: "info",
  });
  // nav web's chat as the side panel; its packages resolve in webui/node_modules.
  const web = await esbuild.context({
    entryPoints: ["../webui/src/vscode/main.tsx"],
    bundle: true,
    outdir: "out/web",
    platform: "browser",
    format: "iife",
    jsx: "automatic",
    define: { "process.env.NODE_ENV": '"production"' },
    minify: production,
    sourcemap: !production,
    sourcesContent: false,
    logLevel: "info",
  });
  const settings = await esbuild.context({
    entryPoints: ["src/webview/settings.ts", "src/webview/settings.css"],
    bundle: true,
    outdir: "out",
    platform: "browser",
    format: "iife",
    minify: production,
    sourcemap: !production,
    sourcesContent: false,
    logLevel: "info",
  });
  const contexts = [ctx, web, settings];
  if (watch) {
    await Promise.all(contexts.map((c) => c.watch()));
  } else {
    await Promise.all(contexts.map((c) => c.rebuild()));
    await Promise.all(contexts.map((c) => c.dispose()));
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
