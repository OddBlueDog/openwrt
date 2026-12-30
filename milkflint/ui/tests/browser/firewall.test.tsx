import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cdp, page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { Section } from '@/lib/api/uci';
import { FirewallPage } from '@/features/firewall/page';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { settingsRouter } from './settings-router';

afterEach(async () => {
  await cleanup();
});

function firewallRouter(extra: Section[] = [], milkflint: Section[] = []) {
  const state = { reject: false, pending: false };
  const match = { proto: 'tcp', src: 'lan', dest: 'wan', dest_port: '443' };
  const configs: Record<'network' | 'firewall' | 'milkflint' | 'dhcp' | 'upnpd', Section[]> = {
    network: [
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: '192.168.1.1/24' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'office', { device: 'br-office', proto: 'static', ipaddr: '192.168.8.1/24' }),
    ],
    firewall: [
      section('defaults', 'defaults', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
      section('zone', 'home', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
      section('zone', 'internet', {
        name: 'wan',
        network: ['wan'],
        input: 'REJECT',
        output: 'ACCEPT',
        forward: 'REJECT',
        masq: '1',
      }),
      section('forwarding', 'lanwan', { src: 'lan', dest: 'wan' }),
      section('rule', 'allow', { ...match, name: 'Laptop', src_ip: '192.168.1.15', target: 'ACCEPT' }),
      section('rule', 'block', { ...match, name: 'Deny web', target: 'DROP' }),
      ...extra,
    ],
    milkflint,
    dhcp: [],
    upnpd: [],
  };
  let ordered: string[] = [];
  const router = settingsRouter(configs, (method, params) => {
    switch (method) {
      case 'milkflint.upnp.mappings':
        return [0, { mappings: [] }];
      case 'file.exec':
        if (params['command'] === '/sbin/fw4' && state.pending && state.reject)
          return [0, { code: 1, stderr: 'nft: Error: invalid test rule' }];
        return [0, { code: 0, stdout: '{"nftables":[]}' }];
      case 'uci.apply':
        state.pending = true;
        break;
      case 'uci.order':
        ordered = params['sections'] as string[];
        break;
      case 'uci.confirm':
        if (ordered.length > 0) configs.firewall.sort((a, b) => ordered.indexOf(a['.name']) - ordered.indexOf(b['.name']));
        state.pending = false;
        ordered = [];
        break;
      case 'uci.rollback':
        state.pending = false;
        ordered = [];
        break;
    }
    return undefined;
  });
  return { ...router, state, configs };
}

const draw = () =>
  renderWithProviders(
    <TooltipProvider>
      <FirewallPage />
    </TooltipProvider>,
    { path: '/firewall' },
  );

test('give an unused network its own zone with only the requested forwarding directions', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('tab', { name: 'Zones' }).click();
  await screen.getByRole('button', { name: 'Add zone' }).click();
  const dialog = screen.getByRole('dialog');
  await dialog.getByRole('textbox', { name: /Name/ }).fill('work');
  await dialog.getByRole('button', { name: /office/ }).click();
  await expect
    .element(dialog.getByRole('group', { name: 'May start connections to' }).getByRole('button', { name: 'wan' }))
    .toHaveAttribute('aria-pressed', 'true');
  await dialog.getByRole('group', { name: 'Accepts connections from' }).getByRole('button', { name: 'lan' }).click();
  await dialog.getByRole('button', { name: 'Save zone' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  const adds = router.sent.filter((c) => c.method === 'uci.add').map((c) => c.params);
  expect(adds.find((p) => p['type'] === 'zone')).toMatchObject({ values: { name: 'work', network: ['office'] } });
  expect(adds.filter((p) => p['type'] === 'forwarding').map((p) => p['values'])).toEqual(
    expect.arrayContaining([
      { src: 'lan', dest: 'work' },
      { src: 'work', dest: 'wan' },
    ]),
  );
  expect(adds).toHaveLength(3);
  expect(router.sent.some((c) => c.method === 'uci.confirm')).toBe(true);
});

test('save a named traffic rule with a port and edit a custom rule', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('button', { name: 'Add rule' }).first().click();
  const dialog = screen.getByRole('dialog');
  await dialog.getByRole('button', { name: 'WireGuard' }).click();
  const name = dialog.getByRole('textbox', { name: 'Name' });
  await name.fill('Allow office tunnel');
  const save = dialog.getByRole('button', { name: 'Save rule' });
  await save.click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.find((c) => c.method === 'uci.add')?.params).toMatchObject({
    type: 'rule',
    values: { name: 'Allow office tunnel', src: 'wan', target: 'ACCEPT', dest_port: ['51820'] },
  });
  await screen.getByRole('region', { name: 'Traffic rules' }).getByText('Laptop', { exact: true }).click();
  await expect.element(name).toHaveValue('Laptop');
  await name.fill('Allow laptop');
  await save.click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.find((c) => c.method === 'uci.set')?.params).toMatchObject({
    section: 'allow',
    values: { name: 'Allow laptop' },
  });
});

