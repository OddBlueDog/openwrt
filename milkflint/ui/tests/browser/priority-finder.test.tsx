import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { StrictMode } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { Conn, Connections } from '@/features/lan/connections-api';
import * as connections from '@/features/lan/connections-api';
import * as api from '@/features/priorities/api';
import { priorityData } from '@/features/priorities/model';
import { PrioritiesPage } from '@/features/priorities/page';
import { priorityQueries } from '@/features/priorities/queries';
import { newRule, type PriorityRule } from '@/features/priorities/priority-presets';
import type { NetIf } from '@/features/sqm/model';
import * as uci from '@/lib/api/uci';
import { applied, section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/features/priorities/api', { spy: true });
vi.mock('@/features/lan/connections-api', { spy: true });
vi.mock('@/lib/api/uci', { spy: true });

const addr = '192.168.1.50';
const mac = '02:00:00:00:00:50';
const udp: Conn = {
  owner: addr,
  l3: 'ipv4',
  l4: 'udp',
  remote: '203.0.113.8',
  rport: 19132,
  lport: 45544,
  inbound: false,
  offloaded: false,
  state: null,
  in_bytes: 4,
  out_bytes: 5,
};
const tcp = { ...udp, l4: 'tcp', rport: 443, offloaded: true };

function sample(rows = [udp, tcp]): Connections {
  return {
    rows,
    devices: [{ addr, n: rows.length, in: 8, out: 10, bytes: 18 }],
    cost_ms: 0,
    partial: false,
    cut: 0,
    total: rows.length,
    count: rows.length,
    max: 16384,
    offloaded: 0,
    proto: { udp: 1, tcp: 1, other: 0 },
    family: { ipv4: rows.length, ipv6: 0 },
  };
}

afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
  vi.resetAllMocks();
  document.documentElement.removeAttribute('data-theme');
  document.documentElement.removeAttribute('data-darkmode');
  await page.viewport(1400, 1000);
});

async function draw(
  custom = false,
  opts?: {
    enabled?: boolean;
    aps?: api.PriorityAp[];
    delayHints?: Promise<void>;
    rules?: PriorityRule[];
    firewall?: uci.Section[];
    defaults?: uci.Section;
    interfaces?: NetIf[];
    network?: uci.Section[];
  },
) {
  const scans = vi.mocked(connections.getConnections).mockResolvedValue(sample());
  const maps = vi.mocked(api.getPriorityMaps).mockResolvedValue(
    opts?.aps ?? [
      { ssid: 'Home', band: '5g', radio: 'radio1', iface: 'home', networks: ['lan'], editable: true, map: '' },
      {
        ssid: 'Home',
        band: '2g',
        radio: 'radio0',
        iface: 'guest',
        networks: ['guest'],
        editable: false,
        map: '32,6,0,7,8,15,16,23,24,31,32,39,40,47,48,55,56,63',
      },
    ],
  );
  const poll = vi
    .mocked(api.getPriorities)
    .mockResolvedValue({ classifier_state: 'active', generation: '1', total: 0, more: 0, devices: [], hits: { rule_0: 0 } });
  let configs: Record<string, uci.Section[]> = {
    sqm: [
      section('queue', 'wan', {
        enabled: opts?.enabled === false ? '0' : '1',
        interface: 'eth1',
        download: '800000',
        upload: '60000',
        qdisc: 'cake',
        script: 'layer_cake.qos',
        iqdisc_opts: 'diffserv4 wash',
        eqdisc_opts: 'diffserv4',
        squash_ingress: '0',
      }),
    ],
    milkflint: [
      section('cake', 'cake', { dscp_restore: '1' }),
      section('priorities', 'priorities', {
        enabled: '1',
        automatic: '1',
        custom: custom ? '1' : '0',
        queue: 'wan',
        interface: 'eth1',
        ...(opts?.rules ? { rules: JSON.stringify(opts.rules) } : {}),
      }),
    ],
    firewall: [opts?.defaults ?? section('defaults', 'cfg01'), ...(opts?.firewall ?? [])],
  };
  vi.mocked(api.loadPriorities).mockImplementation(() =>
    Promise.resolve(
      priorityData({
        sqm: configs['sqm'],
        firewall: configs['firewall'] ?? [],
        milkflint: configs['milkflint'],
        wanDevice: 'eth1',
        wanProto: 'dhcp',
        devices: ['eth1'],
        ...(opts?.interfaces ? { network: { config: opts.network ?? [], interfaces: opts.interfaces } } : {}),
      }),
    ),
  );
  const save = vi.mocked(uci.applyChanges).mockImplementation((changes) => {
    configs = applied(configs, changes);
    return Promise.resolve({ nothingChanged: false });
  });
  const replies: Record<string, unknown> = {
    get: { values: {} },
    getHostHints: { [mac]: { name: 'Console', ipaddrs: [addr] } },
    neighbors: { neighbors: [] },
    pipeline: {
      cpu: [],
      rings: [],
      tx: { irq: null, thread: null },
      eth_threads: [],
      wifi: { irqs: [], threads: [] },
      rps: [],
      rss: null,
    },
    sqm_status: { qdiscs_ok: true, qdiscs: [] },
  };
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (_url, init) => {
    const calls = JSON.parse(typeof init?.body === 'string' ? init.body : '[]') as {
      id: number;
      params: [string, string, string];
    }[];
    if (opts?.delayHints && calls.some((c) => c.params[2] === 'getHostHints')) await opts.delayHints;
    return Response.json(calls.map((c) => ({ jsonrpc: '2.0', id: c.id, result: [0, replies[c.params[2]] ?? {}] })));
  });
  const screen = await renderWithProviders(
    <StrictMode>
      <TooltipProvider>
        <PrioritiesPage />
      </TooltipProvider>
    </StrictMode>,
    { path: '/priorities' },
  );
  const find = screen.getByRole('button', { name: 'Find traffic' });
  await expect.element(find).toBeVisible();
  // a change made on the router by someone else
  const change = (changes: uci.Change[]) => {
    configs = applied(configs, changes);
  };
  const setRules = (rules: PriorityRule[]) => {
    change([{ op: 'set', config: 'milkflint', section: 'priorities', values: { rules: JSON.stringify(rules) } }]);
  };
  return { screen, client: screen.client, find, scans, save, poll, maps, setRules, change };
}

