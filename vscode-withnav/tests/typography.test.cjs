const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

test('settings follow the editor font and scale secondary text', () => {
  const css = fs.readFileSync(path.join(__dirname, '../src/webview/settings.css'), 'utf8');
  assert.match(css, /font(?:-size)?: var\(--(?:vscode-editor-font-size|nav-font-size)/);
  assert.doesNotMatch(css, /font-size:\s*[\d.]+px/);
});
