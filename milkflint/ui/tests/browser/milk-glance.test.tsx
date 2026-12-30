// The real shell, its query cache and the same ubus batching as a signed-in tab.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { AppShell } from '@/components/layout/app-shell';
import { glassFrost, glassOpacity } from '@/components/layout/glance/opacity';
import { glanceQueries } from '@/components/layout/glance/queries';
import { TooltipProvider } from '@/components/ui/tooltip';
import { dashboardQueries } from '@/features/dashboard/queries';
import type { Section } from '@/lib/api/uci';
import { section } from '../uci-fixture';
import { invertedDualWan, liveIface } from '../uplink-fixture';
import { status } from '../tailscale-fixture';
import { dashboard, live } from './fixtures';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

/** Two devices on 5 GHz, one on 2.4 and two on a cable; a phone on WireGuard and a tablet on OpenVPN. */
const wifi: Record<string, { mac: string; signal: number }[]> = {
  'phy0-ap0': [{ mac: '02:AA:BB:00:00:13', signal: -71 }],
  'phy1-ap0': [
    { mac: '02:AA:BB:00:00:11', signal: -48 },
    { mac: '02:AA:BB:00:00:12', signal: -60 },
  ],
};
const homeDevices = {
  leases: [
    { macaddr: '02:AA:BB:00:00:11', ipaddr: '192.168.1.11', hostname: 'studio-laptop', expires: 100 },
    { macaddr: '02:AA:BB:00:00:12', ipaddr: '192.168.1.12', hostname: 'attic-speaker', expires: 100 },
    { macaddr: '02:AA:BB:00:00:13', ipaddr: '192.168.1.13', hostname: 'plug', expires: 100 },
  ],
  neighbors: [
    { mac: '02:aa:bb:00:00:21', ip: '192.168.1.21', dev: 'br-lan', state: 2 },
    { mac: '02:aa:bb:00:00:22', ip: '192.168.1.22', dev: 'br-lan', state: 2 },
  ],
};

function router({
  ap = false,
  multi = true,
  openvpn,
  home = false,
}: { ap?: boolean; multi?: boolean; openvpn?: Section; home?: boolean } = {}) {
  const s = invertedDualWan();
  const busy = dashboard('busy');
  const quality = live('busy').data;
  const state = {
    processes: true,
    reads: 0,
    primary: true,
    backup: true,
    reachable: true,
    wg: true,
    login: true,
    vpnReadable: true,
    openvpn: true,
  };
  const link = (up: boolean) => ({ up, status: up ? 'online' : 'offline', running: true, tracking: 'active', track_ip: [] });
  const tunnel = (up: boolean, kind = 'wireguard') => ({
    on: true,
    wanted: true,
    slot: 1,
    kind,
    killswitch: true,
    state: { up, since: 10, dns_ok: true },
  });
  const stub = settingsRouter(
    {
      network: [
        ...s.config.network,
        section('interface', 'wg_out', { proto: 'wireguard' }),
        section('interface', 'ovpn_out2', { proto: 'none' }),
      ],
      milkflint: [section('vpn_tunnel', 'wg_out', { label: 'Studio' }), section('vpn_tunnel', 'ovpn_out2', { label: 'Office' })],
      mwan3: multi ? s.config.mwan3 : [],
      firewall: s.config.firewall,
      dhcp: home ? [section('host', 'nas', { name: 'nas', mac: ['02:AA:BB:00:00:21'], ip: '192.168.1.21' })] : [],
      ...(openvpn && { openvpn: [openvpn] }),
    },
    (method, params) => {
      if (home) {
        const device = String(params['device']);
        switch (method) {
          case 'luci-rpc.getWirelessDevices':
            return [
              0,
              Object.fromEntries(
                Object.keys(wifi).map((ifname, i) => [
                  `radio${String(i)}`,
                  { up: true, interfaces: [{ ifname, config: { mode: 'ap', ssid: 'Home', network: ['lan'] } }] },
                ]),
              ),
            ];
          case 'network.device.status':
            return [0, Object.fromEntries(Object.keys(wifi).map((ifname) => [ifname, { up: true, carrier: true }]))];
          case 'iwinfo.info':
            return [0, { frequency: device === 'phy0-ap0' ? 2437 : 5500, noise: -92 }];
          case 'iwinfo.assoclist':
            return [0, { results: wifi[device] ?? [] }];
          case 'luci-rpc.getDHCPLeases':
            return [0, { dhcp_leases: homeDevices.leases, dhcp6_leases: [] }];
          case 'milkflint.neighbors':
            return [0, { neighbors: homeDevices.neighbors }];
        }
      }
      switch (method) {
        case 'milkflint.mode.status':
          return [0, { mode: ap ? 'ap' : 'router' }];
        case 'system.board':
          return [0, busy.board];
        case 'system.info':
          return [0, busy.info];
        case 'milkflint.stats':
          return [
            0,
            {
              ...busy.stats,
              temperatures: [
                { name: 'mt7986_wo0', celsius: 47, wiphy: 'phy9' },
                { name: 'cpu-thermal', celsius: 51 },
              ],
              cpu: [busy.stats.cpu[0], ...busy.cores.map((_, i) => ({ name: 'cpu' + String(i), total: 100, idle: 80 }))],
            },
          ];
        case 'milkflint.home.history':
          return [
            0,
            {
              now: 500,
              interval: 2,
              radios: [],
              samples: [
                {
                  t: 500,
                  cpu: 0.28,
                  cores: [0.22, 0.41, 0.18, 0.31],
                  memory: 0.42,
                  devices: 18,
                  wan_down: 238400000,
                  wan_up: 31600000,
                },
              ],
            },
          ];
        case 'milkflint.sensors.history':
          return [
            0,
            {
              now: 5000,
              interval: 10,
              samples: Array.from({ length: 300 }, (_, i) => ({
                t: 5000 - (299 - i) * 10,
                c: { 'cpu-thermal': i === 100 ? 58 : 49, mt7986_wo0: 47 },
              })),
            },
          ];
        case 'milkflint.processes': {
          if (!state.processes) return [3];
          const n = state.reads++;
          const program = (pid: number, name: string, mb: number, busy: number, kernel = false) => ({
            pid,
            ppid: 1,
            name,
            state: 'S',
            ticks: 100 + busy * n,
            threads: 1,
            start: 100,
            kernel,
            user: 'root',
            rss: mb * 1_048_576,
            cmd: kernel ? '' : '/usr/sbin/' + name,
          });
          return [
            0,
            {
              uptime: 3600 + n,
              cpu: { total: 40_000 + 400 * n, idle: 36_000 + 300 * n },
              cores: 4,
              memory: { total: 1_003_442_176, available: 700_000_000 },
              processes: [
                program(1, 'procd', 2, 0),
                program(20, 'ksoftirqd/0', 0, 20, true),
                program(300, 'milkflintd', 8, 40),
                program(400, 'smbd', 24, 0),
                program(500, 'dnsmasq', 4, 8),
              ],
            },
          ];
        }
        case 'milkflint.netquality.status':
          return [0, { ...quality?.status, samples: quality?.samples }];
        case 'network.interface.dump':
          return state.reachable
            ? [
                0,
                {
                  interface: ap
                    ? [liveIface('lan', { gw: '192.168.1.1' })]
                    : [...s.interfaces, liveIface('wg_out'), liveIface('wg_in'), liveIface('ovpn_in')],
                },
              ]
            : [7];
        case 'mwan3.status':
          return [0, { interfaces: { mfwan_lan1: link(state.primary), wan: link(state.backup) } }];
        case 'luci-rpc.getWirelessDevices':
          return [0, { radio0: { up: false, disabled: true }, radio1: { up: false, interfaces: [] } }];
        case 'milkflint.vpn.status':
          return state.vpnReadable
            ? [
                0,
                {
                  installed: true,
                  now: 500,
                  tunnels: { wg_out: tunnel(state.wg), ovpn_out2: tunnel(true, 'openvpn') },
                  interfaces: [
                    {
                      name: 'wg_in',
                      peers: home
                        ? [
                            {
                              public_key: 'phonekey',
                              endpoint: '198.51.100.7:4500',
                              allowed_ips: ['10.9.0.2/32'],
                              latest_handshake: 480,
                              rx_bytes: 1,
                              tx_bytes: 1,
                              keepalive: null,
                            },
                          ]
                        : [],
                      public_key: '',
                      listen_port: 51820,
                      fwmark: null,
                    },
                  ],
                },
              ]
            : [7];
        case 'milkflint.openvpn.status':
          return [
            0,
            {
              installed: true,
              now: 500,
              instances: { ovpn_in: { running: state.openvpn, device_up: state.openvpn, server: { clients: [] } } },
            },
          ];
        case 'milkflint.tailscale.status':
          return [0, status({ state: state.login ? 'running' : 'needs_login' })];
        default:
          return undefined;
      }
    },
  );
  return { ...stub, state };
}
/** What scrolls inside the dialog's glass. */
const scroller = (dialog: Element): Element => {
  const box = dialog.querySelector('.overflow-y-auto');
  if (box === null) throw new Error('no scrolling part');
  return box;
};