test('mapping previews include both bands and Ethernet and do not turn on rules or start scans', async () => {
  const { screen, maps, scans, find } = await draw();
  const table = screen.getByRole('table', { name: 'Priority by queue' });
  const gaming = table.getByRole('row', { name: /Gaming/ });
  await expect.element(gaming.getByText('Varies')).toBeVisible();
  await table.getByRole('button', { name: 'Voice', exact: true }).click();
  await expect.element(screen.getByText(/Voice shares the top internet class/)).toBeVisible();
  const choice = screen.getByRole('combobox', { name: 'Delivery to device' });
  await choice.click();
  await page.getByRole('option', { name: 'Ethernet' }).click();
  await expect.element(gaming.getByText('No Wi-Fi queue')).toBeVisible();
  await screen.getByRole('button', { name: 'View Voice & games activity' }).click();
  // There are no live queues in this fixture, so focus stays on the selected view.
  await expect.element(screen.getByRole('tab', { name: 'Priority activity' })).toHaveFocus();
  await expect.element(screen.getByText('Class history needs a live Diffserv4 reading.')).toBeVisible();
  expect(table.query()).toBeNull();
  await screen.getByRole('tab', { name: 'Priority map' }).click();
  await expect.element(choice).toHaveTextContent('Ethernet');
  for (const [width, theme, dark] of [
    [320, 'honey-milk', 'false'],
    [375, 'plain-milk', 'true'],
    [768, 'moss', 'true'],
    [1024, 'minimamilk', 'false'],
    [1440, 'honey-milk', 'true'],
  ] as const) {
    document.documentElement.dataset['theme'] = theme;
    document.documentElement.dataset['darkmode'] = dark;
    await page.viewport(width, 840);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    expect(table.element().scrollWidth).toBeLessThanOrEqual(table.element().clientWidth + 1);
    expect(find.element().getBoundingClientRect().height).toBeGreaterThan(0);
  }
  expect(maps).toHaveBeenCalledTimes(1);
  expect(scans).not.toHaveBeenCalled();
  expect(screen.getByRole('region', { name: 'Unsaved changes' }).elements()).toHaveLength(0);
});

test('the priority map, activity and guide share the preview without changing the draft', async () => {
  const { screen, scans, save } = await draw(true, {
    rules: [{ ...newRule(mac), name: 'Gaming PC', priority: 'gaming', protocol: 'udp', ports: '19132' }],
  });
  const map = screen.getByRole('tab', { name: 'Priority map' });
  const table = screen.getByRole('table', { name: 'Priority by queue' });
  const controls = screen.getByRole('region', { name: 'What to mark' });
  const search = screen.getByRole('searchbox', { name: 'Search rules' });
  await expect.element(controls.getByRole('button', { name: 'Find traffic' })).toBeVisible();
  expect(controls.element().getBoundingClientRect().bottom).toBeLessThan(table.element().getBoundingClientRect().top);
  await search.fill('19132');
  await screen.getByRole('button', { name: 'Priority details' }).click();
  await expect.element(map).toHaveFocus();
  await userEvent.keyboard('{ArrowRight}');
  await expect.element(screen.getByRole('tab', { name: 'Priority activity' })).toHaveFocus();
  await userEvent.keyboard('{ArrowRight}');
  await expect.element(screen.getByRole('tab', { name: 'Match activity' })).toHaveFocus();
  await expect.element(screen.getByRole('combobox', { name: 'Filter matches' })).toBeVisible();
  expect(table.query()).toBeNull();
  await userEvent.keyboard('{Home}');
  await expect.element(map).toHaveFocus();
  await expect.element(table).toBeVisible();
  await expect.element(search).toHaveValue('19132');
  const guide = screen.getByRole('button', { name: 'DSCP guide and lookup' });
  await guide.click();
  const sheet = page.getByRole('dialog', { name: 'How priorities work' });
  const lookup = sheet.getByLabelText('DSCP name or number');
  await lookup.fill('64');
  await expect.element(sheet.getByText(/number from 0 to 63/)).toBeVisible();
  await lookup.fill('EF');
  await expect.element(sheet.getByText(/EF \(46\).*Voice & games/)).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await expect.element(guide).toHaveFocus();
  await table.getByRole('button', { name: 'Gaming' }).click();
  await screen.getByRole('button', { name: 'Show Gaming rules' }).click();
  await expect.element(search).toHaveFocus();
  await expect.element(search).toHaveValue('');
  await expect.element(screen.getByRole('combobox', { name: 'Filter rules by priority' })).toHaveTextContent('Gaming');
  expect(scans).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
  expect(screen.getByRole('region', { name: 'Unsaved changes' }).elements()).toHaveLength(0);
});

