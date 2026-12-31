const { test } = require('node:test');
const assert = require('node:assert/strict');
const { bundledServerName, pickServerCommand, stopOldServer } = require('../out/tests/serverPath.js');

const base = { configured: 'nav', explicit: false, bundled: '/ext/bin/nav', bundledExists: false };

test('an explicit serverPath wins over the bundled binary', () => {
  assert.deepEqual(
    pickServerCommand({ ...base, configured: '/custom/nav', explicit: true, bundledExists: true }),
    { command: '/custom/nav', source: 'setting' },
  );
  // Setting it to plain "nav" is a deliberate request for PATH.
  assert.deepEqual(
    pickServerCommand({ ...base, explicit: true, bundledExists: true }),
    { command: 'nav', source: 'setting' },
  );
});

test('the bundled binary is used when the user set nothing', () => {
  assert.deepEqual(
    pickServerCommand({ ...base, bundledExists: true }),
    { command: '/ext/bin/nav', source: 'bundled' },
  );
});

test('a universal package falls back to nav on PATH', () => {
  assert.deepEqual(pickServerCommand(base), { command: 'nav', source: 'path' });
});

test('the bundled executable name follows the platform', () => {
  assert.equal(bundledServerName('win32'), 'nav.exe');
  assert.equal(bundledServerName('linux'), 'nav');
  assert.equal(bundledServerName('darwin'), 'nav');
});

test('Windows paths with spaces stay unquoted and preserve resolution precedence', () => {
  const bundled = 'C:\\Program Files\\WithNav\\bin\\nav.exe';
  const configured = 'C:\\My Tools\\nav.exe';
  const input = { configured, explicit: true, bundled, bundledExists: true };
  assert.deepEqual(pickServerCommand(input), { command: configured, source: 'setting' });
  assert.deepEqual(pickServerCommand({ ...input, explicit: false }),
    { command: bundled, source: 'bundled' });
  assert.deepEqual(pickServerCommand({ ...input, configured: 'nav', explicit: false, bundledExists: false }),
    { command: 'nav', source: 'path' });
});

/** `nav` as the extension asks it: the running server's build, its own version, and a stop. */
function fakeNav({ server, own = '0.17.0', busy = false }) {
  const calls = [];
  const run = async (args) => {
    calls.push(args.join(' '));
    if (args[0] === '--version') return `nav ${own}\n`;
    if (args[1] === 'status') {
      return server
        ? `WithNav server running: pid 4, port 5, url http://127.0.0.1:5, build ${server}, started at now\n`
        : 'no WithNav server is running for /data/withnav.db\n';
    }
    if (busy) throw new Error('server is busy with active sessions');
    return 'stopped WithNav server (pid 4)\n';
  };
  return { run, calls };
}
const stops = (nav) => nav.calls.includes('serve stop');

test('a server left by an earlier or another build is stopped, unforced', async () => {
  for (const server of ['0.16.1', '0.17.0-dev', '0.17.0-feat+abc.dirty']) {
    const nav = fakeNav({ server });
    assert.equal(await stopOldServer(nav.run), undefined);
    assert.ok(stops(nav), server);
  }
});

test('no server, the same build or a newer release is left alone', async () => {
  for (const server of [undefined, '0.17.0', '0.18.0', '0.17.1-dev']) {
    const nav = fakeNav({ server });
    await stopOldServer(nav.run);
    assert.ok(!stops(nav), String(server));
  }
});

test('a server that is working is not forced: its build is told', async () => {
  const nav = fakeNav({ server: '0.16.1', busy: true });
  assert.equal(await stopOldServer(nav.run), '0.16.1');
  assert.deepEqual(nav.calls.filter((call) => call.startsWith('serve stop')), ['serve stop']);
});
