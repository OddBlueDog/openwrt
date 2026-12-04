// Which log lines the Logs page shows red or amber: a kernel Oops is red,
// the ramoops (crash-keeping memory) lines every boot prints are not.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { severity } from '../src/features/logs/lines.ts';

test('the boot lines about ramoops are not errors', () => {
  assert.equal(
    severity(
      '[    0.000000] OF: reserved mem: 0x0000000042ff0000..0x0000000042ffffff (64 KiB) map non-reusable ramoops@42ff0000',
    ),
    undefined,
  );
  assert.equal(severity('[    1.234567] pstore: Registered ramoops as persistent store backend'), undefined);
  assert.equal(severity('[    1.234600] ramoops: using 0x10000@0x42ff0000, ecc: 0'), undefined);
});

test('a kernel Oops and panic are errors', () => {
  assert.equal(severity('[  812.004211] Internal error: Oops: 0000000096000004 [#1] SMP'), 'error');
  assert.equal(severity('[  812.100000] Kernel panic - not syncing: Oops: Fatal exception'), 'error');
  assert.equal(severity('[  812.004100] BUG: KFENCE: use-after-free read in mt76_rx'), 'error');
});

test('failures, errors and warnings keep their colours', () => {
  assert.equal(severity('Thu Dec  3 06:58:52 2026 daemon.notice hostapd: handle_probe_req: send failed'), 'error');
  assert.equal(severity('Thu Dec  3 06:00:00 2026 daemon.err odhcpd[1]: No default route'), 'error');
  assert.equal(severity('Thu Dec  3 06:00:00 2026 kern.warn kernel: [  9.1] something'), 'warning');
  assert.equal(severity('phy1-ap0: RADAR-DETECTED freq=5260'), 'warning');
  assert.equal(
    severity('kern.info kernel: [83451.022360] mt798x-wmac 18000000.wifi: phy0: 7 rx frames dropped in the last 60 s'),
    undefined,
  );
});