test('one scan, fixed UDP review, draft and undo have no router writes', async () => {
  await page.viewport(320, 800);
  const { screen, find, scans, save } = await draw();
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('searchbox', { name: 'Search devices' }).fill('Console');
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: /Create rule for Console.*TCP/ }).click();
  const review = page.getByRole('dialog', { name: 'Create rule' });
  await expect.element(review.getByRole('radio', { name: 'Gaming' })).toBeDisabled();
  await expect.element(review.getByText(/Shared port/)).toBeVisible();
  await review.getByRole('button', { name: 'Back' }).click();
  await dialog.getByRole('button', { name: /Create rule for Console.*UDP/ }).click();
  const add = review.getByRole('button', { name: 'Turn on custom rules and add' });
  await expect.element(add).toBeDisabled();
  await review.getByRole('radio', { name: 'Gaming' }).click();
  await expect.element(review.getByText(/203.0.113.8\/32/)).toBeVisible();
  await expect.element(review.getByText(/Possible scope · 1 of 2/)).toBeVisible();
  await review.getByText('Adjust match').click();
  await review.getByRole('button', { name: 'Review Minecraft Bedrock instead' }).click();
  await expect.element(review.getByText(/19132.*IPv4.*19133.*IPv6/)).toBeVisible();
  await review.getByRole('button', { name: 'Return to this connection' }).click();
  await expect.element(review.getByRole('radio', { name: 'Gaming' })).toHaveAttribute('aria-checked', 'true');
  expect(review.element().scrollWidth).toBeLessThanOrEqual(review.element().clientWidth);
  await add.click();
  await expect.element(screen.getByLabelText('Rule name')).toHaveFocus();
  await expect.element(screen.getByLabelText('Destination subnet')).toHaveValue('203.0.113.8/32');
  await expect.element(screen.getByLabelText('Source port or range')).toHaveValue('');
  await expect.element(screen.getByRole('switch', { name: 'Automatic traffic priorities' })).toBeChecked();
  await screen.getByRole('button', { name: 'Undo addition' }).click();
  expect(screen.getByRole('region', { name: 'Unsaved changes' }).elements()).toHaveLength(0);
  expect(scans).toHaveBeenCalledTimes(1);
  expect(scans).toHaveBeenCalledWith({ rows: 100 });
  expect(save).not.toHaveBeenCalled();
});

// On its own: a scan is due again 5 s after the last, and the long test above
// takes longer than that on a busy computer.
test('a rapid reopen scans no second time', async () => {
  const { find, scans } = await draw();
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByRole('button', { name: /View connections for Console/ })).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await expect.element(find).toHaveFocus();
  await find.click();
  await expect.element(dialog.getByRole('button', { name: 'Refresh' })).toBeDisabled();
  await userEvent.keyboard('{Escape}');
  await expect.element(find).toHaveFocus();
  expect(scans).toHaveBeenCalledTimes(1);
});

test('a rule survives a failed save, and goes in without touching the queue', async () => {
  const { screen, find, save, scans } = await draw();
  await find.click();
  await page.getByRole('button', { name: /View connections for Console/ }).click();
  await page.getByRole('button', { name: /Create rule for Console.*UDP/ }).click();
  await page.getByRole('radio', { name: 'Gaming' }).click();
  await page.getByRole('button', { name: 'Turn on custom rules and add' }).click();
  await screen.getByRole('button', { name: 'Review changes' }).click();
  await expect.element(page.getByText(/Off → On/)).toBeVisible();
  await page.getByRole('button', { name: 'Back to draft' }).click();
  save.mockRejectedValueOnce(new Error('Demo failure'));
  const apply = screen.getByRole('button', { name: 'Save & apply' });
  await apply.click();
  await screen.getByRole('button', { name: 'Dismiss' }).click();
  await expect.element(apply).toBeEnabled();
  await expect.element(screen.getByLabelText('Rule name')).toHaveValue('Console');
  await apply.click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledTimes(2);
  });
  await expect.element(apply).not.toBeInTheDocument();
  expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  const changes = save.mock.calls[1]?.[0] ?? [];
  // set up for sorting already: nothing of the queue's is written again
  expect(changes.some((c) => c.config === 'sqm')).toBe(false);
  expect(
    changes.some((c) => c.config === 'milkflint' && c.op === 'set' && String(c.values['rules']).includes('203.0.113.8/32')),
  ).toBe(true);
  expect(scans).toHaveBeenCalledTimes(1);
});

test('an omitted edit cannot silently disappear when switching off the last policy', async () => {
  const { screen, save } = await draw(true);
  await screen.getByRole('button', { name: 'Add rule', exact: true }).click();
  await screen.getByPlaceholder('IP or MAC address').fill(addr);
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByRole('button', { name: 'Review issues' }).click();
  await page.getByRole('button', { name: 'Discard these edits and pause' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeEnabled();
  expect(save).not.toHaveBeenCalled();
});

test('manual comparison uses one matching read after cooldown and no work while typing', async () => {
  const { find, scans } = await draw();
  scans.mockResolvedValueOnce(sample([tcp])).mockResolvedValueOnce(sample([udp, { ...tcp, out_bytes: 1000 }]));
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: 'Compare after starting the app' }).click();
  const compare = dialog.getByRole('button', { name: 'Compare now' });
  await expect.element(compare).toBeDisabled();
  const search = dialog.getByRole('searchbox', { name: 'Search this sample' });
  await search.fill('TCP');
  await search.fill('');
  expect(scans).toHaveBeenCalledTimes(1);
  await compare.click();
  await expect.element(dialog.getByText('First seen in this snapshot')).toBeVisible();
  await expect.element(dialog.getByText('More data seen')).toBeVisible();
  expect(scans.mock.calls).toEqual([[{ rows: 100 }], [{ rows: 100 }]]);
});

test('reviewing a filtered invalid rule clears the filter and focuses what’s wrong', async () => {
  const { screen, scans } = await draw(true);
  await screen.getByRole('button', { name: 'Add rule', exact: true }).click();
  await screen.getByRole('searchbox', { name: 'Search rules' }).fill('No matching service');
  await screen.getByRole('button', { name: 'Review issues' }).click();
  await page.getByRole('button', { name: 'Review priority rules' }).click();
  await expect.element(screen.getByPlaceholder('IP or MAC address')).toHaveFocus();
  await screen.getByPlaceholder('IP or MAC address').fill(addr);
  await screen.getByRole('button', { name: 'Discard' }).click();
  await expect.element(screen.getByText('No custom rules yet')).toBeVisible();
  expect(scans).not.toHaveBeenCalled();
});

