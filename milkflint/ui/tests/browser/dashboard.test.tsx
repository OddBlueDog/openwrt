import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InternetDetailsCard } from '@/features/dashboard/internet-details-card';
import { PortsCard } from '@/features/dashboard/ports-card';
import { useDashboard } from '@/features/dashboard/use-dashboard';
import { VpnCard } from '@/features/dashboard/vpn-cards';
import { SystemOverviewPage } from '@/features/system-overview/page';
import { section } from '../uci-fixture';
import { invertedDualWan, liveIface } from '../uplink-fixture';
import { dashboard } from './fixtures';
import { renderWithProviders } from './render';
import { answer } from './router';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

function dualWan() {
  const scenario = invertedDualWan();
  const { network, firewall, mwan3, ports } = scenario.config;
  const busy = dashboard('busy');
  const state = { primary: true, backup: true, connected: true };
  const health = (up: boolean) => ({ up, status: up ? 'online' : 'offline', running: true, tracking: 'active', track_ip: [] });
  const router = settingsRouter(
    {
      network: [
        ...network,
        section('interface', 'wg_out', { proto: 'wireguard' }),
        section('wireguard_wg_out', 'peer', { endpoint_host: 'office.example' }),
      ],
      firewall,
      mwan3,
      milkflint: [],
      dhcp: [],
    },
    (method, params) => {
      switch (method) {
        case 'system.board':
          return [0, busy.board];
        case 'system.info':
          return [0, busy.info];
        case 'milkflint.stats':
          return [0, busy.stats];
        case 'network.interface.dump':
          return [0, { interface: scenario.interfaces }];
        case 'network.device.status':
          return [
            0,
            { eth1: { carrier: true, speed: '2500F' }, lan1: { carrier: true, speed: '1000F' }, lan2: { carrier: false } },
          ];
        case 'mwan3.status':
          return [0, { interfaces: { wan: health(state.backup), mfwan_lan1: health(state.primary) } }];
        case 'luci.getBuiltinEthernetPorts':
          return [0, { result: ports }];
        case 'luci-rpc.getWirelessDevices':
          return [0, {}];
        case 'milkflint.vpn.status':
          return [0, answer(state.connected ? 'busy' : 'quiet', 'milkflint.vpn', 'status', params)];
        default:
          return undefined;
      }
    },
  );
  return { ...router, state, scenario };
}

function Cards(): ReactElement {
  const { data } = useDashboard();
  if (data === undefined) return <></>;
  return (
    <>
      <InternetDetailsCard d={data} ap={false} />
      <PortsCard d={data} />
      <VpnCard />
    </>
  );
}

test('Home follows the live tagged uplink, soft failover, VPN and physical port states', async ({ onTestFinished }) => {
  const router = dualWan();
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <Cards />
    </TooltipProvider>,
    { path: '/' },
  );
  await expect.element(screen.getByText('203.0.113.10')).toBeVisible();
  await expect.element(screen.getByText('203.0.113.1', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('Online', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('Connected', { exact: true })).toBeVisible();
  const ports = screen.getByRole('list', { name: 'Ethernet ports' });
  await expect.element(ports.getByRole('button', { name: /WAN: .*2.5 Gbit/ })).toBeVisible();
  await expect.element(ports.getByRole('button', { name: /LAN 1: .*1 Gbit/ })).toBeVisible();
  await expect.element(ports.getByRole('button', { name: /LAN 2: .*cable/i })).toBeVisible();

  router.state.primary = false;
  router.state.connected = false;
  await screen.client.invalidateQueries();
  await expect.element(screen.getByText('192.168.38.181')).toBeVisible();
  await expect.element(screen.getByText('203.0.113.10')).not.toBeInTheDocument();
  await expect.element(screen.getByText('Off', { exact: true })).toBeVisible();

  // The DHCP leases survive an upstream outage. Both probes can fail
  // while netifd still reports the two physical links as up.
  router.state.backup = false;
  await screen.client.invalidateQueries({ queryKey: ['dashboard', 'readings'] });
  await expect.element(screen.getByText('Offline', { exact: true })).toBeVisible();
  router.scenario.interfaces = router.scenario.interfaces.filter((i) => i.interface === 'lan');
  await screen.client.invalidateQueries({ queryKey: ['dashboard', 'readings'] });
  await expect.element(screen.getByText('No IPv4 address')).toBeVisible();

  // a line that gives IPv6 only is online, for as long as its IPv6 has been up
  router.scenario.interfaces = [
    ...router.scenario.interfaces,
    { interface: 'wan', up: false, proto: 'dhcp', device: 'eth1' },
    liveIface('wan6', { proto: 'dhcpv6', device: 'eth1', ip6: '2001:db8::5', uptime: 7200 }),
  ];
  await screen.client.invalidateQueries({ queryKey: ['dashboard', 'readings'] });
  await expect.element(screen.getByText('Online', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('2001:db8::5')).toBeVisible();
  await expect.element(screen.getByText('Automatic (DHCP)')).toBeVisible();
  await expect.element(screen.getByText('No IPv4 address')).toBeVisible();
});

test('About this router keeps the hardware summary and refreshes the active address and DNS together', async ({
  onTestFinished,
}) => {
  const router = dualWan();
  onTestFinished(router.restore);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <SystemOverviewPage />
    </TooltipProvider>,
    { path: '/system-overview' },
  );
  const refresh = () => screen.client.invalidateQueries({ queryKey: ['system-overview', 'overview'] });
  await expect.element(screen.getByRole('definition').filter({ hasText: /^GL\.iNet GL-MT6000$/ })).toBeVisible();
  await expect.element(screen.getByText('ARMv8 Processor rev 4')).toBeVisible();
  await expect.element(screen.getByText('203.0.113.10/24')).toBeVisible();
  await expect.element(screen.getByText('9.9.9.9, 1.1.1.1')).toBeVisible();
  // the licences, served by the router
  await expect
    .element(screen.getByRole('link', { name: 'MilkFlint’s license (MIT)' }))
    .toHaveAttribute('href', '/licenses/milkflint/LICENSE.txt');
  await expect
    .element(screen.getByRole('link', { name: 'Third-party notices' }))
    .toHaveAttribute('href', '/licenses/milkflint/THIRD-PARTY-NOTICES.txt');
  router.state.primary = false;
  await refresh();
  await expect.element(screen.getByText('192.168.38.181/24')).toBeVisible();
  await expect.element(screen.getByText('192.168.38.1', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('9.9.9.9, 1.1.1.1')).not.toBeInTheDocument();
  router.scenario.interfaces = router.scenario.interfaces.filter((i) => i.interface === 'lan');
  await refresh();
  await expect.element(screen.getByText('not connected', { exact: true })).toBeVisible();
  expect(router.sent.filter((c) => c.method === 'system.board')).toHaveLength(1);
});