async function shell(width = 390, height = 844) {
  await page.viewport(width, height);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AppShell title="Home" route="dashboard">
        <p>Home</p>
      </AppShell>
    </TooltipProvider>,
  );
  const trigger = screen.getByRole('button', { name: /^MilkGlance ·/ }).first();
  await expect.element(trigger).toHaveAttribute('data-health', 'good');
  return { screen, trigger };
}

test('one quiet status check for the shell, failover, lost leases, a failed refresh and recovery', async ({ onTestFinished }) => {
  const { state, restore, sent } = router();
  onTestFinished(restore);
  const { screen, trigger } = await shell(1340, 900);
  expect(sent.filter((c) => c.method === 'network.interface.dump')).toHaveLength(1);
  expect(sent.some((c) => c.method === 'milkflint.home.history' || c.method === 'luci-rpc.getHostHints')).toBe(false);
  const refresh = () => screen.client.invalidateQueries({ queryKey: glanceQueries.links(false).queryKey });
  state.primary = false;
  await refresh();
  await expect.element(trigger).toHaveAccessibleName('MilkGlance · Using backup');
  await expect.element(trigger).toHaveAttribute('data-health', 'warning');
  state.backup = false;
  await refresh();
  await expect.element(trigger).toHaveAttribute('data-health', 'bad');
  state.reachable = false;
  await refresh();
  await expect.element(trigger).toHaveAttribute('data-health', 'unknown');
  state.primary = state.backup = state.reachable = true;
  await refresh();
  await expect.element(trigger).toHaveAttribute('data-health', 'good');
  state.vpnReadable = false;
  await screen.client.invalidateQueries({ queryKey: dashboardQueries.tunnels().queryKey });
  await expect.element(trigger).toHaveAttribute('data-health', 'unknown');
  state.vpnReadable = true;
  await screen.client.invalidateQueries({ queryKey: dashboardQueries.tunnels().queryKey });
  await expect.element(trigger).toHaveAttribute('data-health', 'good');
  expect(sent.some((c) => /^uci\.(set|add|apply|delete)$/.test(c.method))).toBe(false);
});