test('a quiet device omitted from the busiest rows gets one explicit owner-scoped read', async () => {
  const { find, scans } = await draw();
  scans.mockResolvedValueOnce({ ...sample([udp]), rows: [], cut: 1, partial: true }).mockResolvedValueOnce(sample([udp]));
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByText(/Table partially read/)).toBeVisible();
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  const more = dialog.getByRole('button', { name: 'Read more for this device' });
  await expect.element(more).toBeDisabled();
  expect(dialog.getByRole('button', { name: 'Compare after starting the app' }).elements()).toHaveLength(0);
  await expect.element(dialog.getByText(/Comparisons need a complete table reading/)).toBeVisible();
  await expect.element(dialog.getByText(/1 tracked connection is outside/)).toBeVisible();
  await more.click();
  await expect.element(dialog.getByRole('button', { name: 'Compare after starting the app' })).toBeVisible();
  const create = dialog.getByRole('button', { name: /Create rule for Console.*UDP/ });
  await create.click();
  await page.getByRole('button', { name: 'Back' }).click();
  await expect.element(create).toHaveFocus();
  expect(scans.mock.calls).toEqual([[{ rows: 100 }], [{ rows: 200, addrs: [addr] }]]);
});

test('a failed snapshot leaves a device preset route with no extra reads or changes on cancel', async () => {
  const { find, scans, save } = await draw();
  scans.mockRejectedValueOnce(new Error('Permission denied'));
  await find.click();
  await expect.element(page.getByText(/Permission denied/)).toBeVisible();
  await page.getByRole('button', { name: /Use preset for Console/ }).click();
  await page.getByRole('button', { name: 'Review Minecraft Bedrock' }).click();
  await expect.element(page.getByText(/19132.*IPv4.*19133.*IPv6/)).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();
  await expect.element(find).toHaveFocus();
  expect(scans).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
});

