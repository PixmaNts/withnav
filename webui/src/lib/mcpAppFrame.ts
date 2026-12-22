// The document an MCP App given as HTML runs in. What the Captain answers « while this app is
// open » is about the app's own document, and a page it went to would be heard as the app: its
// first script runs before anything tells the client that the document changed. So the app must not
// be able to go anywhere. Only the page around a frame can limit where it goes, and nav's own page
// must keep room for apps given as an address: this document stands between the two.

const attribute = (text: string) => text.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

/**
 * `html` in an inner frame that can load no address: `frame-src 'none'` refuses every one but
 * `srcdoc`, which the app is given as. Messages pass both ways unchanged, so the app still talks to
 * `parent`; a message from any other window, a frame the app nested included, goes nowhere. The
 * focus the client gives this document goes on to the app.
 */
export function appFrameDocument(html: string, title: string): string {
  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="frame-src 'none'">
<style>html, body { height: 100%; margin: 0; overflow: hidden; } iframe { display: block; width: 100%; height: 100%; border: 0; }</style>
<script>
addEventListener("message", (event) => {
  const app = document.querySelector("iframe").contentWindow;
  if (!event.source) return;
  if (event.source === app) parent.postMessage(event.data, "*");
  else if (event.source === parent) app.postMessage(event.data, "*");
});
// Once this event is over: Chromium ignores a focus moved while it is being given.
addEventListener("focus", () => setTimeout(() => document.querySelector("iframe").contentWindow.focus()));
</script>
</head>
<body><iframe sandbox="allow-scripts allow-forms" title="${attribute(title)}" srcdoc="${attribute(html)}"></iframe></body>
</html>`;
}
