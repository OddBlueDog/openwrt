import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FakeRouter } from '@/demo/fake-router';
import { connectionsSchema, type Connections } from '@/features/lan/connections-api';
import { priorityStatus } from '@/features/priorities/api';

test('the demo finder filters detailed rows without changing the summary or retaining new traffic', () => {
  const owner = '192.168.1.159';
  const table: Connections = {
    total: 1,
    count: 1,
    max: 16384,
    offloaded: 0,
    partial: false,
    cost_ms: 3,
    family: { ipv4: 1, ipv6: 0 },
    proto: { tcp: 1, udp: 0, other: 0 },
    devices: [{ addr: owner, n: 1, bytes: 100, out: 22, in: 78 }],
    rows: [
      {
        owner,
        remote: '192.0.2.2',
        rport: 443,
        lport: 1234,
        l3: 'ipv4',
        l4: 'tcp',
        state: null,
        offloaded: false,
        inbound: false,
        in_bytes: 78,
        out_bytes: 22,
      },
    ],
    cut: 0,
  };
  const demo = new FakeRouter({
    recordedAt: 0,
    uci: {},
    calls: {
      'milkflint.connections.list': [
        { params: { rows: 0 }, samples: [{ t: 0, r: [0, { ...table, rows: [], cut: 1 }] }] },
        { params: { rows: 500 }, samples: [{ t: 0, r: [0, table] }] },
      ],
    },
  });
  const read = (args: Record<string, unknown>) => connectionsSchema.parse(demo.answer('milkflint.connections', 'list', args)[1]);
  const first = read({ rows: 100 });
  assert.equal(first.rows.length, 2);
  assert.equal(first.devices[0]?.n, 2);
  assert.equal(first.proto.udp, 1);
  const summary = read({ rows: 0 });
  assert.equal(summary.total, first.total);
  assert.equal(summary.rows.length, 0);
  assert.equal(summary.cut, first.total);
  const filtered = read({ rows: 200, addrs: [owner], search: [{ text: 'thinkpad', owners: [owner] }, { text: '19132' }] });
  assert.deepEqual(
    filtered.rows.map((row) => row.rport),
    [19132],
  );
  assert.equal(filtered.cut, 0);
  assert.equal(read({ family: 'ipv6' }).rows.length, 0);
  assert.equal(read({ addrs: ['192.168.1.20'] }).rows.length, 0);
  assert.equal(table.rows.length, 1);
  const status = priorityStatus.parse(demo.answer('milkflint', 'priorities', {})[1]);
  assert.equal(status.classifier_state, 'off');
  assert.deepEqual(status.hits, {});
});