test('fw4 rejects a reorder, rolls back and reports the reason before the user retries', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('button', { name: 'Reorder' }).click();
  const grip = screen.getByRole('button', { name: /Move Laptop: drag/ });
  await expect.element(grip).toBeVisible();
  (grip.element() as HTMLElement).focus();
  const animate = vi.spyOn(Element.prototype, 'animate');
  onTestFinished(() => {
    animate.mockRestore();
  });
  router.state.reject = true;
  await userEvent.keyboard('{ArrowDown}');
  await expect.element(screen.getByRole('alert').getByText(/invalid test rule.*undone/)).toBeVisible();
  const writes = router.sent.filter((c) => ['uci.order', 'uci.apply', 'uci.rollback', 'uci.confirm'].includes(c.method));
  expect(writes.map((c) => c.method)).toEqual(['uci.order', 'uci.apply', 'uci.rollback']);
  expect(writes[0]?.params['sections']).toEqual(['defaults', 'home', 'internet', 'lanwan', 'block', 'allow']);
  expect(writes[1]?.params).toMatchObject({ rollback: true });
  expect(animate.mock.contexts.filter((node) => node instanceof HTMLLIElement)).toHaveLength(0);
  router.state.reject = false;
  await expect.element(grip).toHaveFocus();
  await userEvent.keyboard('{ArrowDown}');
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.confirm')).toBe(true);
  await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
  await expect.element(grip).toHaveFocus();
  await userEvent.keyboard('{ArrowUp}');
  await expect.poll(() => router.sent.filter((c) => c.method === 'uci.confirm')).toHaveLength(2);
  expect(router.sent.filter((c) => c.method === 'uci.order').at(-1)?.params['sections']).toEqual([
    'defaults',
    'home',
    'internet',
    'lanwan',
    'allow',
    'block',
  ]);
});

test('while a move is being applied the editors cannot open with obsolete UCI IDs', async ({ onTestFinished }) => {
  const router = firewallRouter([
    section('nat', 'outbound', { name: 'Office internet', src: 'wan', src_ip: '192.168.8.0/24', target: 'MASQUERADE' }),
  ]);
  const hold = Promise.withResolvers<undefined>();
  const send = globalThis.fetch;
  globalThis.fetch = async (...args) => {
    const response = await send(...args);
    if (router.state.pending) await hold.promise;
    return response;
  };
  onTestFinished(() => {
    hold.resolve(undefined);
    router.restore();
  });
  const screen = await draw();
  await screen.getByRole('button', { name: 'Reorder' }).click();
  await screen.getByRole('button', { name: 'Move Laptop down' }).click();
  await expect.element(screen.getByRole('button', { name: 'Done' })).toBeDisabled();
  const edit = screen.getByRole('button', { name: 'Edit Laptop' });
  await expect.element(edit).toBeDisabled();
  await screen.getByRole('tab', { name: 'Zones' }).click();
  await expect.element(screen.getByRole('button', { name: 'Edit zone wan' })).toBeDisabled();
  await expect.element(screen.getByRole('button', { name: 'Edit Office internet' })).toBeDisabled();
  await screen.getByRole('table', { name: 'NAT rules' }).getByText('Office internet', { exact: true }).click();
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
  hold.resolve(undefined);
  await screen.getByRole('tab', { name: 'Rules' }).click();
  await expect.element(edit).toBeEnabled();
  expect(edit.element().closest('li')?.value).toBe(2);
});