test('browsing console presets is read-only, preserves search on Back and previews an Xbox client port', async () => {
  const { screen, scans, save } = await draw();
  const open = screen.getByRole('button', { name: 'Application presets' });
  await open.click();
  const menu = page.getByRole('dialog', { name: 'Application presets' });
  await expect.element(menu.getByText('Presets can be inaccurate.')).toBeVisible();
  const search = menu.getByLabelText('Search presets');
  await menu.getByRole('button', { name: /Consoles/ }).click();
  await search.fill('PS5');
  await expect.element(menu.getByText('PlayStation Network')).toBeVisible();
  await menu.getByRole('button', { name: 'Apply', exact: true }).click();
  await expect.element(page.getByText(/Games may use other ports/)).toBeVisible();
  await page.getByRole('button', { name: 'Back' }).click();
  await expect.element(search).toHaveValue('PS5');
  await search.fill('Xbox Live');
  await menu.getByRole('button', { name: 'Apply', exact: true }).click();
  await expect.element(page.getByText(/UDP from 3074 to any port/)).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();
  expect(screen.getByRole('region', { name: 'Unsaved changes' }).elements()).toHaveLength(0);
  await open.click();
  await search.fill('Xbox Live');
  await menu.getByRole('button', { name: 'Apply', exact: true }).click();
  await page.getByRole('checkbox', { name: /Console/ }).click();
  await page.getByRole('button', { name: 'Turn on custom rules and add 1 rule' }).click();
  await expect.element(screen.getByLabelText('Source port or range')).toHaveValue('3074');
  await expect.element(screen.getByLabelText('IPv4 destination port')).toHaveValue('');
  expect(scans).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

test('the Switch guide hands one reading to the finder and creates only a reviewed exact-host draft', async () => {
  await page.viewport(320, 790);
  const { screen, scans, save } = await draw();
  await screen.getByRole('button', { name: 'Application presets' }).click();
  const menu = page.getByRole('dialog', { name: 'Application presets' });
  await menu.getByRole('combobox', { name: 'Preset category' }).click();
  await page.getByRole('option', { name: /Consoles/ }).click();
  await menu.getByLabelText('Search presets').fill('mario kart');
  await expect.element(menu.getByText('Nintendo Switch Online')).toBeVisible();
  expect(menu.getByRole('button', { name: 'Apply' }).elements()).toHaveLength(0);
  expect(scans).not.toHaveBeenCalled();
  await menu.getByRole('button', { name: 'Find traffic' }).click();
  const finder = page.getByRole('dialog', { name: 'Find traffic' });
  await finder.getByRole('button', { name: /View connections for Console/ }).click();
  await finder.getByRole('button', { name: /Create rule.*UDP/ }).click();
  await expect.element(page.getByLabelText('Rule name')).toHaveValue('Nintendo Switch Online');
  await page.getByRole('radio', { name: 'Gaming' }).click();
  await page.getByRole('button', { name: 'Turn on custom rules and add' }).click();
  await expect.element(screen.getByLabelText('Destination subnet')).toHaveValue('203.0.113.8/32');
  expect(scans).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
});

test('a device preset guide reuses the same device and snapshot, including from the device list', async () => {
  const { find, scans } = await draw();
  await find.click();
  await page.getByRole('button', { name: /Use preset for Console/ }).click();
  await page.getByLabelText('Search application presets').fill('fortnite');
  await page.getByRole('button', { name: 'Find traffic for Fortnite' }).click();
  await expect.element(page.getByRole('button', { name: /Create rule for Console.*UDP/ })).toBeVisible();
  await expect.element(page.getByText(/Epic launcher/)).toBeVisible();
  await page.getByRole('button', { name: 'Use preset', exact: true }).click();
  await page.getByLabelText('Search application presets').fill('valorant');
  await page.getByRole('button', { name: 'Review VALORANT' }).click();
  await expect.element(page.getByText('Presets can be inaccurate.')).toBeVisible();
  await expect.element(page.getByText(/8180-8181/)).toBeVisible();
  expect(scans).toHaveBeenCalledTimes(1);
});

test('a shared Steam range explains when it covers a later community server preset', async () => {
  const { screen, scans, save } = await draw(true);
  const select = async (term: string) => {
    await screen.getByRole('button', { name: 'Application presets' }).click();
    const menu = page.getByRole('dialog', { name: 'Application presets' });
    await menu.getByLabelText('Search presets').fill(term);
    await menu.getByRole('button', { name: 'Apply', exact: true }).click();
    const apply = page.getByRole('dialog', { name: 'Apply preset' });
    await expect.element(apply.getByText('CS4 (32)')).toBeVisible();
    await apply.getByRole('checkbox', { name: /Console/ }).click();
  };
  await select('Steam game traffic');
  await page.getByRole('button', { name: 'Add 1 rule' }).click();
  await select('Counter-Strike 2');
  await expect.element(page.getByText(/already covers.*#1/)).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();
  expect(scans).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

test('reviewing invalid destination subnet and port rules focuses the exact failing input', async () => {
  const { screen } = await draw(true);
  await screen.getByRole('button', { name: 'Add rule', exact: true }).click();
  await screen.getByPlaceholder('IP or MAC address').fill(addr);
  const subnet = screen.getByLabelText('Destination subnet');
  await subnet.fill('not-a-subnet');
  await screen.getByRole('button', { name: 'Review issues' }).click();
  await page.getByRole('button', { name: 'Review priority rules' }).click();
  await expect.element(subnet).toHaveFocus();

  await subnet.fill('');
  const ports = screen.getByLabelText('Destination port or range');
  await ports.fill('99999');
  await screen.getByRole('button', { name: 'Review issues' }).click();
  await page.getByRole('button', { name: 'Review priority rules' }).click();
  await expect.element(ports).toHaveFocus();
});

test('slow device resolution still binds MAC identities before freezing the first snapshot for comparison', async () => {
  let releaseHints!: () => void;
  const delayHints = new Promise<void>((resolve) => {
    releaseHints = resolve;
  });
  const { find, scans } = await draw(false, { delayHints });
  scans.mockResolvedValueOnce(sample([tcp])).mockResolvedValueOnce(sample([udp, { ...tcp, out_bytes: 1000 }]));
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await vi.waitFor(() => {
    expect(scans).toHaveBeenCalledTimes(1);
  });
  releaseHints();
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: 'Compare after starting the app' }).click();
  await dialog.getByRole('button', { name: 'Compare now' }).click();
  await expect.element(dialog.getByText('First seen in this snapshot')).toBeVisible();
  await expect.element(dialog.getByText('More data seen')).toBeVisible();
});

test('with Smart Queue off a rule is found, added and saved just the same, and no queue is turned on', async () => {
  const { screen, find, save } = await draw(false, { enabled: false });
  await expect.element(screen.getByText('What marks do while Smart Queue is off')).toBeVisible();
  await expect.element(screen.getByText(/On a busy internet line, marked traffic still waits its turn/)).toBeVisible();
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: /Create rule for Console.*UDP/ }).click();
  const review = page.getByRole('dialog', { name: 'Create rule' });
  await review.getByRole('radio', { name: 'Gaming' }).click();
  await review.getByRole('button', { name: 'Turn on custom rules and add' }).click();
  await expect.element(screen.getByLabelText('Destination subnet')).toHaveValue('203.0.113.8/32');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledTimes(1);
  });
  const changes = save.mock.calls[0]?.[0] ?? [];
  expect(changes.some((c) => c.op === 'set' && String(c.values['rules']).includes('203.0.113.8/32'))).toBe(true);
  expect(changes.some((c) => c.config === 'sqm' && c.op === 'set' && 'enabled' in c.values)).toBe(false);
});

test('without Smart Queue the page says whether downloads get their marks back, as the router reports it', async () => {
  for (const restored of ['router', 'nowhere', 'retrying'] as const) {
    const { screen, poll, client } = await draw(true, { enabled: false });
    poll.mockResolvedValue({
      classifier_state: 'active',
      generation: '1',
      queue: 'off',
      restored,
      warning: 'Read from the router.',
      total: 0,
      more: 0,
      devices: [],
      hits: {},
    });
    await client.invalidateQueries();
    // Shown from the same reading, so what's checked next isn't what the page says before it has one.
    await expect.element(screen.getByText(/Read from the router/)).toBeVisible();
    const back = screen.getByText(/Downloads get their connection’s mark back on the way to your devices, so Wi-Fi/);
    const kept = screen.getByText(/Downloads keep the mark they arrive with. This router’s kernel can’t put/);
    const later = screen.getByText(/Downloads keep the mark they arrive with for now\. .* is trying again/);
    expect([back, kept, later].map((e) => e.query() !== null)).toEqual(
      ['router', 'nowhere', 'retrying'].map((r) => r === restored),
    );
    await cleanup();
  }
});

