const { test } = require("node:test");
const assert = require("node:assert/strict");
const { imageHtml } = require("../out/tests/imageHtml.js");

test("the image panel shows only an image data URL, escapes the name and runs no script", () => {
  const ok = imageHtml("<b>shot</b>", "data:image/png;base64,iVBORw0K");
  assert.match(ok, /src="data:image\/png;base64,iVBORw0K"/);
  assert.match(ok, /alt="&lt;b&gt;shot&lt;\/b&gt;"/);
  assert.match(ok, /default-src 'none'; img-src data:;/);
  assert.doesNotMatch(ok, /script-src/);
  assert.match(imageHtml("x", "javascript:alert(1)"), /src=""/);
  assert.match(imageHtml("x", "data:image/svg+xml;base64,PHN2Zz4="), /src=""/);
});
