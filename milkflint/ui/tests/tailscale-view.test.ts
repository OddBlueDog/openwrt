// What the Tailscale page says: where the router stands, how each block is
// doing, a device's state and what a ping found.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Brick, BrickId, BrickState, Ground } from '../src/features/tailscale/bricks/brick.ts';
import { bricks } from '../src/features/tailscale/bricks/index.ts';
import { AUTO, DEFAULTS, type TailscaleForm, type TailscaleStatus } from '../src/features/tailscale/model.ts';
import { statusEvery } from '../src/features/tailscale/queries.ts';
import {
  consoleLink,
  headline,
  keyNotice,
  peerState,
  pingText,
  systemName,
  unusual,
  reachedText,
  wayText,
} from '../src/features/tailscale/view.ts';
import { laptop, NOW, peer, status } from './tailscale-fixture.ts';

const GROUND: Ground = {
  wanZone: 'wan',
  networks: [
    { id: 'lan', label: 'Home network', zone: 'lan', range: '192.168.1.0/24' },
    { id: 'guest', label: 'Guests', zone: 'guest', range: '192.168.9.0/24' },
  ],
};
const me = status().me ?? assert.fail();
const DAY = 86_400_000;

function doing(id: BrickId, s: TailscaleStatus, form: Partial<TailscaleForm> = {}): BrickState | undefined {
  const brick: Brick = bricks.find((b) => b.id === id) ?? assert.fail(id);
  return brick.state?.({ ...DEFAULTS, ...form }, s, GROUND);
}

test('where the router stands', () => {
  const on = { enabled: true };
  assert.equal(headline(status(), { enabled: false }).badge, 'Off');
  assert.equal(headline(undefined, on).badge, 'Checking');
  assert.equal(headline(status(), on).title, 'Connected to sam@example.com');
  assert.equal(headline(status({ applied: { ok: false, error: null } }), on).badge, 'Updating');
  assert.equal(headline(status({ applied: { ok: false, error: 'no' } }), on).badge, 'On', 'its note says what was refused');
  assert.equal(headline(status({ state: 'off' }), on).badge, 'Starting', 'just turned on');
  for (const [state, tone] of [
    ['starting', 'info'],
    ['needs_login', 'warning'],
    ['needs_approval', 'info'],
    ['stopped', 'warning'],
  ] as const)
    assert.equal(headline(status({ state }), on).tone, tone, state);
});

test('asked often while someone signs in', () => {
  assert.equal(statusEvery(undefined), 2000);
  assert.equal(statusEvery(status({ state: 'needs_login' })), 2000);
  assert.equal(statusEvery(status()), 5000);
  assert.equal(statusEvery(status({ state: 'off' })), 10_000);
});

test('the router’s sign-in is mentioned when it’s about to run out', () => {
  const with_ = (change: Partial<typeof me>) => keyNotice(status({ me: { ...me, ...change } }), NOW);
  assert.equal(with_({}), undefined);
  assert.equal(with_({ key_expiry: new Date(NOW + 60 * DAY).toISOString() }), undefined);
  assert.equal(with_({ key_expiry: new Date(NOW + 3 * DAY).toISOString() })?.tone, 'warning');
  assert.equal(with_({ key_expiry: new Date(NOW - DAY).toISOString() })?.tone, 'destructive');
  assert.equal(with_({ expired: true })?.tone, 'destructive');
  assert.equal(keyNotice(status({ me: null }), NOW), undefined);
});

test('the admin console, unless the control server is one’s own', () => {
  assert.equal(consoleLink({ loginServer: '' }, 'machine', status()), 'https://login.tailscale.com/admin/machines/100.64.0.1');
  assert.equal(consoleLink({ loginServer: '' }, 'machine'), 'https://login.tailscale.com/admin/machines');
  assert.equal(consoleLink({ loginServer: '' }, 'dns'), 'https://login.tailscale.com/admin/dns');
  assert.equal(consoleLink({ loginServer: '' }, 'keys'), 'https://login.tailscale.com/admin/settings/keys');
  assert.equal(consoleLink({ loginServer: 'https://hs.example.com' }, 'machine', status()), undefined);
});

test('a shared network waits for its approval, by name', () => {
  const routes = (approved: boolean) =>
    status({
      me: {
        ...me,
        routes: [
          { range: '192.168.1.0/24', approved },
          { range: '10.0.0.1/32', approved: true },
        ],
      },
    });
  assert.deepEqual(doing('share', routes(false)), { tone: 'wait', text: 'Home network needs your approval.' });
  assert.equal(doing('share', routes(true))?.tone, 'ok');
  assert.equal(doing('share', status()), undefined, 'Tailscale doesn’t have it yet');
  assert.equal(doing('offer-exit', status())?.tone, 'wait');
  assert.equal(doing('offer-exit', status({ me: { ...me, exit_approved: true } }))?.tone, 'ok');
});