test('the phone shows the same chart, total and cores, a mixed VPN group and direct links without losing its place', async ({
  onTestFinished,
}) => {
  const { state, restore } = router();
  onTestFinished(restore);
  const { screen, trigger } = await shell(375, 667);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  await expect.element(dialog.getByText('238', { exact: false }).first()).toBeVisible();
  await expect.element(dialog.getByText('28%', { exact: true })).toBeVisible();
  await expect.element(dialog.getByRole('listitem', { name: 'Core 2: 41%' })).toBeVisible();
  await expect.element(dialog.getByText('0.42 · 0.33 · 0.26')).toBeVisible();
  const load = dialog.element().querySelector('.mf-glance-cpu > p')?.textContent;
  expect(load?.replace(/\s/g, ' ')).toBe('Load, 1 · 5 · 15 min0.42 · 0.33 · 0.26');
  // it covers the logo here, so it points at nothing
  expect(getComputedStyle(dialog.element().querySelector('.mf-glance-arrow') ?? document.body).display).toBe('none');
  await expect.element(dialog.getByRole('button', { name: /Wi-Fi.*Off/ })).toBeVisible();
  await expect.element(dialog.getByRole('button', { name: /Multi-WAN.*2 of 2 connected/ })).toBeVisible();
  const vpn = dialog.getByRole('button', { name: /^VPN/ });
  await expect.element(vpn).toHaveAccessibleName('VPN 5 active');
  await expect.element(dialog.getByRole('button', { name: /^Devices/ })).toBeVisible();
  const box = scroller(dialog.element());
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
  expect(box.scrollHeight).toBeLessThanOrEqual(box.clientHeight);
  const graph = box.querySelector('.mf-glance-plot');
  expect(graph?.firstElementChild?.clientHeight).toBe(graph?.clientHeight);
  await vpn.click();
  for (const label of ['Studio', 'Office', 'WireGuard', 'OpenVPN', 'Tailscale', 'Send through a VPN', 'Remote access'])
    await expect.element(dialog.getByText(label, { exact: true }).first()).toBeVisible();
  expect(dialog.getByText('Ready', { exact: true }).elements()).toHaveLength(2);
  state.wg = false;
  state.login = false;
  await screen.client.invalidateQueries({ queryKey: dashboardQueries.tunnels().queryKey });
  await screen.client.invalidateQueries({ queryKey: ['tailscale', 'status'] });
  await expect.element(dialog.getByText('Not answering')).toBeVisible();
  await expect.element(dialog.getByText('Not signed in')).toBeVisible();
  await dialog.getByRole('button', { name: 'Back to MilkGlance' }).click();
  await expect.element(vpn).toHaveFocus();
  await expect.element(vpn).toHaveAccessibleName('VPN 2 issues');
  await expect.element(dialog.getByRole('button', { name: /Responsiveness/ })).toHaveAccessibleName('Responsiveness 96/100');
  state.primary = state.backup = false;
  await screen.client.invalidateQueries({ queryKey: dashboardQueries.readings().queryKey });
  await screen.client.invalidateQueries({ queryKey: glanceQueries.links(false).queryKey });
  await expect.element(dialog.getByRole('status')).toHaveTextContent('Internet offline');
  expect([...dialog.element().querySelectorAll('dd')].map((e) => e.textContent)).toEqual(['—', '—']);
  await expect.element(dialog.getByRole('button', { name: /Responsiveness/ })).toHaveAccessibleName('Responsiveness —');
  await expect.element(dialog.getByRole('img', { name: /last 2 minutes/ })).toBeVisible();
  state.primary = state.backup = true;
  await screen.client.invalidateQueries({ queryKey: dashboardQueries.readings().queryKey });
  await screen.client.invalidateQueries({ queryKey: glanceQueries.links(false).queryKey });
  await expect.element(dialog.getByRole('status')).toHaveTextContent('VPN needs attention');
  await userEvent.keyboard('{Escape}');
  await expect.element(trigger).toHaveFocus();
  await expect.element(trigger).toHaveAttribute('data-health', 'warning');
});

