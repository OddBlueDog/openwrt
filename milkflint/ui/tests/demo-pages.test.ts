// Exercise the recording through the same response schemas the pages use.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test, type TestContext } from 'node:test';
import { z } from 'zod';
import { banipLine, FakeRouter } from '@/demo/fake-router';
import { recordingSchema } from '@/demo/recording';
import { loadClients } from '@/features/clients/api';
import {
  getHomeHistory,
  getHomeLayout,
  getLineSpeed,
  getSensorHistory,
  setHomeLayout,
  setLineSpeed,
} from '@/features/dashboard/api';
import { entries } from '@/features/dashboard/layout';
import { parseHome } from '@/features/dashboard/widgets';
import { getUsage } from '@/features/data-statistics/api';
import { totals } from '@/features/data-statistics/model';
import { getHistory as trafficHistory } from '@/features/data-statistics/history';
import { getLastLookups, getStatus, getCatalog, getHours } from '@/features/dnsfilter/api';
import { getConnections } from '@/features/lan/connections-api';
import { getLogStatus, readLog } from '@/features/logs/api';
import { getHistory as qualityHistory } from '@/features/network-quality/api';
import { getApps } from '@/features/device-control/api';
import { getAutorate, getCakeRtt } from '@/features/sqm/api';
import { getExitNodes, getStatus as tailscaleStatus, loadTailscale, login } from '@/features/tailscale/api';
import { toChanges } from '@/features/tailscale/build';
import { getTuningStatus } from '@/features/tuning/api';
import { getReadings, getUps } from '@/features/ups/api';
import { getBoard } from '@/lib/api/system';
import { getLanguage, saveLanguage } from '@/lib/api/language';
import { getStats } from '@/lib/api/stats';
import { applyChanges } from '@/lib/api/uci';
import { honeyMilk } from '@/theme/themes/honey-milk';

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

test('the demo remembers the selected language and reports the LuCI setting after each save', async (t) => {
  demoRouter(t);
  assert.equal((await getLanguage()).language, 'auto');
  for (const [language, code, lang] of [
    ['en', 'en', 'en'],
    ['pt-BR', 'pt_br', 'auto'],
    ['zh-Hans', 'zh_cn', 'auto'],
    ['zh-Hant', 'zh_tw', 'auto'],
    ['ru', 'ru', 'auto'],
    ['it', 'it', 'auto'],
  ] as const) {
    assert.equal(await saveLanguage(language, [code]), lang);
    assert.deepEqual(await getLanguage(), { language, luci: { lang, languages: [] } });
  }
});

test('demo Home starts with the traffic map and keeps the default widgets and demo extras', async (t) => {
  demoRouter(t);
  const widgets = entries(parseHome(await getHomeLayout()));
  assert.deepEqual(widgets[0], { id: 'traffic-map', size: { w: 4, h: 2 } });
  const extras = ['dnsfilter-insights', 'device-control', 'dnsfilter', 'banip'];
  assert.deepEqual(
    widgets.filter((w) => !extras.includes(w.id)),
    honeyMilk.dashboard.widgets,
  );
  assert.deepEqual(
    widgets.filter((w) => extras.includes(w.id)).map((w) => w.id),
    extras,
  );

  const withoutMap = widgets.slice(1);
  await setHomeLayout(withoutMap);
  assert.deepEqual(await getHomeLayout(), withoutMap);
  await setHomeLayout(undefined);
  assert.equal(await getHomeLayout(), undefined);
});

test('the demo traffic map follows Smart Queue until a line speed is saved', async (t) => {
  demoRouter(t);
  const automatic = { down: undefined, up: undefined };
  assert.deepEqual(await getLineSpeed(), automatic);
  const typed = { down: 500000, up: 50000 };
  await setLineSpeed(typed);
  assert.deepEqual(await getLineSpeed(), typed);
  await setLineSpeed({});
  assert.deepEqual(await getLineSpeed(), automatic);
});

test('the published demo supplies the main pages without contacting a router', async (t) => {
  demoRouter(t);
  assert.equal((await getBoard()).release?.version, '1.0.0b13');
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

test('the traffic map sees wired traffic by its second reading', async (t) => {
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  demoRouter(t);
  const before = await getConnections({ rows: 0 });
  now += 2000;
  const after = await getConnections({ rows: 0 });
  const tv = '192.168.1.198';
  const start = before.devices.find((d) => d.addr === tv);
  const end = after.devices.find((d) => d.addr === tv);
  assert.ok(start && end && end.in > start.in && end.out > start.out);
  const details = await getConnections({ rows: 500, addrs: [tv] });
  const received = details.rows.reduce((total, row) => total + row.in_bytes, 0);
  assert.ok(Math.abs(received - end.in) <= details.rows.length);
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

test('the demo has a UPS on mains, and the apps a router can block', async (t) => {
  demoRouter(t);
  const ups = await getUps();
  assert.equal(ups?.power, 'mains');
  assert.equal(ups.charge, 100);
  assert.ok((await getReadings()).length > 0);
  const apps = await getApps();
  assert.ok(apps.some((a) => a.id === 'youtube' && a.name === 'YouTube'));
  assert.ok(
    apps.every((a) => !('domains' in a)),
    'names only',
  );
});

test("the demo's varying speed runs once it's saved, inside its limits", async (t) => {
  demoRouter(t);
  assert.equal(await getAutorate(), null);
  const values = {
    autorate: '1',
    autorate_download_min: '100000',
    autorate_download_max: '500000',
    autorate_upload_min: '10000',
    autorate_upload_max: '50000',
  };
  await applyChanges([{ op: 'set', config: 'sqm', section: 'eth1', values }]);
  const [line, ...others] = (await getAutorate()) ?? [];
  assert.equal(others.length, 0);
  assert.equal(line?.state, 'measuring');
  assert.deepEqual([line.download?.min, line.download?.typical, line.download?.max], [100_000, 450_000, 500_000]);
  for (const d of [line.download, line.upload]) assert.ok(d !== null && d.shaped >= d.min && d.shaped <= d.max);
  await applyChanges([{ op: 'set', config: 'sqm', section: 'eth1', values: { autorate: '0' } }]);
  assert.equal(await getAutorate(), null);
});

test("the demo's logs, with banIP's lines and without, however many are asked for", async (t) => {
  demoRouter(t);
  assert.equal((await getLogStatus()).banip, true);
  for (const kind of ['system', 'kernel'] as const) {
    const all = (await readLog(kind, 2000)).lines;
    const rest = (await readLog(kind, 200, true)).lines;
    // what it dropped, and in the system log its own lines too
    assert.ok(all.some((l) => l.includes('banIP/')));
    assert.equal(
      all.some((l) => l.includes(' banIP-')),
      kind === 'system',
    );
    assert.ok(rest.length > 0 && !rest.some((l) => l.includes('banIP')));
  }
  assert.match((await readLog('kernel', 5000)).lines[0] ?? '', /Linux version/);
  assert.ok((await readLog('banip', 500, true)).lines.length > 0);
});

test("the demo's router tells banIP's lines as the router does", () => {
  const cases = z
    .object({ banip: z.array(z.string()), other: z.array(z.string()) })
    .parse(
      JSON.parse(
        readFileSync(new URL('../../rust/crates/milkflint-collectors/src/logs/model/banip-lines.json', import.meta.url), 'utf8'),
      ),
    );
  assert.ok(cases.banip.length > 5 && cases.other.length > 5);
  for (const line of cases.banip) assert.ok(banipLine(line), line);
  for (const line of cases.other) assert.ok(!banipLine(line), line);
});
