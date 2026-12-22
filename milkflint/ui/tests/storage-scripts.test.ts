// USB storage's own firewall table, as its init script writes it, with a
// pretend uci and nft: which devices' traffic it leaves to the firewall,
// and that it goes when neither service is on.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { DEVICE } from '../src/features/tailscale/sections.ts';
import { OVPN_SERVER, WG_SERVER } from '../src/features/vpn-running.ts';

const init = readFileSync(
  fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/storage/init', import.meta.url)),
  'utf8',
);

/** What guard hands nft, on a router whose main network is on `device`: a ruleset, or its arguments. */
function guard(on: boolean, device = 'br-lan'): string {
  const root = mkdtempSync(join(tmpdir(), 'storage-'));
  try {
    const log = join(root, 'nft.log');
    const nft = join(root, 'nft');
    writeFileSync(nft, `#!/bin/sh\necho "nft $*" >> ${log}\n[ "$1" != -f ] || cat >> ${log}\n`);
    chmodSync(nft, 0o755);
    writeFileSync(
      join(root, 'run.sh'),
      `${init}\non() { [ ${on ? '1' : '0'} = 1 ]; }\nmain_dev() { echo '${device}'; }\nguard\n`,
    );
    execFileSync('/bin/sh', [join(root, 'run.sh')], {
      env: { PATH: `${root}:/usr/bin:/bin` },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    return existsSync(log) ? readFileSync(log, 'utf8') : '';
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('the main network, Remote access and the tailnet are left to the firewall; the rest is kept out', () => {
  const rules = guard(true, 'br-lan.1');
  const let_in = /iifname \{ (.*) \} return/.exec(rules)?.[1]?.split(', ');
  assert.deepEqual(
    let_in,
    ['lo', 'br-lan.1', WG_SERVER, OVPN_SERVER, DEVICE].map((d) => `"${d}"`),
  );
  assert.match(rules, /tcp th dport \{ 139, 445, .* \} counter drop/);
  assert.ok(rules.indexOf('return') < rules.indexOf('drop'));
});

test('with neither on, the table goes', () => {
  assert.equal(guard(false).trim(), 'nft delete table inet milkflint_storage');
});