test('in AP mode the main router and Wi-Fi replace the WAN, without polling VPN servers', async ({ onTestFinished }) => {
  const { restore, sent } = router({ ap: true });
  onTestFinished(restore);
  const { trigger, screen } = await shell();
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const main = dialog.getByRole('button', { name: /Main router.*Connected/ });
  await expect.element(main).toBeVisible();
  expect(dialog.getByRole('button', { name: /^VPN/ }).query()).toBeNull();
  expect(sent.some((c) => /^milkflint\.(openvpn|vpn|tailscale)\.status$/.test(c.method))).toBe(false);
  await main.click();
  await expect.element(dialog.getByRole('button', { name: 'Copy Main router 192.168.1.1' })).toBeVisible();
  await dialog.getByRole('link', { name: 'View more' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(window.location.hash).toBe('#/mode');
});
test('every row and figure opens its details, whose View more leads to its page; VPN offers its services and the selected server tab', async ({
  onTestFinished,
}) => {
  const { restore } = router({ multi: false });
  onTestFinished(restore);
  const { screen, trigger } = await shell();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  for (const [label, path] of [
    [/^Internet/, 'internet'],
    [/^Wi-Fi/, 'wifi'],
    [/^CPU(?! temp)/, 'processes'],
    [/^Memory/, 'processes'],
    [/^CPU temp/, 'system-overview'],
    [/^Responsiveness/, 'network-quality'],
    [/^Devices/, 'clients'],
  ] as const) {
    await trigger.click();
    await dialog.getByRole('button', { name: label }).click();
    await dialog.getByRole('link', { name: 'View more' }).click();
    await expect.element(dialog).not.toBeInTheDocument();
    expect(window.location.hash).toBe('#/' + path);
  }
  await trigger.click();
  await dialog.getByRole('button', { name: /^VPN/ }).click();
  await expect.element(dialog.getByText('Studio')).toBeVisible();
  expect(window.location.hash).toBe('#/clients');
  await dialog.getByRole('link', { name: /^OpenVPN/ }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(window.location.hash).toBe('#/remote-access/openvpn');
  // (eight panes opened one after another: over 15 seconds on a busy computer)
}, 40_000);

test('an OpenVPN server turned off in its own config is off, not a fault, and nothing more is polled', async ({
  onTestFinished,
}) => {
  const server = section('openvpn', 'ovpn_in', { enabled: '0' });
  const { state, restore, sent } = router({ openvpn: server });
  onTestFinished(restore);
  state.openvpn = false;
  const { screen, trigger } = await shell();
  const read = (config: string) => sent.filter((c) => c.method === 'uci.get' && c.params['config'] === config).length;
  await screen.client.invalidateQueries({ queryKey: glanceQueries.links(false).queryKey });
  await expect.element(trigger).toHaveAccessibleName('MilkGlance · Running smoothly');
  expect(read('openvpn')).toBe(1);
  expect(sent.some((c) => c.method === 'milkflint.openvpn.status')).toBe(false);
  // on, it has to be running
  server['enabled'] = '1';
  await screen.client.invalidateQueries();
  await expect.element(trigger).toHaveAccessibleName('MilkGlance · VPN needs attention');
  state.openvpn = true;
  await screen.client.invalidateQueries();
  await expect.element(trigger).toHaveAttribute('data-health', 'good');
});

const copied = (onTestFinished: (f: () => void) => void): string[] => {
  const texts: string[] = [];
  const write = vi.spyOn(navigator.clipboard, 'writeText').mockImplementation((text) => {
    texts.push(text);
    return Promise.resolve();
  });
  onTestFinished(() => {
    write.mockRestore();
  });
  return texts;
};

test('resting on a row shows its details beside it, which stay while the pointer is on them, or once clicked', async ({
  onTestFinished,
}) => {
  const { restore } = router({ home: true, multi: false });
  onTestFinished(restore);
  const texts = copied(onTestFinished);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const devices = dialog.getByRole('button', { name: /^Devices/ });
  await expect.element(devices).toHaveAccessibleName('Devices 5');
  await expect.element(devices).toHaveAttribute('aria-expanded', 'false');

  // the pointer rests, and the details open without taking the focus
  await devices.hover();
  const pane = dialog.getByRole('region', { name: 'Devices', exact: true });
  await expect.element(pane).toBeVisible();
  await expect.element(devices).toHaveAttribute('aria-expanded', 'true');
  expect(pane.element().contains(document.activeElement)).toBe(false);
  const row = devices.element().getBoundingClientRect();
  const over = pane.element().getBoundingClientRect();
  expect(over.left).toBeGreaterThan(row.right);
  // nothing of what it covers comes through, once the glass has its corners
  await new Promise((r) => setTimeout(r, 600));
  for (let y = over.top + 20; y < over.bottom - 10; y += 20)
    for (let x = over.left + 20; x < over.right - 10; x += 20)
      expect(pane.element().contains(document.elementFromPoint(x, y)), `at ${String(x)}, ${String(y)}`).toBe(true);
  const listed = [...pane.element().querySelectorAll('section')].map((s) => [
    s.querySelector('h3')?.textContent,
    ...[...s.querySelectorAll('li')].map((li) => li.querySelector('span')?.textContent),
  ]);
  expect(listed).toEqual([
    ['5 GHz2', 'attic-speaker', 'studio-laptop'],
    ['2.4 GHz1', 'plug'],
    ['Wired2', 'nas', 'Unnamed device'],
  ]);

  // on its way there it can leave the row, and the addresses copy with one click each
  await pane.getByRole('button', { name: 'Copy IP 192.168.1.21' }).click();
  await expect.element(pane.getByRole('button', { name: 'Copied IP 192.168.1.21' })).toBeVisible();
  await pane.getByRole('button', { name: 'Copy MAC 02:aa:bb:00:00:11' }).click();
  expect(texts).toEqual(['192.168.1.21', '02:aa:bb:00:00:11']);
  await new Promise((r) => setTimeout(r, 500));
  await expect.element(pane).toBeVisible();

  // away from both, it goes; to the other row, the other details come
  await dialog.getByText('MilkGlance', { exact: true }).last().hover();
  await expect.element(pane).not.toBeInTheDocument();
  await dialog.getByRole('button', { name: /^VPN/ }).hover();
  await expect.element(dialog.getByRole('region', { name: 'VPN', exact: true })).toBeVisible();

  // clicked, it stays, with the focus in it; Escape closes it, then the panel
  await devices.click();
  await expect.element(pane).toHaveFocus();
  await dialog.getByText('MilkGlance', { exact: true }).last().hover();
  await new Promise((r) => setTimeout(r, 500));
  await expect.element(pane).toBeVisible();
  // the other rows still answer, and it's back when the pointer leaves them
  await dialog.getByRole('button', { name: /^VPN/ }).hover();
  await expect.element(dialog.getByRole('region', { name: 'VPN', exact: true })).toBeVisible();
  await expect.element(pane).not.toBeInTheDocument();
  await dialog.getByText('MilkGlance', { exact: true }).last().hover();
  await expect.element(pane).toBeVisible();
  await expect.element(pane).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(pane).not.toBeInTheDocument();
  await expect.element(devices).toHaveFocus();
  // by keyboard alone: open, tab through to the way on, and past it to the figures below
  await userEvent.keyboard('{Enter}');
  await expect.element(pane).toHaveFocus();
  await userEvent.keyboard('{Tab}');
  await expect.element(pane.getByRole('button', { name: 'Close' })).toHaveFocus();
  (pane.getByRole('link', { name: 'View more' }).element() as HTMLElement).focus();
  await userEvent.keyboard('{Tab}');
  await expect.element(pane).not.toBeInTheDocument();
  await userEvent.keyboard('{Escape}');
  await expect.element(dialog).not.toBeInTheDocument();
  await expect.element(trigger).toHaveFocus();
});

test('on a phone a tap opens the details in the panel’s place, with targets for a finger and a way back', async ({
  onTestFinished,
}) => {
  const { restore } = router({ home: true });
  onTestFinished(restore);
  const texts = copied(onTestFinished);
  const { screen, trigger } = await shell(390, 844);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const devices = dialog.getByRole('button', { name: /^Devices/ });
  await expect.element(devices).toHaveAccessibleName('Devices 5');
  // resting on it does nothing here
  await devices.hover();
  await new Promise((r) => setTimeout(r, 400));
  await expect.element(dialog.getByRole('status')).toBeVisible();
  const before = dialog.element().getBoundingClientRect();
  await devices.click();
  const back = dialog.getByRole('button', { name: 'Back to MilkGlance' });
  await expect.element(back).toHaveFocus();
  // as tall as the panel from the very first one, though its content is shorter
  expect(Math.abs(dialog.element().getBoundingClientRect().height - before.height)).toBeLessThan(2);
  expect(dialog.getByRole('status').query()).toBeNull();
  // the way back is where the panel's top was
  expect(Math.abs(dialog.element().getBoundingClientRect().top - before.top)).toBeLessThan(2);
  await dialog.getByRole('button', { name: 'Copy MAC 02:aa:bb:00:00:13' }).click();
  expect(texts).toEqual(['02:aa:bb:00:00:13']);
  const box = scroller(dialog.element());
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
  // Escape goes back a step too
  await userEvent.keyboard('{Escape}');
  await expect.element(devices).toHaveFocus();
  await devices.click();
  await dialog.getByRole('link', { name: 'View more' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(window.location.hash).toBe('#/clients');
});

test('the VPN details name who is connected, with their addresses to copy', async ({ onTestFinished }) => {
  const { restore } = router({ home: true });
  onTestFinished(restore);
  const texts = copied(onTestFinished);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  await dialog.getByRole('button', { name: /^VPN/ }).hover();
  const pane = dialog.getByRole('region', { name: 'VPN', exact: true });
  const tailscale = pane.getByRole('region', { name: 'Tailscale' });
  // the router's own address, and the tailnet's device that's on; not the laptop that's away
  await tailscale.getByRole('button', { name: 'Copy IP 100.64.0.1' }).click();
  await tailscale.getByRole('button', { name: 'Copy IP 100.64.0.2' }).click();
  await expect.element(tailscale.getByText('home-router')).toBeVisible();
  await expect.element(tailscale.getByText('nas')).toBeVisible();
  expect(tailscale.getByText('laptop').query()).toBeNull();
  await pane.getByRole('region', { name: 'Remote access' }).getByRole('button', { name: 'Copy IP 10.9.0.2' }).click();
  expect(texts).toEqual(['100.64.0.1', '100.64.0.2', '10.9.0.2']);
  await tailscale.getByRole('link', { name: 'Tailscale View more' }).click();
  expect(window.location.hash).toBe('#/tailscale');
});

test('Internet has the addresses to copy and Wi-Fi each band with who is on it, and Multi-WAN each line', async ({
  onTestFinished,
}) => {
  const { restore } = router({ home: true });
  onTestFinished(restore);
  const texts = copied(onTestFinished);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const pane = (name: string) => dialog.getByRole('region', { name, exact: true });
  await dialog.getByRole('button', { name: /^Internet/ }).hover();
  await pane('Internet')
    .getByRole('button', { name: /^Copy This router / })
    .click();
  expect(texts).toHaveLength(1);
  await dialog.getByRole('button', { name: /^Wi-Fi/ }).hover();
  await expect
    .element(pane('Wi-Fi').getByRole('region', { name: '5 GHz', exact: true }))
    .toMatchTextContent(/^5 GHz2Home.*attic-speaker/);
  await expect.element(pane('Wi-Fi').getByRole('region', { name: '2.4 GHz' })).toMatchTextContent(/^2\.4 GHz1Home.*plug/);
  expect(pane('Wi-Fi').getByText('nas').query()).toBeNull();
  await dialog.getByRole('button', { name: /^Multi-WAN/ }).hover();
  const line = pane('Multi-WAN').getByRole('region', { name: 'LAN 1' });
  await expect.element(line).toMatchTextContent(/^LAN 1Online/);
  await expect.element(line.getByRole('button', { name: /^Copy IP / })).toBeVisible();
});

/** The pointer goes from one point to another as a hand moves it. */
const glide = async (from: [number, number], to: [number, number], crossings = true): Promise<void> => {
  for (let i = 1; i <= 12; i++) {
    const [x, y] = [from[0] + ((to[0] - from[0]) * i) / 12, from[1] + ((to[1] - from[1]) * i) / 12];
    const under = document.elementFromPoint(x, y);
    const was = document.querySelector('[data-under]');
    const at = { clientX: x, clientY: y, pointerType: 'mouse', bubbles: true };
    if (crossings && under !== was) {
      was?.removeAttribute('data-under');
      was?.dispatchEvent(new PointerEvent('pointerout', { ...at, relatedTarget: under }));
      under?.setAttribute('data-under', '');
      under?.dispatchEvent(new PointerEvent('pointerover', { ...at, relatedTarget: was }));
    }
    under?.dispatchEvent(new PointerEvent('pointermove', at));
    await new Promise((r) => setTimeout(r, 16));
  }
};

test('on the way from a row to its details the pointer may cross other rows, and it opens the one it stops on', async ({
  onTestFinished,
}) => {
  const { restore } = router({ home: true, multi: false });
  onTestFinished(restore);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const middle = (name: RegExp): [number, number] => {
    const r = dialog.getByRole('button', { name }).element().getBoundingClientRect();
    return [r.left + r.width * 0.6, r.top + r.height / 2];
  };
  await expect.element(dialog.getByRole('button', { name: /^Devices/ })).toHaveAccessibleName('Devices 5');
  const [x, y] = middle(/^Devices/);
  await glide([x, y - 3], [x, y]);
  const pane = dialog.getByRole('region', { name: 'Devices', exact: true });
  await expect.element(pane).toBeVisible();
  const { left, top } = pane.element().getBoundingClientRect();
  await glide([x, y], [left + 60, top + 60]);
  await new Promise((r) => setTimeout(r, 400));
  await expect.element(pane).toBeVisible();
  // up and to the right as well, but it stays there
  await glide([x - 60, y], middle(/^Wi-Fi/));
  await expect.element(dialog.getByRole('region', { name: 'Wi-Fi', exact: true })).toBeVisible();
});

test('the details follow the pointer when the browser skips an enter or a leave, and a quick pass opens nothing', async ({
  onTestFinished,
}) => {
  const { restore } = router({ home: true, multi: false });
  onTestFinished(restore);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  await expect.element(dialog.getByRole('button', { name: /^Devices/ })).toHaveAccessibleName('Devices 5');
  await new Promise((r) => setTimeout(r, 600));
  const on = (name: RegExp): [number, number] => {
    const r = dialog.getByRole('button', { name }).element().getBoundingClientRect();
    return [r.left + r.width * 0.4, r.top + r.height / 2];
  };
  const latency = dialog
    .getByRole('link', { name: /^Latency/ })
    .element()
    .getBoundingClientRect();

  // from the logo over every row and the processor to the figures at the foot
  const opened = new Set<string>();
  const watch = new MutationObserver(() => {
    for (const r of document.querySelectorAll('.mf-glance-pane')) opened.add(r.getAttribute('aria-label') ?? '');
  });
  watch.observe(dialog.element(), { childList: true, subtree: true });
  await glide([on(/^Internet/)[0], 20], [latency.left + 10, latency.top + 10]);
  await new Promise((r) => setTimeout(r, 300));
  watch.disconnect();
  expect([...opened]).toEqual([]);

  // moves alone, as when what was under the pointer is redrawn while it leaves
  let from: [number, number] = [latency.left + 10, latency.top + 10];
  for (const [name, title] of [
    [/^VPN/, 'VPN'],
    [/^Devices/, 'Devices'],
    [/^Internet/, 'Internet'],
  ] as const) {
    await glide(from, on(name), false);
    from = on(name);
    await expect.element(dialog.getByRole('region', { name: title, exact: true })).toBeVisible();
    expect(document.querySelectorAll('.mf-glance-row[aria-expanded="true"]')).toHaveLength(1);
  }
  await glide(from, [from[0], 20], false);
  await vi.waitFor(() => {
    expect(document.querySelector('.mf-glance-pane')).toBeNull();
  });
});

test('a figure shows its details in a card above it, which points at it and leaves the other figures in reach', async ({
  onTestFinished,
}) => {
  const { restore, sent } = router({ home: true, multi: false });
  onTestFinished(restore);
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  const figure = (name: RegExp) => dialog.getByRole('button', { name });
  const names = [/^Responsiveness/, /^Memory/, /^CPU temp/, /^CPU(?! temp)/];
  await expect.element(figure(/^CPU temp/)).toHaveAccessibleName('CPU temp 51°C');
  await new Promise((r) => setTimeout(r, 600));
  // nobody asks which programs are running before they're to be seen
  expect(sent.some((c) => c.method === 'milkflint.processes')).toBe(false);

  const card = (name: string) => dialog.getByRole('region', { name, exact: true });
  /** Every figure can still be pointed at, and the arrow is over the one it's about. */
  const placed = (about: RegExp): void => {
    for (const name of names) {
      const r = figure(name).element().getBoundingClientRect();
      const under = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      expect(figure(name).element().contains(under), `${String(name)} is covered`).toBe(true);
    }
    const tip = dialog.element().querySelector('.mf-glance-card[data-tip] > .mf-glance-tip')?.getBoundingClientRect();
    const r = figure(about).element().getBoundingClientRect();
    if (!tip) throw new Error('no arrow');
    expect(Math.abs(tip.left + tip.width / 2 - (r.left + r.width / 2))).toBeLessThan(1.5);
    expect(tip.bottom).toBeLessThan(r.top);
    expect(document.querySelectorAll('[data-pane][aria-expanded="true"]')).toHaveLength(1);
  };
  const listed = (name: string): (string | null | undefined)[] =>
    [...card(name).element().querySelectorAll('section li')].map((li) => li.textContent);

  await figure(/^Memory/).hover();
  await expect.element(card('Memory')).toBeVisible();
  await expect.element(card('Memory').getByText('Cached')).toBeVisible();
  await vi.waitFor(() => {
    expect(listed('Memory')).toEqual(['smbd24 MB', 'milkflintd8 MB', 'dnsmasq4 MB', 'procd2 MB']);
  });
  placed(/^Memory/);

  await figure(/^CPU temp/).hover();
  await expect.element(card('Temperatures').getByText('49–58 °C')).toBeVisible();
  await expect.element(card('Temperatures').getByText('47 °C')).toBeVisible();
  await new Promise((r) => setTimeout(r, 250));
  placed(/^CPU temp/);

  await figure(/^Responsiveness/).hover();
  await expect.element(card('Responsiveness').getByText('Ping to 1.1.1.1')).toBeVisible();
  await expect.element(card('Responsiveness').getByText('Excellent')).toBeVisible();
  await expect.element(card('Responsiveness').getByRole('img', { name: /last hour/ })).toBeVisible();
  await new Promise((r) => setTimeout(r, 250));
  placed(/^Responsiveness/);
  // on into the card, it stays
  const at = figure(/^Responsiveness/)
    .element()
    .getBoundingClientRect();
  await glide([at.left + 20, at.top + 10], [at.left + 120, at.top - 150]);
  await new Promise((r) => setTimeout(r, 400));
  await expect.element(card('Responsiveness')).toBeVisible();

  // the processor's needs two readings, and names only what's at work
  await figure(/^CPU(?! temp)/).hover();
  await expect.element(card('CPU')).toBeVisible();
  await vi.waitFor(
    () => {
      expect(listed('CPU')).toEqual(['milkflintd10%', 'ksoftirqd/05.0%', 'dnsmasq2.0%']);
    },
    { timeout: 4000 },
  );

  // clicked, it has the focus and stays; Escape gives it back to the figure
  await figure(/^Memory/).click();
  await expect.element(card('Memory')).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(card('Memory')).not.toBeInTheDocument();
  await expect.element(figure(/^Memory/)).toHaveFocus();
  await expect.element(dialog).toBeVisible();
  // and nobody asks any more
  expect(
    screen.client
      .getQueryCache()
      .find({ queryKey: ['processes', 'list'] })
      ?.getObserversCount(),
  ).toBe(0);
});

test('without the list of programs, or anything measuring the pings, the cards say what there is', async ({ onTestFinished }) => {
  const { state, restore } = router({ ap: true });
  onTestFinished(restore);
  state.processes = false;
  const { screen, trigger } = await shell(1340, 900);
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  await expect.element(dialog.getByRole('button', { name: /^Responsiveness/ })).not.toBeInTheDocument();
  await dialog.getByRole('button', { name: /^Memory/ }).click();
  const memory = dialog.getByRole('region', { name: 'Memory', exact: true });
  await expect.element(memory.getByText('Buffered')).toBeVisible();
  await expect.element(memory.getByText('Using the most memory')).not.toBeInTheDocument();
});

test('it comes out of the logo it was opened from and goes back into it, and is gone after', async ({ onTestFinished }) => {
  const { restore } = router();
  onTestFinished(restore);
  const { screen, trigger } = await shell(1340, 900);
  const logo = trigger.element().querySelector('svg')?.getBoundingClientRect();
  if (!logo) throw new Error('no logo');
  await trigger.hover();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  /** Where the glass starts, or ends up: its layer's offsets from the panel, at that end of its motion. */
  const glass = (state: 'open' | 'closed'): number[] => {
    const panel = document.querySelector('.mf-glance');
    const running = document.getAnimations().filter((a) => a.effect instanceof KeyframeEffect && a.effect.target === panel);
    expect(running.length).toBeGreaterThan(0);
    for (const a of running) {
      a.pause();
      a.currentTime = state === 'open' ? 0 : Number(a.effect?.getComputedTiming().endTime) - 0.01;
    }
    const box = panel?.getBoundingClientRect() ?? new DOMRect();
    const at = getComputedStyle(panel ?? document.body, '::before');
    const ends = [box.left + parseFloat(at.left), box.top + parseFloat(at.top), box.right - parseFloat(at.right)];
    for (const a of running) a.play();
    return ends;
  };
  await trigger.click();
  await expect.element(dialog).toBeInTheDocument();
  for (const [i, at] of glass('open').entries())
    expect(Math.abs(at - ([logo.left, logo.top, logo.right][i] ?? 0)), `side ${String(i)}`).toBeLessThan(2);
  await expect.element(dialog.getByRole('status')).toBeVisible();
  await new Promise((r) => setTimeout(r, 600));
  await userEvent.keyboard('{Escape}');
  await vi.waitFor(() => {
    expect(document.querySelector('.mf-glance')?.getAttribute('data-state')).toBe('closed');
  });
  for (const [i, at] of glass('closed').entries())
    expect(Math.abs(at - ([logo.left, logo.top, logo.right][i] ?? 0)), `side ${String(i)}`).toBeLessThan(4);
  await expect.element(dialog).not.toBeInTheDocument();
  await expect.element(trigger).toHaveFocus();
});

test('the page behind it scrolls and stays in use, and a click there closes it and does what it does', async ({
  onTestFinished,
}) => {
  const { restore } = router();
  onTestFinished(restore);
  await page.viewport(1340, 900);
  const pressed = vi.fn();
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AppShell title="Home" route="dashboard">
        <div className="flex h-[300vh] justify-end">
          <button type="button" className="h-10" onClick={pressed}>
            Behind it
          </button>
        </div>
      </AppShell>
    </TooltipProvider>,
  );
  const trigger = screen.getByRole('button', { name: /^MilkGlance ·/ }).first();
  await trigger.click();
  const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
  await expect.element(dialog.getByRole('status')).toBeVisible();
  await new Promise((r) => setTimeout(r, 600));
  // in the corner by the logo, with the right half of the page in the clear
  const box = dialog.element().getBoundingClientRect();
  const logo = trigger.element().getBoundingClientRect();
  expect(box.left).toBeLessThan(logo.right);
  expect(box.top - logo.bottom).toBeLessThan(24);
  expect(box.right).toBeLessThan(1340 * 0.6);
  // its arrow stands on its edge and points at the logo
  const arrow = dialog.element().querySelector('.mf-glance-arrow')?.getBoundingClientRect() ?? new DOMRect();
  const mark = trigger.element().querySelector('svg')?.getBoundingClientRect() ?? new DOMRect();
  expect(arrow.height).toBeGreaterThan(5);
  expect(Math.abs(arrow.left + arrow.width / 2 - (mark.left + mark.width / 2))).toBeLessThan(1);
  expect(Math.abs(arrow.bottom - box.top)).toBeLessThan(1.5);
  expect(arrow.top).toBeGreaterThanOrEqual(mark.bottom);

  // nothing holds the page
  expect(getComputedStyle(document.body).pointerEvents).toBe('auto');
  expect(getComputedStyle(document.body).overflow).not.toBe('hidden');
  const wheel = new WheelEvent('wheel', { deltaY: 200, bubbles: true, cancelable: true });
  screen.getByText('Behind it').element().dispatchEvent(wheel);
  expect(wheel.defaultPrevented).toBe(false);
  window.scrollTo(0, 400);
  await vi.waitFor(() => {
    expect(window.scrollY).toBe(400);
  });
  // nor is its scrollbar a click elsewhere
  document.documentElement.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'mouse' }));
  await new Promise((r) => setTimeout(r, 400));
  await expect.element(dialog).toBeVisible();
  expect(dialog.element().getBoundingClientRect().top).toBe(box.top);

  window.scrollTo(0, 0);
  await screen.getByRole('button', { name: 'Behind it' }).click();
  expect(pressed).toHaveBeenCalledTimes(1);
  await expect.element(dialog).not.toBeInTheDocument();
});

test('its opacity is set in the title’s line, never under 5%, kept for the next time, and put back', async ({
  onTestFinished,
}) => {
  const { restore } = router();
  onTestFinished(restore);
  const dark = document.documentElement.getAttribute('data-darkmode');
  onTestFinished(() => {
    glassOpacity.save(undefined);
    if (dark === null) document.documentElement.removeAttribute('data-darkmode');
    else document.documentElement.setAttribute('data-darkmode', dark);
  });
  for (const [width, height, scheme, own] of [
    [1340, 900, 'false', '72'],
    [1340, 900, 'true', '82'],
    [390, 844, 'false', '72'],
  ] as const) {
    document.documentElement.setAttribute('data-darkmode', scheme);
    const { screen, trigger } = await shell(width, height);
    await trigger.click();
    const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
    await expect.element(dialog.getByRole('status')).toBeVisible();
    await new Promise((r) => setTimeout(r, 600));
    /** How opaque the glass is drawn. */
    const veil = (selector = '.mf-glance'): number => {
      const color = getComputedStyle(document.querySelector(selector) ?? document.body, '::before').backgroundColor;
      return Math.round(Number(/\/ ([\d.]+)\)/.exec(color)?.[1] ?? 1) * 100);
    };
    expect(veil()).toBe(Number(own));
    const settings = dialog.getByRole('button', { name: 'MilkGlance settings' });
    await expect.element(settings).toHaveAttribute('aria-expanded', 'false');
    await settings.click();
    await expect.element(settings).toHaveAttribute('aria-expanded', 'true');
    const slider = dialog.getByRole('slider', { name: 'Opacity' });
    await expect.element(slider).toHaveFocus();
    await expect.element(slider).toHaveValue(own);
    await expect.element(dialog.getByRole('button', { name: 'Reset' })).not.toBeInTheDocument();
    // it, the settings and the X are all in reach
    const [line, x] = [slider, dialog.getByRole('button', { name: 'Close' })].map((l) => l.element().getBoundingClientRect());
    expect(line?.width).toBeGreaterThan(80);
    expect(x?.right).toBeLessThanOrEqual(dialog.element().getBoundingClientRect().right);

    await userEvent.keyboard('{Home}');
    await expect.element(slider).toHaveValue('5');
    await userEvent.keyboard('{ArrowLeft}');
    await expect.element(slider).toHaveValue('5');
    await expect.element(slider).toHaveAttribute('aria-valuetext', '5%');
    expect(veil()).toBe(5);
    expect(localStorage.getItem('milkflint.glance-opacity')).toBe('5');
    if (width > 1000) {
      // the details lie on the panel's own text, so they're never that clear
      await dialog.getByRole('button', { name: /^Devices/ }).click();
      await vi.waitFor(() => {
        expect(veil('.mf-glance-pane')).toBeGreaterThan(40);
      });
      await dialog.getByRole('button', { name: /^Devices/ }).click();
    }

    // Escape leaves the settings, then the panel, and the choice stays
    await slider.click();
    await userEvent.keyboard('{End}{Escape}');
    await expect.element(slider).not.toBeInTheDocument();
    await expect.element(settings).toHaveFocus();
    await userEvent.keyboard('{Escape}');
    await expect.element(dialog).not.toBeInTheDocument();
    await trigger.click();
    await expect.element(dialog.getByText('MilkGlance', { exact: true }).last()).toBeVisible();
    await vi.waitFor(() => {
      expect(veil()).toBe(100);
    });

    await settings.click();
    await dialog.getByRole('button', { name: 'Reset' }).click();
    await expect.element(slider).toHaveValue(own);
    await expect.element(slider).toHaveFocus();
    expect(veil()).toBe(Number(own));
    expect(localStorage.getItem('milkflint.glance-opacity')).toBeNull();
    await cleanup();
  }
});