test('hardware offloading is turned off only when asked, and is said to skip the rules until then', async () => {
  const defaults = section('defaults', 'cfg01', { flow_offloading: '1', flow_offloading_hw: '1' });
  for (const asked of [false, true]) {
    const { screen, save } = await draw(true, { enabled: false, defaults });
    await expect.element(screen.getByText('Hardware flow offloading skips these rules')).toBeVisible();
    expect(screen.getByText('What marks do while Smart Queue is off').query()).toBeNull();
    if (asked) await screen.getByRole('button', { name: 'Turn hardware offloading off when I save' }).click();
    else await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
    await screen.getByRole('button', { name: 'Save & apply' }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledTimes(1);
    });
    const firewall = (save.mock.calls[0]?.[0] ?? []).filter((c) => c.config === 'firewall');
    expect(firewall).toEqual(
      asked ? [{ op: 'set', config: 'firewall', section: 'cfg01', values: { flow_offloading_hw: '0' } }] : [],
    );
    await cleanup();
    vi.clearAllMocks();
  }
});

test('covered rules require Place before it and overriding marks requires confirmation before adding', async () => {
  const broad: PriorityRule = { ...newRule(mac), name: 'All console' };
  const { screen, find } = await draw(true, { rules: [broad] });
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: /Create rule for Console.*UDP/ }).click();
  const review = page.getByRole('dialog', { name: 'Create rule' });
  await review.getByRole('radio', { name: 'Gaming' }).click();
  await expect.element(review.getByText(/Covered by · draft rule #1/)).toBeVisible();
  const add = review.getByRole('button', { name: 'Add to draft' });
  await expect.element(add).toBeDisabled();
  await review.getByRole('checkbox', { name: /Place before it/ }).click();
  await expect.element(add).toBeEnabled();
  await review.getByText('Adjust match').click();
  await review.getByRole('combobox', { name: 'Existing DSCP' }).click();
  await page.getByRole('option', { name: 'Any marking' }).click();
  await expect.element(add).toBeDisabled();
  // Changing the match resets precedence confirmation too; re-confirm both, then rename without losing them.
  await review.getByRole('checkbox', { name: /Replace existing marks/ }).click();
  await expect.element(add).toBeDisabled();
  await review.getByRole('checkbox', { name: /Place before it/ }).click();
  await expect.element(add).toBeEnabled();
  await review.getByLabelText('Rule name').fill('Console game');
  await expect.element(add).toBeEnabled();
  await add.click();
  await expect.element(screen.getByText('Added rule #1 to the draft.')).toBeVisible();
});

test('external rule edits surface a conflict, block saving and let the user keep or replace their list', async () => {
  const initial: PriorityRule = { ...newRule(mac), name: 'Original' };
  const external: PriorityRule = { ...newRule(mac), name: 'Edited in LuCI' };
  const { screen, setRules, save } = await draw(true, { rules: [initial] });
  await screen.getByRole('button', { name: /Rule 1 · Original/ }).click();
  await screen.getByLabelText('Rule name').fill('My draft');
  setRules([external]);
  await screen.client.invalidateQueries({ queryKey: priorityQueries.settings().queryKey });
  await expect.element(screen.getByText('Priority rules changed elsewhere')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByRole('button', { name: 'Keep my rule list' }).click();
  await expect.element(screen.getByText('Priority rules changed elsewhere')).not.toBeInTheDocument();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeEnabled();
  expect(save).not.toHaveBeenCalled();
});

test('zero enabled Wi-Fi networks show the default map notice and a 64-rule open editor survives live ticks', async () => {
  const rules: PriorityRule[] = Array.from({ length: 64 }, (_, i) => ({
    ...newRule('192.168.1.' + String(10 + i)),
    name: 'Rule ' + String(i + 1),
  }));
  const { screen, poll } = await draw(true, { aps: [], rules });
  await expect.element(screen.getByText('No enabled networks')).toBeVisible();
  await expect.element(screen.getByText('Default map shown')).toBeVisible();
  expect(screen.getByText('Same map').elements()).toHaveLength(0);

  await screen.getByRole('button', { name: /Rule 1 · Rule 1/ }).click();
  const name = screen.getByLabelText('Rule name');
  await name.click();
  await name.fill('Still editing');
  poll.mockResolvedValueOnce({
    classifier_state: 'active',
    generation: '1',
    total: 0,
    more: 0,
    devices: [],
    hits: { rule_0: 5 },
  });
  await screen.client.invalidateQueries({ queryKey: priorityQueries.status().queryKey });
  await expect.element(name).toHaveFocus();
  await expect.element(name).toHaveValue('Still editing');
});

test.each(['Send through a VPN', 'Tailscale'])(
  '%s exclusions show the policy that skips the device and count no matches',
  async (policy) => {
    const exit = policy === 'Tailscale';
    const { find } = await draw(false, {
      firewall: [
        section('zone', 'home', { name: 'lan', network: ['lan'] }),
        ...(exit
          ? []
          : [section('rule', 'wg_out_mark_lan', { target: 'MARK', src: 'lan', dest: '*', src_mac: [mac.toUpperCase()] })]),
      ],
      network: exit ? [section('rule', 'tailscale_exit_lan', { in: 'lan', lookup: '52' })] : [],
      interfaces: [
        { interface: 'lan', proto: 'static', l3_device: 'br-lan', 'ipv4-address': [{ address: '192.168.1.1', mask: 24 }] },
      ],
    });
    await find.click();
    const dialog = page.getByRole('dialog', { name: 'Find traffic' });
    await dialog.getByRole('button', { name: /View connections for Console/ }).click();
    await dialog.getByRole('button', { name: /Create rule for Console.*UDP/ }).click();
    const review = page.getByRole('dialog', { name: 'Create rule' });
    await review.getByRole('radio', { name: 'Gaming' }).click();
    await expect.element(review.getByText('A routing policy skips this device')).toBeVisible();
    await expect.element(review.getByText(/Possible scope · 0 of 2/)).toBeVisible();
    await expect.element(review.getByRole('link', { name: policy })).toBeVisible();
    // It can still be added: the policy may go, and the rule says what it would do.
    await expect.element(review.getByRole('button', { name: 'Turn on custom rules and add' })).toBeEnabled();
  },
);

test('a gaming preset for a device on a guest network goes in as explicit rules that run there', async () => {
  const { screen, find } = await draw(true, {
    firewall: [
      section('zone', 'home', { name: 'lan', network: ['lan'] }),
      section('zone', 'visitors', { name: 'guest', network: ['guest'] }),
    ],
    interfaces: [
      { interface: 'lan', proto: 'static', l3_device: 'br-lan', 'ipv4-address': [{ address: '192.168.9.1', mask: 24 }] },
      { interface: 'guest', proto: 'static', l3_device: 'br-guest', 'ipv4-address': [{ address: '192.168.1.1', mask: 24 }] },
    ],
  });
  await find.click();
  await page.getByRole('button', { name: /Use preset for Console/ }).click();
  await page.getByLabelText('Search application presets').fill('valorant');
  await page.getByRole('button', { name: 'Review VALORANT' }).click();
  await expect.element(page.getByText(/guest or VLAN network, where gaming presets don’t run/)).toBeVisible();
  await expect.element(page.getByText('Unmarked only').first()).toBeVisible();
  expect(page.getByText('Unmarked on main LAN after trust').elements()).toHaveLength(0);
  await page.getByRole('button', { name: 'Add to draft' }).click();
  // What goes into the draft is an explicit rule for unmarked traffic.
  await expect.element(screen.getByRole('region', { name: 'Unsaved changes' })).toBeVisible();
  expect(screen.getByText('Unmarked · main LAN only').elements()).toHaveLength(0);
});

test('an edit made while this page’s own save is still being read back is not a change made elsewhere', async () => {
  const initial: PriorityRule = { ...newRule(mac), name: 'Original' };
  const { screen, save } = await draw(true, { rules: [initial] });
  await screen.getByRole('button', { name: /Rule 1 · Original/ }).click();
  const name = screen.getByLabelText('Rule name');
  await name.fill('First edit');
  // The router is slow to give the saved settings back.
  const read = vi.mocked(api.loadPriorities).getMockImplementation();
  let release = (): void => undefined;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  // (a save reads them first too: that one isn't held)
  let reads = 0;
  vi.mocked(api.loadPriorities).mockImplementation(async () => {
    if (reads++ > 0) await held;
    if (!read) throw new Error('Missing settings fixture');
    return read();
  });
  const button = screen.getByRole('button', { name: 'Save & apply' });
  await button.click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledTimes(1);
  });
  // The save is reported done without them, and the next edit starts.
  await expect.element(button, { timeout: 6000 }).toBeEnabled();
  await name.fill('Second edit');
  release();
  await vi.waitFor(() => {
    expect(vi.mocked(api.loadPriorities).mock.results.length).toBeGreaterThan(1);
  });
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(screen.getByText('Priority rules changed elsewhere').elements()).toHaveLength(0);
  await expect.element(name).toHaveValue('Second edit');
  await expect.element(button).toBeEnabled();
  await button.click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledTimes(2);
  });
});