test('moves save before Done, slide both rows in opposite directions and respect reduced motion', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  const media = cdp() as { send: (method: string, params: unknown) => Promise<unknown> };
  const setMotion = async (value: string) => {
    await media.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value }] });
  };
  onTestFinished(() => setMotion(''));
  await setMotion('no-preference');
  const screen = await draw();
  const reorder = screen.getByRole('button', { name: 'Reorder' });
  await reorder.click();
  const done = screen.getByRole('button', { name: 'Done' });
  await expect.element(screen.getByText('Each move saves automatically. Done exits reorder mode.')).toBeVisible();
  const search = screen.getByRole('searchbox', { name: 'Search rules' });
  await expect.element(search).toBeDisabled();
  const laptop = screen.getByText('Laptop', { exact: true }).element().closest('li');
  const other = screen.getByText('Deny web', { exact: true }).element().closest('li');
  if (laptop === null || other === null) throw new Error('missing rule');
  const animate = vi.spyOn(Element.prototype, 'animate');
  onTestFinished(() => {
    animate.mockRestore();
  });
  await screen.getByRole('button', { name: 'Move Laptop down' }).click();
  await expect.poll(() => laptop.value).toBe(2);
  expect(other.value).toBe(1);
  expect(router.sent.filter((c) => c.method === 'uci.confirm')).toHaveLength(1);
  const offset = (element: Element) => {
    const frames = animate.mock.calls[animate.mock.contexts.indexOf(element)]?.[0];
    if (!Array.isArray(frames)) throw new Error('Missing row animation');
    expect(frames.at(-1)?.['transform']).toBe('none');
    return frames[0]?.['transform'];
  };
  expect(offset(laptop)).toMatch(/^translateY\(-\d+px\)$/);
  expect(offset(other)).toMatch(/^translateY\(\d+px\)$/);
  await done.click();
  await expect.element(search).toBeEnabled();
  expect(router.sent.filter((c) => c.method === 'uci.order')).toHaveLength(1);
  expect(laptop.value).toBe(2);
  await setMotion('reduce');
  animate.mockClear();
  await reorder.click();
  await screen.getByRole('button', { name: 'Move Laptop up' }).click();
  await expect.poll(() => laptop.value).toBe(1);
  expect(other.value).toBe(2);
  expect(animate.mock.contexts.filter((node) => node instanceof HTMLLIElement)).toHaveLength(0);
  expect(router.sent.filter((c) => c.method === 'uci.confirm')).toHaveLength(2);
});

