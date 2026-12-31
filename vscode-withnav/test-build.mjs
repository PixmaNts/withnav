import { build } from "esbuild";

await build({
  entryPoints: ["src/extension.ts", "src/server.ts", "src/chatPanel.ts", "src/mcpAppPanel.ts", "src/reveal.ts", "src/reflex.ts", "src/serverPath.ts", "src/settings.ts", "src/settingsProtocol.ts", "src/settingsHtml.ts", "src/settingsHost.ts", "src/settingsView.ts", "src/webview/settingsModel.ts", "src/imageHtml.ts"],
  bundle: true,
  platform: "node",
  format: "cjs",
  outdir: "out/tests",
  external: ["vscode", "vscode-languageclient", "vscode-languageclient/*", "vscode-languageclient/node"],
});