test('Adjust match is the rule row’s own fields, filled in from the connection, and what they say is what is added', async () => {
  const { screen, find } = await draw(true);
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await dialog.getByRole('button', { name: /Create rule for Console.*TCP/ }).click();
  const review = page.getByRole('dialog', { name: 'Create rule' });
  await review.getByRole('radio', { name: 'Video' }).click();
  await expect.element(review.getByText(/traffic from this device to this server only/)).toBeVisible();
  await review.getByText('Adjust match').click();
  const server = review.getByLabelText('Destination subnet');
  const port = review.getByLabelText('Destination port or range');
  const client = review.getByLabelText('Source port or range');
  await expect.element(server).toHaveValue('203.0.113.8/32');
  await expect.element(port).toHaveValue('443');
  await expect.element(client).toHaveValue('');
  await expect.element(review.getByRole('combobox', { name: 'Protocol' })).toHaveTextContent('TCP');
  expect(review.getByRole('button', { name: 'Reset to this connection' }).elements()).toHaveLength(0);
  // a provider's whole network, a range of ports and the app's fixed client port
  await server.fill('203.0.113.0/24');
  await port.fill('443-445');
  await client.fill('3074');
  await expect.element(review.getByText(/to 203.0.113.0\/24 on port 443-445/)).toBeVisible();
  await expect.element(review.getByText(/from 3074 to 443-445/)).toBeVisible();
  // the row's own checks stop a bad value before it reaches the draft
  const add = review.getByRole('button', { name: 'Add to draft' });
  await port.fill('70000');
  await expect.element(add).toBeDisabled();
  await expect.element(review.getByText(/between 1 and 65535/).first()).toBeVisible();
  await review.getByRole('button', { name: 'Reset to this connection' }).click();
  await expect.element(server).toHaveValue('203.0.113.8/32');
  await expect.element(port).toHaveValue('443');
  // any server, then into the draft as the fields stand
  await server.fill('');
  await client.fill('3074');
  await expect.element(review.getByText(/to any server on port 443/)).toBeVisible();
  await add.click();
  await expect.element(screen.getByLabelText('Rule name')).toHaveFocus();
  await expect.element(screen.getByLabelText('Destination subnet')).toHaveValue('');
  await expect.element(screen.getByLabelText('Source port or range')).toHaveValue('3074');
  await expect.element(screen.getByLabelText('Destination port or range')).toHaveValue('443');
});

