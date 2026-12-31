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
function fakeNav({ server, own = '0.17.0', refuses = false }) {
  const calls = [];
  const run = async (args) => {
    calls.push(args.join(' '));
    if (args[0] === '--version') return `nav ${own}\n`;
    if (args[1] === 'status') {
      return server
        ? `WithNav server running: pid 4, port 5, url http://127.0.0.1:5, build ${server}, started at now\n`
        : 'no WithNav server is running for /data/withnav.db\n';
    }
    if (refuses) throw new Error('server is busy with active sessions');
    return 'stopped WithNav server (pid 4)\n';
  };
  return { run, calls };
}
const stops = (nav) => nav.calls.filter((call) => call.startsWith('serve stop'));
const ask = (nav) => stopOldServer(nav.run, '/ext/bin/nav');

test('the server of an older version is stopped, unforced, whatever its build', async () => {
  for (const server of ['0.16.1', '0.16.1-feat+abc.dirty', '0.9.0']) {
    const nav = fakeNav({ server });
    assert.equal(await ask(nav), undefined);
    assert.deepEqual(stops(nav), ['serve stop'], server);
  }
});

test('no server or the same build is left alone, without a word', async () => {
  for (const server of [undefined, '0.17.0']) {
    const nav = fakeNav({ server });
    assert.equal(await ask(nav), undefined);
    assert.deepEqual(stops(nav), [], String(server));
  }
});

test('another build of this version or a newer one is left running, with how to stop it', async () => {
  for (const server of ['0.17.0-dev', '0.17.0-feat+abc.dirty', '0.17.1-dev', '0.18.0']) {
    const nav = fakeNav({ server });
    const said = await ask(nav);
    assert.deepEqual(stops(nav), [], server);
    assert.ok(said.includes(server) && said.includes('"/ext/bin/nav" serve stop') && !said.includes('--force'), said);
  }
});

test('an older server that is working or waits for an authorisation is not forced: it is told', async () => {
  const nav = fakeNav({ server: '0.16.1', refuses: true });
  const said = await ask(nav);
  assert.deepEqual(stops(nav), ['serve stop']);
  assert.ok(said.includes('0.16.1') && said.includes('authorisation') && said.includes('serve stop --force'), said);
});
