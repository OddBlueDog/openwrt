// Network -> Diagnostics in a real browser against a pretend router: readiness
// answer strip, Ping validation + structured summary + raw output, Traceroute
// hop table, DNS lookup records + custom server, and live ARP/NDP neighbours
// loaded only when its tab is active.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DiagnosticsPage } from '@/features/diagnostics/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({
  arpScanInstalled: false,
  neighbourCalls: 0,
  calls: [] as { method: string; params: Record<string, unknown> }[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object} ${method}`;
      if (object === 'milkflint.diagnostics') router.calls.push({ method, params });

      if (key === 'milkflint.diagnostics capabilities') {
        return Promise.resolve(
          schema.parse({
            tools: {
              ping: true,
              ping6: true,
              traceroute: true,
              traceroute6: true,
              nslookup: true,
              arp_scan: router.arpScanInstalled,
            },
            defaults: { ping: 'openwrt.org', route: 'openwrt.org', dns: 'openwrt.org' },
          }),
        );
      }
      if (key === 'network.interface dump') {
        return Promise.resolve(
          schema.parse({
            interface: [
              {
                interface: 'lan',
                up: true,
                proto: 'static',
                device: 'br-lan',
                l3_device: 'br-lan',
                'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
              },
              {
                interface: 'wan',
                up: true,
                proto: 'dhcp',
                device: 'eth1',
                l3_device: 'eth1',
                'ipv4-address': [{ address: '203.0.113.10', mask: 24 }],
                route: [{ target: '0.0.0.0', mask: 0, nexthop: '203.0.113.1' }],
                'dns-server': ['1.1.1.1'],
              },
              {
                interface: 'wan6',
                up: true,
                proto: 'dhcpv6',
                device: 'eth1',
                l3_device: 'eth1',
                'ipv6-prefix': [{ address: '2001:db8:1234::', mask: 56 }],
              },
            ],
          }),
        );
      }
      if (key === 'luci-rpc getHostHints') {
        return Promise.resolve(schema.parse({ 'aa:bb:cc:dd:ee:01': { name: 'workstation.lan', ipaddrs: ['192.168.1.42'] } }));
      }
      if (key === 'luci-rpc getDHCPLeases') {
        return Promise.resolve(schema.parse({ dhcp_leases: [], dhcp6_leases: [] }));
      }
      if (key === 'milkflint.diagnostics ping') {
        return Promise.resolve(
          schema.parse({
            ok: true,
            command: `/bin/ping -4 -c 5 -W 1 ${String(params['host'])}`,
            code: 0,
            stdout: [
              `PING ${String(params['host'])} (64.226.122.113): 56 data bytes`,
              '64 bytes from 64.226.122.113: seq=0 ttl=55 time=12.4 ms',
              '64 bytes from 64.226.122.113: seq=1 ttl=55 time=11.8 ms',
              '--- openwrt.org ping statistics ---',
              '2 packets transmitted, 2 packets received, 0% packet loss',
              'round-trip min/avg/max = 11.8/12.1/12.4 ms',
            ].join('\n'),
            stderr: '',
            duration_ms: 1050,
            timed_out: false,
          }),
        );
      }
      if (key === 'milkflint.diagnostics traceroute') {
        return Promise.resolve(
          schema.parse({
            ok: true,
            command: `/bin/traceroute -q 1 -w 1 -m 20 -n ${String(params['host'])}`,
            code: 0,
            stdout: [
              'traceroute to openwrt.org (64.226.122.113), 20 hops max, 46 byte packets',
              ' 1  203.0.113.1  1.200 ms',
              ' 2  *',
              ' 3  64.226.122.113  12.400 ms',
            ].join('\n'),
            stderr: '',
            duration_ms: 2100,
            timed_out: false,
          }),
        );
      }
      if (key === 'milkflint.diagnostics nslookup') {
        return Promise.resolve(
          schema.parse({
            ok: true,
            command: `/usr/bin/nslookup -type=MX ${String(params['host'])} 1.1.1.1`,
            code: 0,
            stdout: [
              'Server:\t\t1.1.1.1',
              'Address:\t1.1.1.1:53',
              '',
              'Non-authoritative answer:',
              'openwrt.org\tmail exchanger = 10 mail.openwrt.org',
            ].join('\n'),
            stderr: '',
            duration_ms: 42,
            timed_out: false,
          }),
        );
      }
      if (key === 'milkflint.diagnostics arp_scan') {
        return Promise.resolve(
          schema.parse({
            ok: true,
            command: 'arp-scan -l --rtt -I br-lan',
            code: 0,
            stdout: [
              '192.168.1.42\taa:bb:cc:dd:ee:01\t(Unknown: locally administered)\tRTT=0.120 ms',
              '192.168.1.42\taa:bb:cc:dd:ee:01\t(Unknown: locally administered) (DUP: 2)\tRTT=0.200 ms',
              '192.168.1.42\tb8:27:eb:11:22:33\t(Unknown) (DUP: 3)\tRTT=1.083 ms',
            ].join('\n'),
            stderr: '',
            duration_ms: 1900,
            timed_out: false,
          }),
        );
      }
      if (key === 'milkflint.diagnostics neighbours') {
        router.neighbourCalls++;
        return Promise.resolve(
          schema.parse({
            neighbours: [
              { ip: '192.168.1.42', mac: 'aa:bb:cc:dd:ee:01', dev: 'br-lan', family: 'ipv4', state: 0x02 },
              { ip: 'fe80::1', mac: 'b8:27:eb:11:22:33', dev: 'eth1', family: 'ipv6', state: 0x04 },
            ],
          }),
        );
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

beforeEach(() => {
  router.arpScanInstalled = false;
  router.neighbourCalls = 0;
  router.calls = [];
});

afterEach(async () => {
  await cleanup();
});

async function openPage(sub = ''): Promise<void> {
  await renderWithProviders(
    <TooltipProvider>
      <DiagnosticsPage />
    </TooltipProvider>,
    { path: `/diagnostics${sub}` },
  );
  await expect.element(page.getByRole('region', { name: 'Network readiness' })).toBeVisible();
}

test('shows network readiness and runs Ping with validation, structured summary and raw output', async () => {
  await openPage();
  const strip = page.getByRole('region', { name: 'Network readiness' });
  await expect.element(strip.getByText(/203\.0\.113\.10\/24/)).toBeVisible();
  await expect.element(strip.getByText(/Prefix 2001:db8:1234::\/56/)).toBeVisible();
  expect(router.neighbourCalls).toBe(0);

  const input = page.getByRole('textbox', { name: 'Target host or IP' });
  await input.fill('-bad-flag');
  await page.getByRole('button', { name: 'Run ping' }).click();
  await expect.element(page.getByText('A hostname or address cannot start with a hyphen.')).toBeVisible();

  await page.getByRole('button', { name: 'WAN gateway' }).click();
  await expect.element(input).toHaveValue('203.0.113.1');
  await page.getByRole('button', { name: 'Run ping' }).click();

  await expect.element(page.getByText('Reachable')).toBeVisible();
  await expect.element(page.getByText('2 / 2 received (0% loss)')).toBeVisible();
  await expect.element(page.getByText('11.8 / 12.1 / 12.4 ms')).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Copy output' })).toBeVisible();
});

test('Traceroute parses hops into a table and marks destination reached', async () => {
  await openPage('/traceroute');
  await page.getByRole('button', { name: 'Run traceroute' }).click();
  await expect.element(page.getByText('Destination reached')).toBeVisible();
  await expect.element(page.getByText('3 hops (2 answered)')).toBeVisible();
  await expect.element(page.getByText('No reply (*)').first()).toBeVisible();
});

test('DNS lookup passes custom server and parses records', async () => {
  await openPage('/nslookup');
  await page.getByRole('button', { name: '1.1.1.1 (Cloudflare)' }).click();
  await page.getByRole('button', { name: 'Look up' }).click();
  await expect.element(page.getByText('1 record')).toBeVisible();
  await expect.element(page.getByText('10 mail.openwrt.org').first()).toBeVisible();
  const call = router.calls.find((c) => c.method === 'nslookup');
  expect(call?.params).toEqual({ host: 'openwrt.org', server: '1.1.1.1', record_type: '' });
});

test('Neighbours & ARP tab loads live table only when opened, enriches hostnames and explains optional arp-scan', async () => {
  await openPage('/neighbours');
  await expect.poll(() => router.neighbourCalls).toBe(1);
  await expect.element(page.getByText('workstation').first()).toBeVisible();
  await expect.element(page.getByText('2 entries · 1 reachable')).toBeVisible();
  await expect.element(page.getByText(/apk add arp-scan/)).toBeVisible();
  await expect.element(page.getByText('Raspberry Pi Foundation').first()).toBeVisible();
  await page.getByRole('searchbox', { name: /Find by address/ }).fill('raspberry');
  await expect.element(page.getByText('workstation').first()).not.toBeInTheDocument();
  await expect.element(page.getByText('Raspberry Pi Foundation').first()).toBeVisible();
  expect(router.calls.some((c) => c.method === 'arp_scan')).toBe(false);
});

test('ARP runs only on request and distinguishes repeat replies from different devices answering for one IP', async () => {
  router.arpScanInstalled = true;
  await openPage('/neighbours');
  const scans = () => router.calls.filter((c) => c.method === 'arp_scan');
  expect(scans()).toHaveLength(0);
  await page.getByRole('button', { name: 'Run ARP scan' }).click();
  const table = page.getByRole('table', { name: 'ARP scan results' });
  const known = table.getByRole('row').filter({ hasText: 'workstation' });
  await expect.element(known.getByText('private address')).toBeVisible();
  await expect.element(known.getByText('0.12 ms')).toBeVisible();
  await expect.element(known.getByText('2', { exact: true })).toBeVisible();
  const other = table.getByRole('row').filter({ hasText: 'Raspberry Pi Foundation' });
  await expect.element(other.getByText('1.083 ms')).toBeVisible();
  await expect.element(other.getByText('Multiple MACs for one IP')).toBeVisible();
  expect(other.getByText('workstation').elements()).toHaveLength(0);
  await page.getByRole('combobox', { name: 'Local interface' }).click();
  await page.getByRole('option', { name: 'wan (eth1)', exact: true }).click();
  await expect.element(table).not.toBeInTheDocument();
  expect(scans()).toEqual([{ method: 'arp_scan', params: { device: 'br-lan' } }]);
});