test('reviewing inbound rules includes wildcard inputs, keeps the folded preference and excludes forwards', async ({
  onTestFinished,
}) => {
  window.localStorage.removeItem('milkflint.firewall.show-openwrt-rules');
  const router = firewallRouter([
    section('rule', 'ping', { name: 'Allow-Ping', src: 'wan', family: 'ipv4', proto: 'icmp', target: 'ACCEPT', enabled: '0' }),
    section('rule', 'from_any', { name: 'Clock', src: '*', proto: 'udp', dest_port: '123', target: 'ACCEPT' }),
    section('rule', 'forwarded', { name: 'Forwarded', src: 'wan', dest: 'lan', target: 'REJECT' }),
    section('rule', 'relay', { name: 'Relay', src: 'wan', dest: 'wan', target: 'ACCEPT' }),
    section('rule', 'web', { name: 'Web', src: 'wan', dest: 'lan', target: 'ACCEPT', proto: 'tcp', dest_port: '443' }),
    section('rule', 'outgoing', { name: 'From router', dest: 'wan', target: 'DROP' }),
    section('rule', 'input', { name: 'From home', src: 'lan', target: 'ACCEPT' }),
    section('redirect', 'site', {
      name: 'Home server',
      src: 'wan',
      dest: 'lan',
      src_dport: '443',
      dest_ip: '192.168.1.100',
      target: 'DNAT',
    }),
  ]);
  onTestFinished(router.restore);
  const screen = await draw();
  const search = screen.getByRole('searchbox', { name: 'Search rules' });
  const rules = screen.getByRole('region', { name: 'Traffic rules' });
  await expect.element(screen.getByText(/Open through 1 port forward.*Web/)).toBeVisible();
  expect(screen.getByRole('link', { name: 'Port forwards' }).element().getAttribute('href')).toMatch(/#\/port-forwards$/);
  await search.fill('allow-ping');
  await expect.element(rules.getByText('Allow-Ping', { exact: true })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Reorder' })).toBeDisabled();
  await search.fill('no-results');
  await expect.element(screen.getByText('No matching rules')).toBeVisible();
  await screen.getByRole('tab', { name: 'Zones' }).click();
  await screen.getByRole('button', { name: 'Review rules · This router' }).click();
  await expect.element(search).toHaveValue('');
  await expect.element(rules.getByText('Allow-Ping', { exact: true })).toBeVisible();
  await expect.element(rules.getByText('Clock', { exact: true })).toBeVisible();
  expect(rules.getByRole('listitem').elements()).toHaveLength(2);
  await screen.getByRole('button', { name: 'Review rules · Your devices' }).click();
  await expect.element(rules.getByText('Forwarded', { exact: true })).toBeVisible();
  const web = rules.getByText('Web', { exact: true });
  await expect.element(web).toBeVisible();
  expect(web.element().closest('li')?.value).toBe(3);
  expect(rules.getByRole('listitem').elements()).toHaveLength(2);
  await screen.getByRole('button', { name: 'All rules' }).click();
  await expect.element(rules.getByText('Relay', { exact: true })).toBeVisible();
  await expect.element(screen.getByRole('switch', { name: 'Show OpenWrt’s rules' })).not.toBeChecked();
  expect(router.sent.filter((c) => ['uci.set', 'uci.order', 'uci.apply'].includes(c.method))).toHaveLength(0);
});

test('search by zone, label, schedule or tunnel retains chain positions and the original UCI paths', async ({
  onTestFinished,
}) => {
  const router = firewallRouter(
    [
      section('zone', 'net1', { name: 'net1', network: ['net1'] }),
      section('zone', 'wg_out', { name: 'wg_out', network: ['wg_out'] }),
      section('rule', 'vpn_only', {
        name: 'Use tunnel',
        src: 'net1',
        dest: 'wg_out',
        target: 'ACCEPT',
        proto: 'tcp',
        dest_port: '8443',
      }),
      section('rule', 'office', {
        name: 'School hours',
        src: 'net1',
        dest: 'wan',
        target: 'REJECT',
        proto: 'all',
        start_time: '08:30:00',
        stop_time: '16:00:59',
        weekdays: '!Sat Sun',
      }),
    ],
    [section('vlan_network', 'net1', { label: 'Studio' }), section('vpn_tunnel', 'wg_out', { label: 'Oslo' })],
  );
  onTestFinished(router.restore);
  const screen = await draw();
  const search = screen.getByRole('searchbox', { name: 'Search rules' });
  const rules = screen.getByRole('region', { name: 'Traffic rules' });
  for (const term of ['net1 wg_out', 'studio oslo', '8443 tcp']) {
    await search.fill(term);
    await expect.element(rules.getByText('Use tunnel', { exact: true })).toBeVisible();
    expect(rules.getByRole('listitem').elements()).toHaveLength(1);
  }
  await expect.element(rules.getByText('Studio (net1)')).toBeVisible();
  await expect.element(rules.getByText(/VPN: Oslo \(wg_out\)/)).toBeVisible();
  await search.fill('studio 16:00');
  const name = rules.getByText('School hours', { exact: true });
  await expect.element(name).toBeVisible();
  await expect.element(rules.getByText(/08:30–16:00:59, Mon–Fri/)).toBeVisible();
  expect(name.element().closest('li')?.value).toBe(2);
  await expect.element(screen.getByRole('button', { name: 'Reorder' })).toBeDisabled();
  const dialog = screen.getByRole('dialog');
  await rules.getByRole('button', { name: /Add rule .*Studio/ }).click();
  await expect.element(dialog.getByRole('combobox', { name: 'From', exact: true })).toHaveTextContent('Studio net1');
  await expect.element(dialog.getByRole('combobox', { name: 'To', exact: true })).toHaveTextContent('Internet wan');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await name.click();
  await dialog.getByRole('tab', { name: 'Schedule' }).click();
  const days = dialog.getByRole('group', { name: 'Days' });
  await expect.element(days.getByRole('button', { name: 'Mon' })).toHaveAttribute('aria-pressed', 'true');
  await expect.element(days.getByRole('button', { name: 'Sat' })).toHaveAttribute('aria-pressed', 'false');
  await expect.element(days.getByRole('button', { name: 'Sun' })).toHaveAttribute('aria-pressed', 'false');
  await dialog.getByRole('tab', { name: 'Traffic' }).click();
  await dialog.getByRole('textbox', { name: 'Name' }).fill('Office hours');
  await dialog.getByRole('button', { name: 'Save rule' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.filter((c) => c.method === 'uci.set').map((c) => c.params)).toEqual([
    { config: 'firewall', section: 'office', values: { name: 'Office hours' } },
  ]);
  expect(router.sent.some((c) => c.method === 'uci.delete')).toBe(false);
});

test('a LuCI marking rule and NAT controls survive a firewall edit', async ({ onTestFinished }) => {
  const router = firewallRouter([
    section('rule', 'media', {
      name: 'Calls',
      src: 'lan',
      dest: 'wan',
      proto: 'udp',
      dest_port: '5060',
      target: 'DSCP',
      set_dscp: 'EF',
      enabled: '1',
      ipset: 'phones',
    }),
    section('nat', 'outbound', { name: 'Office internet', src: 'wan', src_ip: '192.168.8.0/24', target: 'MASQUERADE' }),
  ]);
  onTestFinished(router.restore);
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit Calls' }).click();
  const dialog = screen.getByRole('dialog');
  await dialog.getByRole('textbox', { name: 'Name' }).fill('Voice calls');
  await dialog.getByRole('tab', { name: 'Action' }).click();
  await expect.element(dialog.getByRole('tab', { name: 'Action' })).toHaveAccessibleDescription('DSCP');
  await expect.element(dialog.getByRole('tabpanel', { name: 'Action' }).getByText('DSCP', { exact: true })).toBeVisible();
  expect(dialog.getByRole('radio', { name: 'drop' }).elements()).toHaveLength(0);
  await dialog.getByRole('button', { name: 'Save rule' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.filter((c) => c.method === 'uci.set').map((c) => c.params)).toEqual([
    { config: 'firewall', section: 'media', values: { name: 'Voice calls' } },
  ]);
  expect(router.sent.some((c) => c.method === 'uci.delete')).toBe(false);
  await screen.getByRole('tab', { name: 'Zones' }).click();
  await screen.getByRole('button', { name: 'Edit Office internet' }).click();
  await expect.element(dialog.getByRole('heading', { name: 'Office internet' })).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(router.sent.filter((c) => c.method === 'uci.confirm')).toHaveLength(1);
});

test('Zones keeps zone editing, deletion confirmation, defaults and NAT available on a phone', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  await page.viewport(375, 820);
  onTestFinished(() => page.viewport(1400, 1000));
  const screen = await draw();
  await screen.getByRole('tab', { name: 'Zones' }).click();
  const zones = screen.getByRole('list', { name: 'Zones' });
  await expect.element(zones.getByText('Home network')).toBeVisible();
  const list = zones.element();
  expect(list.scrollWidth).toBeLessThanOrEqual(list.clientWidth);
  await zones.getByRole('button', { name: 'Edit zone wan' }).click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByRole('heading', { name: 'Zone wan' })).toBeVisible();
  await dialog.getByRole('radiogroup', { name: 'Input' }).getByRole('radio', { name: 'drop' }).click();
  await dialog.getByRole('button', { name: 'Save zone' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.filter((c) => c.method === 'uci.set').map((c) => c.params)).toEqual([
    { config: 'firewall', section: 'internet', values: { input: 'DROP' } },
  ]);
  await zones.getByRole('button', { name: 'Delete zone lan' }).click();
  await expect.element(dialog.getByRole('heading', { name: 'Delete zone lan?' })).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(router.sent.some((c) => c.method === 'uci.delete')).toBe(false);
  await zones.getByRole('button', { name: 'Edit the defaults' }).click();
  await expect.element(dialog.getByRole('switch', { name: /Software flow offloading/ })).toBeEnabled();
  await expect.element(dialog.getByRole('switch', { name: /Hardware flow offloading/ })).toBeDisabled();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('button', { name: 'Add NAT rule' }).click();
  await expect.element(dialog.getByRole('heading', { name: 'New NAT rule' })).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(screen.getByRole('button', { name: 'Add zone' })).toBeVisible();
});

test('rule controls never open the wrong sheet or write another rule', async ({ onTestFinished }) => {
  const router = firewallRouter();
  onTestFinished(router.restore);
  const screen = await draw();
  const dialog = screen.getByRole('dialog');
  await screen.getByRole('switch', { name: 'Laptop on' }).click();
  await expect.poll(() => router.sent.some((c) => c.method === 'uci.confirm')).toBe(true);
  await expect.element(dialog).not.toBeInTheDocument();
  expect(router.sent.find((c) => c.method === 'uci.set')?.params).toEqual({
    config: 'firewall',
    section: 'allow',
    values: { enabled: '0' },
  });
  await screen.getByRole('button', { name: /Add rule .*Home network/ }).click();
  await expect.element(dialog.getByRole('combobox', { name: 'From', exact: true })).toHaveTextContent('Home network lan');
  await expect.element(dialog.getByRole('combobox', { name: 'To', exact: true })).toHaveTextContent('Internet wan');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('button', { name: 'Edit Laptop' }).click();
  await dialog.getByRole('button', { name: 'Delete' }).click();
  await expect.element(dialog.getByRole('heading', { name: 'Delete Laptop?' })).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(router.sent.filter((c) => ['uci.add', 'uci.delete', 'uci.order'].includes(c.method))).toHaveLength(0);
});

/** `sections` named as UCI names unnamed ones: after their place and their contents, so a delete renames all those below it. */
function unnamed(sections: readonly Section[]): Section[] {
  return sections.map((s, i) => {
    let hash = 0;
    for (const c of JSON.stringify(Object.entries(s).filter(([k]) => k !== '.name')))
      hash = (hash * 33 + c.charCodeAt(0)) % 65536;
    const name = `cfg${(i + 1).toString(16).padStart(2, '0')}${hash.toString(16).padStart(4, '0')}`;
    return Object.assign({}, s, { '.name': name });
  });
}

test.for([
  {
    sheet: 'rule',
    edit: 'Edit TV off the internet',
    save: 'Save rule',
    kept: '02:00:00:00:00:77',
  },
  { sheet: 'zone', edit: 'Edit zone office', save: 'Save zone', kept: undefined },
  { sheet: 'NAT rule', edit: 'Edit Office internet', save: 'Save NAT rule', kept: undefined },
])(
  'a $sheet opened before a slow refresh renamed it is never saved as a new one, and keeps what was typed',
  { timeout: 20_000 },
  async ({ sheet, edit, save, kept }, { onTestFinished }) => {
    const router = firewallRouter();
    const { configs } = router;
    configs.firewall = unnamed([
      section('rule', '', { name: 'Old rule', src: 'lan', dest: 'wan', proto: 'udp', target: 'DROP' }),
      ...configs.firewall,
      section('zone', '', { name: 'office', network: ['office'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
      section('rule', '', {
        name: 'TV off the internet',
        src: 'lan',
        dest: 'wan',
        proto: 'all',
        src_mac: ['02:00:00:00:00:77'],
        target: 'REJECT',
      }),
      section('nat', '', { name: 'Office internet', src: 'wan', src_ip: '192.168.8.0/24', target: 'MASQUERADE' }),
    ]);
    // the reads after the save take longer than it waits for them
    const hold = Promise.withResolvers<undefined>();
    const send = globalThis.fetch;
    globalThis.fetch = async (...args) => {
      const saved = router.sent.some((c) => c.method === 'uci.confirm');
      if (saved && typeof args[1]?.body === 'string' && args[1].body.includes('{"config":"firewall"}')) await hold.promise;
      return send(...args);
    };
    onTestFinished(() => {
      hold.resolve(undefined);
      router.restore();
    });
    const screen = await draw();
    const dialog = screen.getByRole('dialog');
    await screen.getByRole('button', { name: 'Edit Old rule' }).click();
    await dialog.getByRole('button', { name: 'Delete' }).click();
    await dialog.getByRole('button', { name: 'Delete' }).click();
    await expect.poll(() => router.sent.some((c) => c.method === 'uci.confirm')).toBe(true);
    configs.firewall = unnamed(configs.firewall.filter((s) => s['name'] !== 'Old rule'));
    // out of patience, the page can be used again, with the names from before
    if (sheet !== 'rule') await screen.getByRole('tab', { name: 'Zones' }).click();
    const open = screen.getByRole('button', { name: edit });
    await expect.element(open, { timeout: 5000 }).toBeEnabled();
    await open.click();
    const name = dialog.getByRole('textbox', { name: 'Name' });
    const drop = dialog.getByRole('radiogroup', { name: 'Input' }).getByRole('radio', { name: 'drop' });
    if (sheet === 'zone') await drop.click();
    else await name.fill('Renamed');
    const button = dialog.getByRole('button', { name: save, exact: true });
    await expect.element(button).toBeEnabled();
    hold.resolve(undefined);
    await expect.poll(() => document.body.textContent.includes('Old rule')).toBe(false);

    await expect.element(button).toBeDisabled();
    await expect
      .element(dialog.getByText('The firewall has changed since you opened this. Close it and open it again.'))
      .toBeVisible();
    if (sheet === 'zone') await expect.element(drop).toBeChecked();
    else await expect.element(name).toHaveValue('Renamed');
    if (kept !== undefined) await expect.element(dialog.getByText(kept, { exact: true }).first()).toBeVisible();
    expect(router.sent.filter((c) => c.method === 'uci.add')).toHaveLength(0);
    // opened again, it's saved to the section it is now
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await open.click();
    if (sheet === 'zone') await drop.click();
    else await name.fill('Renamed');
    await button.click();
    await expect.element(dialog).not.toBeInTheDocument();
    const wanted = sheet === 'rule' ? 'TV off the internet' : sheet === 'zone' ? 'office' : 'Office internet';
    expect(router.sent.filter((c) => c.method === 'uci.set').map((c) => c.params)).toEqual([
      {
        config: 'firewall',
        section: configs.firewall.find((s) => s['name'] === wanted)?.['.name'],
        values: sheet === 'zone' ? { input: 'DROP' } : { name: 'Renamed' },
      },
    ]);
    expect(router.sent.filter((c) => c.method === 'uci.add')).toHaveLength(0);
  },
);