test('names, other sites and an exit node', () => {
  assert.match(doing('names', status())?.text ?? '', /nas\.tail1234\.ts\.net/);
  assert.equal(doing('names', status({ tailnet: { name: 't', suffix: null, names: false } }))?.tone, 'wait');
  assert.equal(doing('reach', status())?.text, '1 of 2 devices online.');
  assert.equal(doing('reach', status({ peers: [] }))?.tone, 'wait');

  assert.equal(doing('accept-routes', status())?.tone, 'wait');
  const office = (range: string) => status({ peers: [peer({ name: 'office', routes: [range] })] });
  assert.equal(doing('accept-routes', office('10.9.0.0/16'))?.text, '10.9.0.0/16 (office).');
  const same = doing('accept-routes', office('192.168.0.0/16'));
  assert.equal(same?.tone, 'problem');
  assert.match(same.text, /^Home network and Guests have the same addresses/);

  const exit = { useExit: true, exitNode: '100.64.0.9', exitName: 'server' };
  assert.match(doing('use-exit', status(), exit)?.text ?? '', /^Waiting for server\. The internet is stopped/);
  assert.match(doing('use-exit', status(), { ...exit, killSwitch: false })?.text ?? '', /goes out directly/);
  assert.match(doing('use-exit', status(), { useExit: true, exitNode: AUTO })?.text ?? '', /the best exit node/);
  const node = (online: boolean) => status({ exit_node: { name: 'server', address: '100.64.0.9', online, gone: false } });
  assert.equal(doing('use-exit', node(true), exit)?.tone, 'ok');
  // Tailscale sends nothing out another way meanwhile, so neither does the page say so
  for (const killSwitch of [true, false])
    assert.deepEqual(doing('use-exit', node(false), { ...exit, killSwitch }), {
      tone: 'problem',
      text: 'server is offline, so nothing gets out this way until it’s back.',
    });
  const gone = status({ exit_node: { name: null, address: '100.64.0.9', online: false, gone: true } });
  assert.deepEqual(doing('use-exit', gone, exit), {
    tone: 'problem',
    text: 'server is no exit node in your tailnet any more, so nothing gets out this way. Choose another.',
  });
  assert.match(doing('use-exit', gone, { useExit: true, exitNode: AUTO })?.text ?? '', /^Your tailnet has no exit node now/);
});

test('a device’s state, and how it’s reached', () => {
  assert.deepEqual(peerState(peer(), NOW), { tone: 'success', text: 'Online' });
  assert.equal(peerState(laptop(), NOW).text, 'Seen 2d 0h ago');
  assert.equal(peerState(laptop({ last_seen: null }), NOW).text, 'Offline');
  assert.equal(peerState(peer({ expired: true }), NOW).tone, 'warning');
  assert.equal(wayText(peer()), 'Direct');
  assert.equal(wayText({ via: 'relay', through: 'lhr' }), 'Relayed (lhr)');
  assert.equal(wayText({ via: 'peer_relay', through: '198.51.100.4:7777' }), 'Through another device');
  assert.equal(wayText(laptop()), undefined);
  assert.equal(reachedText(peer()), 'Direct');
  assert.equal(reachedText(peer({ via: null })), 'Idle');
  assert.equal(reachedText(laptop()), '', 'one that’s away isn’t idle');
  assert.deepEqual([systemName('macOS'), systemName('tvOS'), systemName('plan9')], ['macOS', 'Apple TV', 'plan9']);
});

test('what a ping found', () => {
  const said = { ok: false, ms: null, via: null, through: null, error: null, detail: null };
  assert.equal(pingText({ ...said, ok: true, ms: 3.21, via: 'direct', through: '198.51.100.4:41641' }), '3.2 ms, direct.');
  assert.equal(pingText({ ...said, ok: true, ms: 41.6, via: 'relay', through: 'lhr' }), '42 ms, relayed (lhr).');
  assert.match(pingText({ ...said, error: 'no_answer' }), /asleep/);
  assert.equal(pingText({ ...said, error: 'refused', detail: 'no matching peer' }), 'no matching peer');
});

test('the fold says what isn’t as usual in it', () => {
  assert.equal(unusual(DEFAULTS), undefined);
  assert.equal(unusual({ ...DEFAULTS, hostname: 'attic', direct: false, port: '1' }), 'named attic, no open port, port 1');
});
