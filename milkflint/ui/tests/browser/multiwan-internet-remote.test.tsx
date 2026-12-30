// Real-browser tests for Multi-WAN secondary WAN configuration on the Internet
// page (switching connections, configuring LuCI-compatible 802.1q VLANs,
// unsaved-switch guard, single-WAN hiding the switcher) and Remote Access under
// Inverted Dual-WAN with DDNS endpoint quick-picks and Multi-WAN notices.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InternetPage } from '@/features/internet/page';
import { internetQueries } from '@/features/internet/queries';
import { RemoteAccessPage } from '@/features/remote-access/page';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const state = vi.hoisted(
  (): {
    configs: Record<string, Record<string, unknown>>;
    interfaces: unknown[];
    mwanHealth: Record<string, unknown>;
    saved: unknown[];
  } => ({
    configs: {},
    interfaces: [],
    mwanHealth: {},
    saved: [],
  }),
);

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'uci' && method === 'get') {
        const values = state.configs[String(params['config'])];
        if (values === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
        return Promise.resolve(schema.parse({ values }));
      }
      if (object === 'network.interface' && method === 'dump') {
        return Promise.resolve(schema.parse({ interface: state.interfaces }));
      }
      if (object === 'mwan3' && method === 'status' && params['section'] === 'interfaces') {
        return Promise.resolve(schema.parse({ interfaces: state.mwanHealth }));
      }
      if (object === 'luci' && method === 'getBuiltinEthernetPorts') {
        return Promise.resolve(
          schema.parse({
            result: [
              { role: 'wan', device: 'eth1' },
              { role: 'lan', device: 'lan1' },
              { role: 'lan', device: 'lan2' },
              { role: 'lan', device: 'lan3' },
            ],
          }),
        );
      }
      if (object === 'milkflint.vpn' && method === 'status') {
        return Promise.resolve(schema.parse({ installed: true, now: 1_700_000_000, interfaces: [], tunnel: null, tunnels: {} }));
      }
      if (object === 'milkflint.openvpn' && method === 'status') {
        return Promise.resolve(schema.parse({ installed: false, dco_available: false, now: 0, instances: {} }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  applyChanges: (changes: unknown[]) => {
    state.saved.push(...changes);
    return Promise.resolve({ nothingChanged: false });
  },
}));

function setupInvertedDualWan(): void {
  state.configs = {
    network: {
      lan: { '.name': 'lan', '.type': 'interface', proto: 'static', device: 'br-lan', ipaddr: ['192.168.1.1/24'] },
      wan: { '.name': 'wan', '.type': 'interface', proto: 'dhcp', device: 'eth1', metric: '20' },
      wan6: { '.name': 'wan6', '.type': 'interface', proto: 'dhcpv6', device: 'eth1' },
      mfwan_lan1: {
        '.name': 'mfwan_lan1',
        '.type': 'interface',
        proto: 'dhcp',
        device: 'lan1',
        mf_managed: '1',
        mf_bridge: 'br-lan',
        metric: '10',
      },
    },
    firewall: {
      lan: { '.name': 'lan', '.type': 'zone', name: 'lan', network: ['lan'] },
      wan: { '.name': 'wan', '.type': 'zone', name: 'wan', network: ['wan', 'wan6', 'mfwan_lan1'] },
    },
    mwan3: {
      globals: { '.name': 'globals', '.type': 'globals', enabled: '1', mmx_mask: '0x3F00', mf_strategy: 'backup' },
      mfwan_lan1: {
        '.name': 'mfwan_lan1',
        '.type': 'interface',
        mf_managed: '1',
        enabled: '1',
        family: 'ipv4',
        track_ip: ['1.1.1.1'],
      },
      wan: { '.name': 'wan', '.type': 'interface', mf_managed: '1', enabled: '1', family: 'ipv4', track_ip: ['1.1.1.1'] },
    },
    ddns: {
      home_v4: {
        '.name': 'home_v4',
        '.type': 'service',
        enabled: '1',
        service_name: 'desec.io',
        lookup_host: 'home.example.com',
        domain: 'home.example.com',
        ip_source: 'network',
        ip_network: 'mfwan_lan1',
        interface: 'mfwan_lan1',
      },
      home_v6: {
        '.name': 'home_v6',
        '.type': 'service',
        enabled: '1',
        service_name: 'desec.io',
        lookup_host: 'home.example.com',
        domain: 'home.example.com',
        use_ipv6: '1',
        ip_source: 'network',
        ip_network: 'wan6',
        interface: 'wan6',
      },
    },
    milkflint: {},
  };
  state.interfaces = [
    { interface: 'lan', up: true, proto: 'static', device: 'br-lan', 'ipv4-address': [{ address: '192.168.1.1', mask: 24 }] },
    {
      interface: 'wan',
      up: true,
      proto: 'dhcp',
      device: 'eth1',
      l3_device: 'eth1',
      uptime: 900,
      'ipv4-address': [{ address: '192.168.38.181', mask: 24 }],
      route: [{ target: '0.0.0.0', mask: 0, nexthop: '192.168.38.1' }],
      'dns-server': ['192.168.38.1'],
    },
    {
      interface: 'mfwan_lan1',
      up: true,
      proto: 'dhcp',
      device: 'lan1',
      l3_device: 'lan1',
      uptime: 3600,
      'ipv4-address': [{ address: '203.0.113.10', mask: 24 }],
      route: [{ target: '0.0.0.0', mask: 0, nexthop: '203.0.113.1' }],
      'dns-server': ['9.9.9.9'],
    },
  ];
  state.mwanHealth = {
    mfwan_lan1: { status: 'online', up: true, running: true, tracking: 'active', track_ip: [] },
    wan: { status: 'online', up: true, running: true, tracking: 'active', track_ip: [] },
  };
}

beforeEach(() => {
  state.saved = [];
  setupInvertedDualWan();
});

afterEach(async () => {
  await cleanup();
});

test('Internet page switches between Primary LAN 1 and Backup WAN and saves LuCI-compatible VLAN 35 on WAN 2', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetPage />
    </TooltipProvider>,
    { path: '/internet' },
  );

  // Switcher shows Primary LAN 1 first and live answer shows its public IP
  const lan1Tab = screen.getByRole('tab', { name: /LAN 1/ });
  const wanTab = screen.getByRole('tab', { name: /WAN/ });
  await expect.element(lan1Tab).toHaveAttribute('aria-selected', 'true');
  await expect.element(screen.getByText('203.0.113.10')).toBeVisible();

  // Switch to Backup WAN and confirm live answer updates to secondary WAN's address
  await wanTab.click();
  await expect.element(wanTab).toHaveAttribute('aria-selected', 'true');
  await expect.element(screen.getByText('192.168.38.181')).toBeVisible();

  // Switch back to LAN 1, configure VLAN ID 35, test unsaved switch guard, cancel, then save
  await lan1Tab.click();
  const vlanInput = screen.getByRole('textbox', { name: 'VLAN ID' });
  await vlanInput.fill('35');

  // Attempting to switch while dirty prompts before discarding
  await wanTab.click();
  await expect.element(page.getByRole('dialog', { name: 'Discard unsaved changes?' })).toBeVisible();
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(lan1Tab).toHaveAttribute('aria-selected', 'true');

  // Save applies LuCI-compatible 802.1q device section for mfwan_lan1
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(state.saved.length).toBeGreaterThan(0);
  });
  expect(state.saved).toContainEqual({
    op: 'add',
    config: 'network',
    type: 'device',
    name: 'mfwan_lan1_vlan',
    values: { type: '8021q', ifname: 'lan1', vid: '35', name: 'lan1.35' },
  });
  expect(state.saved).toContainEqual({
    op: 'set',
    config: 'network',
    section: 'mfwan_lan1',
    values: { device: 'lan1.35', mf_metric: '10' },
  });
  const unsetOp = state.saved.find(
    (c): c is { op: 'unset'; config: string; section: string; options: string[] } =>
      typeof c === 'object' && c !== null && 'op' in c && c.op === 'unset' && 'section' in c && c.section === 'mfwan_lan1',
  );
  expect(unsetOp?.options).toContain('mf_managed');
  expect(unsetOp?.options).toContain('mf_bridge');
});