test('a rule that has matched nothing says why when the saved settings tell, with the remedy beside it', async () => {
  const waiting: PriorityRule = {
    ...newRule(mac),
    name: 'Xbox game',
    protocol: 'udp',
    ports: '3074',
    priority: 'gaming',
    matchDscp: 46,
  };
  const gone: PriorityRule = {
    ...newRule('02:00:00:00:00:99'),
    name: 'Old laptop',
    protocol: 'tcp',
    ports: '443',
    priority: 'video',
  };
  const fine: PriorityRule = { ...newRule(mac), name: 'Console calls', protocol: 'udp', ports: '3478', priority: 'voice' };
  const { screen, poll } = await draw(true, { rules: [waiting, gone, fine] });
  poll.mockResolvedValue({
    classifier_state: 'active',
    generation: '1',
    total: 0,
    more: 0,
    devices: [],
    hits: { rule_0: 0, rule_1: 0, rule_2: 0 },
  });
  // the forum case: Existing DSCP read as the mark to set
  await expect.element(screen.getByText('This rule waits for traffic the device has marked itself')).toBeVisible();
  await expect.element(screen.getByText(/Existing DSCP is set to EF/)).toBeVisible();
  // a device that is off is said quietly, where the matches are
  // (once two readings have shown that nothing matched)
  await expect
    .element(screen.getByRole('group', { name: /Rule 2/ }).getByText('Device not seen now'), { timeout: 9000 })
    .toBeVisible();
  await expect.element(screen.getByRole('group', { name: /Rule 3/ }).getByText('No matches seen')).toBeVisible();
  expect(screen.getByText('The router doesn’t see this device now').elements()).toHaveLength(0);
  // one press puts it right in the draft
  await screen.getByRole('button', { name: 'Match any marking' }).click();
  expect(screen.getByText('This rule waits for traffic the device has marked itself').elements()).toHaveLength(0);
  await screen.getByRole('button', { name: /Rule 1 · Xbox game/ }).click();
  await expect.element(screen.getByRole('combobox', { name: 'Existing DSCP' })).toHaveTextContent('Any marking');
  await expect.element(screen.getByRole('region', { name: 'Unsaved changes' })).toBeVisible();
});

test('a connection that a saved rule already takes says so, and leads to that rule', async () => {
  const bedrock: PriorityRule = {
    ...newRule(mac),
    name: 'Bedrock',
    protocol: 'udp',
    ports: '19132',
    priority: 'gaming',
    matchDscp: 0,
  };
  const { screen, find } = await draw(true, { rules: [bedrock] });
  await find.click();
  const dialog = page.getByRole('dialog', { name: 'Find traffic' });
  await dialog.getByRole('button', { name: /View connections for Console/ }).click();
  await expect.element(dialog.getByText(/Rule #1 · Bedrock already sets this to/)).toBeVisible();
  // the web connection beside it has no rule, and says nothing
  expect(dialog.getByText(/already sets this to/).elements()).toHaveLength(1);
  await dialog.getByRole('button', { name: 'View rule #1' }).click();
  await expect.element(screen.getByLabelText('Rule name')).toHaveValue('Bedrock');
  expect(page.getByRole('dialog', { name: 'Find traffic' }).elements()).toHaveLength(0);
});

test('the priority map says how much of the line each class keeps its priority for, in the line’s own speeds', async () => {
  const { screen } = await draw();
  const table = screen.getByRole('table', { name: 'Priority by queue' });
  await table.getByRole('button', { name: 'Voice', exact: true }).click();
  // the fixture's line: 800 Mbit/s down, 60 up
  await expect
    .element(screen.getByText('Voice & games keeps priority up to 25% of the line · 200 Mbit/s down · 15 Mbit/s up'))
    .toBeVisible();
  await table.getByRole('button', { name: 'Video', exact: true }).click();
  await expect
    .element(screen.getByText('Video keeps priority up to 50% of the line · 400 Mbit/s down · 30 Mbit/s up'))
    .toBeVisible();
  await table.getByRole('button', { name: 'Normal', exact: true }).click();
  await expect.element(screen.getByText('Normal uses whatever the classes above it leave free.')).toBeVisible();
  await table.getByRole('button', { name: 'Background', exact: true }).click();
  await expect.element(screen.getByText(/Background waits behind everything else/)).toBeVisible();
});

test('a save starts from what the router has now: Smart Queue changed elsewhere since is kept, not undone', async () => {
  const { screen, save, change } = await draw(true);
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  // meanwhile, in another browser: Smart Queue got new limits and a fresh queue
  change([{ op: 'unset', config: 'milkflint', section: 'priorities', options: ['queue', 'interface', 'restore'] }]);
  change([{ op: 'set', config: 'sqm', section: 'wan', values: { download: '300000', script: 'piece_of_cake.qos' } }]);
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledTimes(1);
  });
  const changes = save.mock.calls[0]?.[0] ?? [];
  const sqm = changes.filter((c) => c.config === 'sqm');
  // set up for sorting as it is now, and its limits left alone
  expect(sqm).toEqual([expect.objectContaining({ values: expect.objectContaining({ script: 'layer_cake.qos' }) as unknown })]);
  expect(JSON.stringify(sqm)).not.toContain('download');
});

test('rules changed elsewhere at the last moment stop the save instead of being overwritten', async () => {
  const initial: PriorityRule = { ...newRule(mac), name: 'Original' };
  const { screen, setRules, save } = await draw(true, { rules: [initial] });
  await screen.getByRole('button', { name: /Rule 1 · Original/ }).click();
  await screen.getByLabelText('Rule name').fill('My draft');
  setRules([{ ...initial, name: 'Edited in LuCI' }]);
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByText('Priority rules changed elsewhere')).toBeVisible();
  expect(save).not.toHaveBeenCalled();
});

test('pressing Save twice saves once', async () => {
  const { screen, save } = await draw(true);
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  const button = screen.getByRole('button', { name: 'Save & apply' }).element() as HTMLButtonElement;
  button.click();
  button.click();
  await expect.element(screen.getByRole('region', { name: 'Unsaved changes' })).not.toBeInTheDocument();
  expect(save).toHaveBeenCalledTimes(1);
});
