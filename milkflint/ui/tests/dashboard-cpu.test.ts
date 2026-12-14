import assert from 'node:assert/strict';
import { test } from 'node:test';
import { cpuLines, cpuScale } from '@/features/dashboard/cpu';
import { mergeHistory, nextDashboard, type Readings, seedSamples, startCarry } from '@/features/dashboard/readings';

function reading(t: number, busy: readonly (number | null)[]): Readings {
  const total = 100 * t;
  const cpu = busy.flatMap((v, i) => (v === null ? [] : [{ name: `cpu${String(i)}`, total, idle: total - v }]));
  cpu.unshift({ name: 'cpu', total: 4 * total, idle: cpu.reduce((n, c) => n + c.idle, 0) });
  return {
    t,
    at: t * 1000,
    board: { hostname: 'router' },
    info: { localtime: t, uptime: t, load: [0, 0, 0], memory: { total: 100, free: 50, buffered: 10, shared: 0 } },
    stats: { cpu, temperatures: [], conntrack: { count: 0, max: 100 } },
    devices: {},
    interfaces: [],
    wireless: {},
    leases: [],
    hints: {},
    dhcp: [],
    sqm: undefined,
    live: [],
  };
}

test('CPU history uses the router’s readings on open and keeps each live delta at its own time', () => {
  const carry = startCarry();
  const cores = [0.01, 0.02, 0.01, 0.04];
  carry.history = seedSamples(
    {
      now: 20,
      interval: 2,
      radios: [],
      samples: [
        { t: 18, devices: 0, cpu: 0.03 },
        { t: 20, devices: 0, cpu: 0.02, cores },
      ],
    },
    100,
  );
  const first = nextDashboard(reading(100, [0, 0, 0, 0]), undefined, [], carry);
  assert.deepEqual(first.dashboard.cores, cores);
  assert.equal(cpuScale(cpuLines(first.dashboard)), 0.1);
  const next = nextDashboard(reading(102, [0, 50, 100, 200]), undefined, [], first.carry);
  const lines = cpuLines(next.dashboard);
  assert.equal(cpuScale(lines), 1);
  assert.deepEqual(
    lines.map((l) => l.points),
    [
      [
        [98, null],
        [100, 0.01],
        [102, 0],
      ],
      [
        [98, null],
        [100, 0.02],
        [102, 0.25],
      ],
      [
        [98, null],
        [100, 0.01],
        [102, 0.5],
      ],
      [
        [98, null],
        [100, 0.04],
        [102, 1],
      ],
      [
        [98, 0.03],
        [100, 0.02],
        [102, 0.4375],
      ],
    ],
  );
  // Returning to Home fills in older points without replacing a complete live sample.
  const refresh = seedSamples(
    {
      now: 22,
      interval: 2,
      radios: [],
      samples: [
        { t: 18, devices: 0, cpu: 0.03, cores: [0, 0.02, 0.04, 0.06] },
        { t: 22, devices: 0, cpu: 0.02, cores },
      ],
    },
    102,
  );
  const merged = mergeHistory(next.carry.history, refresh);
  assert.deepEqual(
    merged.map((s) => s.cores),
    [[0, 0.02, 0.04, 0.06], cores, [0, 0.25, 0.5, 1]],
  );
});

test('missing baselines and missing cores leave gaps without shifting the other lines', () => {
  const first = nextDashboard(reading(100, [0, 0, 0, 0]), undefined, [], startCarry());
  assert.deepEqual(first.dashboard.cores, [null, null, null, null]);
  const next = nextDashboard(reading(102, [0, null, 100, 50]), undefined, [], first.carry);
  assert.deepEqual(next.dashboard.history.at(-1)?.cores, [0, null, 0.5, 0.25]);
  const single = cpuLines({ cores: [0.1], history: next.dashboard.history });
  assert.equal(single.length, 1);
  assert.equal(single[0]?.label, 'CPU');
});