test('Internet page stays on the connection it opened with, edits and all, when another becomes the first', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetPage />
    </TooltipProvider>,
    { path: '/internet' },
  );
  const lan1Tab = screen.getByRole('tab', { name: /LAN 1/ });
  await expect.element(lan1Tab).toHaveAttribute('aria-selected', 'true');
  const vlanInput = screen.getByRole('textbox', { name: 'VLAN ID' });
  await vlanInput.fill('35');

  // Multi-WAN turned off elsewhere: WAN is listed first again
  state.configs['mwan3'] = {};
  await screen.client.invalidateQueries({ queryKey: internetQueries.data().queryKey });
  await expect.element(screen.getByRole('tab').first()).toHaveTextContent('WANeth1');
  await expect.element(lan1Tab).toHaveAttribute('aria-selected', 'true');
  await expect.element(vlanInput).toHaveValue('35');
});

test('Internet page hides connection switcher on a single-WAN router', async () => {
  state.configs['network'] = {
    wan: { '.name': 'wan', '.type': 'interface', proto: 'dhcp', device: 'eth1' },
    wan6: { '.name': 'wan6', '.type': 'interface', proto: 'dhcpv6', device: 'eth1' },
  };
  state.configs['firewall'] = {
    wan: { '.name': 'wan', '.type': 'zone', name: 'wan', network: ['wan', 'wan6'] },
  };
  state.configs['mwan3'] = { globals: { '.name': 'globals', '.type': 'globals', enabled: '0' } };

  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetPage />
    </TooltipProvider>,
    { path: '/internet' },
  );
  await expect.element(screen.getByRole('heading', { name: 'Connection settings' })).toBeVisible();
  expect(screen.getByRole('tablist', { name: 'Internet connections' }).elements()).toHaveLength(0);
});

test('Remote access resolves primary mfwan_lan1 IP, shows deduplicated DDNS picker, and warns when pinned under Multi-WAN', async () => {
  window.location.hash = '#/remote-access';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <RemoteAccessPage />
    </TooltipProvider>,
  );

  // Endpoint placeholder uses primary mfwan_lan1 public IP (203.0.113.10), not secondary wan (192.168.38.181)
  const endpointInput = screen.getByRole('textbox', { name: 'Address devices connect to' });
  await expect.element(endpointInput).toHaveAttribute('placeholder', '203.0.113.10');

  // Dynamic DNS status row lists active hostname and Manage Dynamic DNS link
  await expect.element(screen.getByText(/Updating home\.example\.com\./)).toBeVisible();
  await expect.element(screen.getByRole('link', { name: 'Manage Dynamic DNS' })).toBeVisible();

  // Deduplicated DDNS quick-pick button (only 1 button even though IPv4 + IPv6 entries share home.example.com)
  const ddnsButtons = screen.getByRole('button', { name: 'home.example.com' });
  expect(ddnsButtons.elements()).toHaveLength(1);
  await ddnsButtons.click();
  await expect.element(endpointInput).toHaveValue('home.example.com');

  // Selecting the network-pinned DDNS hostname under Multi-WAN failover surfaces the warning
  await expect.element(screen.getByText(/This hostname is pinned to LAN 1/)).toBeVisible();
});
