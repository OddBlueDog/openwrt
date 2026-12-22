// Exercise the recording through the same response schemas the pages use.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test, type TestContext } from 'node:test';
import { z } from 'zod';
import { FakeRouter } from '@/demo/fake-router';
import { recordingSchema } from '@/demo/recording';
import { loadClients } from '@/features/clients/api';
import { getSensorHistory, getHomeHistory } from '@/features/dashboard/api';
import { getUsage } from '@/features/data-statistics/api';
import { totals } from '@/features/data-statistics/model';
import { getHistory as trafficHistory } from '@/features/data-statistics/history';
import { getLastLookups, getStatus, getCatalog, getHours } from '@/features/dnsfilter/api';
import { getHistory as qualityHistory } from '@/features/network-quality/api';
import { getCakeRtt } from '@/features/sqm/api';
import { getExitNodes, getStatus as tailscaleStatus, loadTailscale, login } from '@/features/tailscale/api';
import { toChanges } from '@/features/tailscale/build';
import { getTuningStatus } from '@/features/tuning/api';
import { getBoard } from '@/lib/api/system';
import { getStats } from '@/lib/api/stats';
import { applyChanges } from '@/lib/api/uci';

const recording = recordingSchema.parse(JSON.parse(readFileSync(new URL('../demo/recording.json', import.meta.url), 'utf8')));
const calls = z.array(
  z.object({ id: z.number(), params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]) }),
);

/** The app's calls answered by the demo's router from here on. */
function demoRouter(t: TestContext): void {
  const demo = new FakeRouter(recording);
  t.mock.method(globalThis, 'fetch', (_url: unknown, init: RequestInit) => {
    const batch = calls.parse(JSON.parse(typeof init.body === 'string' ? init.body : '[]'));
    return Promise.resolve(
      Response.json(
        batch.map(({ id, params: [, object, method, args] }) => ({
          jsonrpc: '2.0',
          id,
          result: demo.answer(object, method, args),
        })),
      ),
    );
  });
}

test('the published demo supplies the main pages without contacting a router', async (t) => {
  demoRouter(t);
  assert.equal((await getBoard()).release?.version, '1.0.0b9');
  assert.ok((await getHomeHistory()).samples.length > 1);
  const stats = await getStats();
  const history = await getSensorHistory();
  assert.ok(stats.temperatures.length > 0);
  for (const { name } of stats.temperatures) assert.ok(history.samples.some((s) => s.c[name] !== undefined));
  assert.equal((await getTuningStatus()).tx_tokens?.mode, 'indexed');
  assert.equal((await getCakeRtt()).track, true);

  assert.ok((await getStatus()).enabled);
  assert.ok((await getCatalog()).lists.some((l) => l.on));
  assert.ok((await getHours()).hours.some((h) => h.blocked > 0));
  const recent = await getLastLookups(50);
  assert.ok(recent.rows.length > 0);
  for (const row of recent.rows) assert.match(row.name, /\.example$/);

  for (const [span, step] of [
    [86400, 120],
    [604800, 900],
  ] as const) {
    const quality = await qualityHistory(span, step);
    assert.equal(quality.buckets.length, span / step);
    assert.ok(quality.buckets.every((b) => b.internet && b.dns && b.routes?.['uk']));
  }
  // The demo interpolates counters each millisecond. Compare both views at one instant.
  const sampleAt = Date.now();
  t.mock.method(Date, 'now', () => sampleAt);
  const [devices, apps] = await Promise.all([getUsage('', 'mac'), getUsage('', 'layer7')]);
  assert.ok(apps.length > 1);
  assert.deepEqual(totals(devices), totals(apps));
  const all = await trafficHistory();
  const mac = devices[0]?.key;
  assert.ok(mac !== undefined);
  const one = await trafficHistory(mac);
  assert.deepEqual(Object.keys(one.windows), [mac]);
  assert.deepEqual(one.windows[mac], all.windows[mac]);
  assert.equal(
    one.series.reduce((total, [, down]) => total + down, 0),
    all.windows[mac]?.h24[0],
  );
});

test('the demo’s wired devices are each on a port, and its Wi-Fi devices on none', async (t) => {
  demoRouter(t);
  const online = (await loadClients()).devices.filter((d) => d.online);
  const wired = online.filter((d) => d.wifi === undefined);
  assert.ok(wired.length > 1 && wired.length < online.length);
  for (const d of online) assert.equal(d.wired !== undefined, d.wifi === undefined, d.name);
  assert.deepEqual(new Set(wired.map((d) => d.wired?.shared)), new Set([true, false]));
});

test('the demo’s Tailscale is set up, signed in and shared as on a router', async (t) => {
  demoRouter(t);
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  assert.equal((await tailscaleStatus()).state, 'off');
  const first = await loadTailscale();
  assert.equal(first.setUp, false);
  await applyChanges(toChanges({ ...first.form, enabled: true, share: true }, first));
  assert.notEqual(await login({}), null);
  assert.equal((await tailscaleStatus()).state, 'needs_login');
  now += 9000;
  const signedIn = await tailscaleStatus();
  assert.equal(signedIn.state, 'running');
  assert.deepEqual(
    signedIn.me?.routes.map((r) => r.approved),
    [false],
  );
  now += 11_000;
  assert.equal((await tailscaleStatus()).me?.routes[0]?.approved, true);
  assert.deepEqual(
    (await getExitNodes()).map((n) => n.name),
    ['server'],
  );
});