test('its frost is turned off and on beside the slider, kept for the next time, and put back with the opacity', async ({
  onTestFinished,
}) => {
  const { restore } = router();
  onTestFinished(restore);
  onTestFinished(() => {
    glassOpacity.save(undefined);
    glassFrost.save(undefined);
  });
  /** How much what's behind is blurred, in px. */
  const blur = (selector = '.mf-glance', part?: string): number => {
    const filter = getComputedStyle(document.querySelector(selector) ?? document.body, part).backdropFilter;
    return Number(/blur\(([\d.]+)px\)/.exec(filter)?.[1] ?? 0);
  };
  for (const [width, height] of [
    [1340, 900],
    [390, 844],
  ] as const) {
    const wide = width > 1000;
    const { screen, trigger } = await shell(width, height);
    await trigger.click();
    const dialog = screen.getByRole('dialog', { name: 'MilkGlance' });
    await expect.element(dialog.getByRole('status')).toBeVisible();
    await new Promise((r) => setTimeout(r, 600));
    expect(blur('.mf-glance', '::before')).toBeGreaterThan(20);
    const settings = dialog.getByRole('button', { name: 'MilkGlance settings' });
    await settings.click();
    const frost = dialog.getByRole('switch', { name: 'Frosted' });
    await expect.element(frost).toBeChecked();
    // beside the slider: in the title's line where there's room, else under it, so the slider keeps its length
    const [line, own, x, panel] = [dialog.getByRole('slider'), frost, dialog.getByRole('button', { name: 'Close' }), dialog].map(
      (l) => l.element().getBoundingClientRect(),
    );
    const middle = (r?: DOMRect): number => (r === undefined ? 0 : r.top + r.height / 2);
    expect(Math.abs(middle(line) - middle(own))).toBeLessThan(2);
    expect(middle(line) > (x?.bottom ?? 0)).toBe(!wide);
    expect(line?.width).toBeGreaterThan(150);
    expect(own?.right).toBeLessThanOrEqual(panel?.right ?? 0);

    await frost.click();
    await expect.element(frost).not.toBeChecked();
    await vi.waitFor(() => {
      expect(blur('.mf-glance', '::before')).toBe(0);
    });
    expect(localStorage.getItem('milkflint.glance-frost')).toBe('false');
    // the title's strip is clear with it; on a phone the panel scrolls under it, so it stays
    expect(blur('.mf-glance-head') > 0).toBe(!wide);
    if (wide) {
      // the details lie on the panel's own text, so they keep some
      await dialog.getByRole('button', { name: /^Devices/ }).click();
      await vi.waitFor(() => {
        expect(blur('.mf-glance-pane', '::before')).toBeGreaterThan(8);
      });
      await dialog.getByRole('button', { name: /^Devices/ }).click();
    }

    await dialog.getByRole('button', { name: 'Close' }).last().click();
    await expect.element(dialog).not.toBeInTheDocument();
    await trigger.click();
    await expect.element(dialog.getByRole('status')).toBeVisible();
    await vi.waitFor(() => {
      expect(blur('.mf-glance', '::before')).toBe(0);
    });

    // the opacity is as it comes, but there's something to put back
    await settings.click();
    await expect.element(frost).not.toBeChecked();
    await dialog.getByRole('button', { name: 'Reset' }).click();
    await expect.element(frost).toBeChecked();
    await expect.element(dialog.getByRole('button', { name: 'Reset' })).not.toBeInTheDocument();
    await vi.waitFor(() => {
      expect(blur('.mf-glance', '::before')).toBeGreaterThan(20);
    });
    expect(localStorage.getItem('milkflint.glance-frost')).toBeNull();
    await cleanup();
  }
});
