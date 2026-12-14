import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useMemo } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { type SqmData, type SqmForm, sqmData, sqmFormSchema } from '@/features/sqm/model';
import { page, userEvent } from 'vitest/browser';
import { usePriorityReadings } from '@/features/sqm/use-priority-readings';
import { PriorityCard } from '@/features/sqm/priority-settings';
import { sqmQueries } from '@/features/sqm/queries';
import { SettingsCard } from '@/features/sqm/settings';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import type * as Ubus from '@/lib/ubus';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (_object: string, method: string) =>
      Promise.resolve(
        method === 'getHostHints'
          ? { '02:00:00:00:00:50': { name: 'Gaming-PC.lan', ipaddrs: ['192.168.1.50'] } }
          : method === 'get'
            ? { values: {} }
            : method === 'neighbors'
              ? { neighbors: [] }
              : method === 'priorities'
                ? {
                    hits: { teams_audio: 6, rule_0: 23, rule_1: 0, rule_2: 1042, rule_3: 7 },
                    bytes: { teams_audio: 6120 },
                    watch: {
                      unavailable: false,
                      full: false,
                      alerts: [{ device: '02:00:00:00:00:50', priority: 'voice', bps: 3200000, seconds: 16 }],
                    },
                    devices: [{ device: '192.168.1.50', count: 3, p2p: 0, downloads: 3, bytes: 123456, background: 0 }],
                    total: 3,
                    more: 0,
                  }
                : {},
      ),
  };
});
afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

const queue = (values: Record<string, string> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '800000',
    upload: '60000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    ...values,
  });

const load = (q: Section, cake: Record<string, string> = {}): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [section('cake', 'cake', cake)],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth0', 'eth1'],
  });

function Harness({ data, onSave }: { data: SqmData; onSave: (v: SqmForm) => unknown }): ReactElement {
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const settings = useSettingsForm({ schema, saved: data.form, onSave });
  const values = useFormValues(settings.form);
  const readings = usePriorityReadings(data, 1, settings.dirty, false, undefined, undefined);
  return (
    <TooltipProvider>
      <SettingsCard form={settings.form} values={values} data={data} errors={formErrors(schema, values)} />
      <PriorityCard
        readings={readings}
        refresh={() => undefined}
        form={settings.form}
        values={values}
        data={data}
        errors={formErrors(schema, values)}
      />
      <button type="button" onClick={settings.save}>
        Save
      </button>
    </TooltipProvider>
  );
}

async function draw(data: SqmData, onSave: (v: SqmForm) => unknown = vi.fn()) {
  const screen = await renderWithProviders(<Harness data={data} onSave={onSave} />);
  await expect.element(screen.getByRole('button', { name: /More settings/ })).toHaveAttribute('aria-expanded', 'false');
  await expect.element(screen.getByRole('heading', { name: 'Traffic priorities (DSCP)' })).toBeVisible();
  return screen;
}

for (const width of [375, 1280]) {
  test('priority order shows the selected rule and the two queue rankings at ' + String(width) + ' px', async () => {
    await page.viewport(width, 720);
    const screen = await draw(load(queue()));
    await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
    await screen.getByRole('button', { name: 'Add rule' }).click();
    const choice = screen.getByRole('combobox', { name: 'Priority', exact: true });
    await expect.element(choice).toHaveTextContent('Normal');
    await choice.click();
    await expect.element(page.getByRole('option', { name: 'Gaming' })).toBeVisible();
    expect(
      page
        .getByRole('option')
        .elements()
        .map((e) => e.textContent),
    ).toEqual(['Voice', 'Gaming', 'Video', 'Normal', 'Background']);
    await page.getByRole('option', { name: 'Gaming' }).click();
    const info = screen.getByRole('button', { name: 'Show priority order' });
    await info.click();
    const guide = page.getByRole('dialog', { name: 'Priority order' });
    const gaming = guide.getByRole('row', { name: /Gaming/ });
    await expect.element(gaming).toHaveAttribute('aria-current', 'true');
    await expect.element(gaming.getByRole('rowheader').getByText('CS4 (32)', { exact: true })).toBeVisible();
    await expect.element(gaming.getByRole('cell').first()).toHaveTextContent('Voice, priority 1 of 4');
    await expect.element(gaming.getByRole('cell').last()).toHaveTextContent('Video, priority 2 of 4');
    expect(guide.element().scrollWidth).toBeLessThanOrEqual(guide.element().clientWidth);
    await userEvent.keyboard('{Escape}');
    await expect.element(info).toHaveFocus();
    await expect.element(choice).toHaveTextContent('Gaming');
    screen.client.setQueryData(
      sqmQueries.priorityMaps().queryKey,
      ['', '32,6,0,7,8,15,16,23,24,31,32,39,40,47,48,55,56,63'].map((map, i) => ({
        iface: 'ap' + String(i),
        ssid: 'Home',
        radio: 'radio0',
        band: '5g',
        networks: ['lan'],
        editable: i === 0,
        map,
      })),
    );
    await info.click();
    await expect.element(gaming.getByRole('cell').last()).toHaveTextContent('Video, priority 2 of 4Voice, priority 1 of 4');
    await expect.element(guide.getByText(/vary across your access points/)).toBeVisible();
    await guide.getByRole('button', { name: 'Close' }).click();
    await expect.element(info).toHaveFocus();
  });

  test('Fair sharing is visible and independent of priorities at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const share = screen.getByRole('switch', { name: 'Fair share per device' });
    await expect.element(share).toBeVisible();
    await expect.element(share).not.toBeChecked();
    await share.click();
    await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
    await expect.element(share).toBeChecked();
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(expect.objectContaining({ automatic: true, perDevice: true }));
    });
  });

  test('trust, existing markings, preview and conflict resolution at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const click = async (name: string): Promise<void> => {
      await page.getByRole('button', { name, exact: true }).click();
    };
    await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
    await screen.getByRole('button', { name: /Device trust and alerts/ }).click();
    await screen.getByRole('switch', { name: 'Trust device markings by default' }).click();
    await screen.getByRole('switch', { name: 'High priority alerts' }).click();
    await click('Choose devices');
    await page.getByRole('checkbox', { name: /Gaming-PC/ }).click();
    await click('Use selection');
    await expect.element(screen.getByText('Trust markings from', { exact: true })).toBeVisible();
    await click('Done');
    await expect.element(screen.getByRole('button', { name: 'Device trust and alerts' })).toHaveFocus();
    await click('Add rule');
    await screen.getByRole('combobox', { name: 'Source', exact: true }).click();
    await page.getByRole('option', { name: 'Any device' }).click();
    await click('Add rule');
    const second = screen.getByRole('group', { name: /Rule 2/ });
    await second.getByLabelText('Source IP, MAC or subnet').fill('192.168.1.50');
    await second.getByLabelText('Destination port or range').fill('3100');
    await second.getByRole('combobox', { name: 'Priority', exact: true }).click();
    await page.getByRole('option', { name: 'Gaming' }).click();
    const mark = second.getByRole('combobox', { name: 'Existing DSCP' });
    for (const name of ['Unmarked (0)', 'Any marking', 'EF (46)']) {
      await mark.click();
      await page.getByRole('option', { name, exact: true }).click();
      await expect.element(mark).toHaveTextContent(name);
    }
    for (const text of ['CS4 (32)', 'Voice', 'Video'])
      await expect.element(second.getByLabelText('Priority preview').getByText(text, { exact: true })).toBeVisible();
    await expect.element(second.getByText('This rule can’t match')).toBeVisible();
    await click('Collapse all');
    await expect.element(second.getByText('This rule can’t match')).toBeVisible();
    expect(second.getByRole('combobox', { name: 'Existing DSCP' }).query()).toBeNull();
    await second.getByRole('button', { name: /Gaming.*CS4/ }).click();
    await expect.element(mark).toHaveTextContent('EF (46)');
    await second.getByRole('button', { name: 'Move up' }).click();
    expect(screen.getByText('This rule can’t match').query()).toBeNull();
    await click('Expand all');
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await click('Save');
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(
        expect.objectContaining({
          trustDevices: false,
          watchPriority: false,
          trustExceptions: ['02:00:00:00:00:50'],
          rules: [
            expect.objectContaining({ device: '192.168.1.50', priority: 'gaming', matchDscp: 46 }),
            expect.objectContaining({ device: 'any' }),
          ],
        }),
      );
    });
  });

  test('match a client port on a subnet and apply the same service to Any device at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const click = async (name: string): Promise<void> => {
      await page.getByRole('button', { name, exact: true }).click();
    };
    await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
    await click('Add rule');
    await screen.getByLabelText('Rule name').fill('Client ports');
    await screen.getByLabelText('Source IP, MAC or subnet').fill('192.168.1.30/24');
    await screen.getByLabelText('Source port or range').fill('30000-30010');
    await expect.element(screen.getByLabelText('Source IP, MAC or subnet')).toHaveValue('192.168.1.0/24');
    await screen.getByRole('combobox', { name: 'Priority', exact: true }).click();
    await page.getByRole('option', { name: 'Gaming' }).click();
    await click('Save as preset');
    await expect.element(page.getByRole('dialog').getByLabelText('Source port or range')).toHaveValue('30000-30010');
    await click('Save preset');
    await page.getByLabelText('Search presets').fill('Client ports');
    await click('Apply');
    await page.getByRole('dialog').getByRole('combobox', { name: 'Source', exact: true }).click();
    await page.getByRole('option', { name: 'Any device' }).click();
    await click('Add 1 rule');
    const second = screen.getByRole('group', { name: /Rule 2/ });
    const source = second.getByRole('combobox', { name: 'Source', exact: true });
    await expect.element(source).toHaveTextContent('Any device');
    await source.click();
    await page.getByRole('option', { name: 'Device or subnet' }).click();
    await second.getByLabelText('Source IP, MAC or subnet').fill('2001:db8::/64');
    await source.click();
    await page.getByRole('option', { name: 'Any device' }).click();
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await click('Save');
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(
        expect.objectContaining({
          rules: ['192.168.1.0/24', 'any'].map((device): unknown =>
            expect.objectContaining({
              device,
              sourcePorts: '30000-30010',
              priority: 'gaming',
              protocol: 'udp',
              ports: '',
            }),
          ),
        }),
      );
    });
  });

  test('automatic priorities and exceptions at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const toggle = screen.getByRole('switch', { name: 'Automatic traffic priorities' });
    await expect.element(toggle).not.toBeChecked();
    const options = screen.getByRole('button', { name: 'Queue settings' });
    await options.click();
    const sheet = page.getByRole('dialog', { name: 'Queue settings' });
    await expect.element(sheet).toBeVisible();
    const mode = screen.getByRole('combobox', { name: 'Mode', exact: true });
    const downloads = screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' });
    await expect.element(mode).toBeEnabled();
    await expect.element(downloads).toBeEnabled();
    await userEvent.keyboard('{Escape}');
    await expect.element(options).toHaveFocus();
    await toggle.click();
    await options.click();
    await expect.element(mode).toBeDisabled();
    await expect.element(downloads).toBeChecked();
    await expect.element(downloads).toBeDisabled();
    await sheet.getByRole('button', { name: 'Done' }).click();
    await expect.element(screen.getByText('Changes on save')).toBeVisible();
    for (const name of ['P2P transfers', 'Large downloads']) {
      await expect.element(screen.getByRole('combobox', { name })).toHaveTextContent('Background');
    }
    await screen.getByRole('combobox', { name: 'P2P transfers' }).click();
    await screen.getByRole('option', { name: 'Observe' }).click();
    await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
    await screen.getByRole('button', { name: 'Add Bedrock preset' }).click();
    await screen.getByPlaceholder('IP or MAC address').fill('192.168.1.50');
    await expect.element(screen.getByLabelText('IPv6 destination port')).toHaveValue('19133');
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(expect.objectContaining({ automatic: true, p2p: 'observe', downloads: 'background' }));
    });
  });
}
test('a full saved rule list mounts editors on demand and keeps all 64 marks selectable', async () => {
  await page.viewport(375, 850);
  const rules: SqmForm['rules'] = Array.from({ length: 64 }, (_, i) => ({
    enabled: true,
    device: '192.168.1.' + String(i + 2),
    ports: '3200',
    priority: 'voice',
    protocol: 'udp',
    subnet: '',
    matchDscp: i,
  }));
  const full = load(queue());
  full.form.custom = true;
  full.form.rules = rules;
  const list = await draw(full);
  const toggle = list.getByRole('button', { name: /Voice · EF/ });
  expect(toggle.elements()).toHaveLength(64);
  const mark = list.getByRole('combobox', { name: 'Existing DSCP' });
  expect(mark.query()).toBeNull();
  await toggle.last().click();
  await expect.element(mark).toHaveTextContent('DSCP 63');
  await mark.click();
  await page.getByRole('option', { name: 'Unmarked (0)' }).click();
  await expect.element(mark).toHaveTextContent('Unmarked (0)');
  await expect.element(list.getByRole('button', { name: 'Add rule', exact: true })).toBeDisabled();
  expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(375);
});

test('Keep Normal adds an editable device override', async () => {
  const d = load(
    queue({ script: 'layer_cake.qos', iqdisc_opts: 'diffserv4 wash', eqdisc_opts: 'diffserv4', squash_ingress: '0' }),
    { dscp_restore: '1' },
  );
  d.form.automatic = true;
  d.form.custom = true;
  const screen = await draw(d);
  await expect.element(screen.getByText('High priority usage')).toBeVisible();
  await expect.element(screen.getByText(/Gaming-PC.*Voice.*16 s/)).toBeVisible();
  await screen.getByRole('tab', { name: 'Match activity' }).click();
  await expect.element(screen.getByRole('combobox', { name: 'Filter matches' })).toBeVisible();
  await expect.element(screen.getByText(/Bandwidth ·/)).toBeVisible();
  await screen.getByRole('combobox', { name: 'Filter matches' }).click();
  await page.getByRole('option', { name: 'Teams audio' }).click();
  await expect.element(screen.getByText(/since rules loaded$/)).toBeVisible();
  await expect.element(screen.getByText('Recent matches', { exact: true })).toBeVisible();
  await screen.getByRole('tab', { name: 'Priority map' }).click();
  await screen.getByRole('button', { name: 'Calls and transfers' }).click();
  await expect.element(screen.getByRole('tab', { name: 'Match activity' })).toHaveAttribute('aria-selected', 'true');
  await screen.getByRole('button', { name: 'Keep Normal' }).click();
  await expect.element(screen.getByPlaceholder('IP or MAC address')).toHaveValue('192.168.1.50');
  await expect.element(screen.getByRole('combobox', { name: 'Priority', exact: true })).toHaveTextContent('Normal');
  await screen.getByRole('button', { name: 'Delete', exact: true }).click();
  expect(screen.getByPlaceholder('IP or MAC address').query()).toBeNull();
});

for (const width of [375, 1280]) {
  test('save a named rule, reuse the preset on multiple devices and apply League at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const screen = await draw(load(queue()), save);
    const click = async (name: string): Promise<void> => {
      await page.getByRole('button', { name, exact: true }).click();
    };
    await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
    await expect.element(screen.getByRole('switch', { name: 'Automatic traffic priorities' })).not.toBeChecked();
    await click('Add Bedrock preset');
    await screen.getByPlaceholder('IP or MAC address').fill('192.168.1.40');
    await screen.getByLabelText('Rule name').fill('My server');
    await click('Save as preset');
    await expect.element(page.getByLabelText('Preset name')).toHaveValue('My server');
    await click('Save preset');
    await click('Edit');
    await page.getByLabelText('Preset name').fill('My games');
    await click('Save preset');
    await page.getByLabelText('Search presets').fill('my games');
    await click('Apply');
    await page.getByLabelText('Add by IP, MAC or subnet').fill('192.168.1.41\n192.168.1.42');
    await click('Add');
    await click('Add 2 rules');
    await click('Application presets');
    await page.getByLabelText('Search presets').fill('league of legends');
    await click('Apply');
    await page.getByLabelText('Search known devices').fill('gaming');
    await page.getByRole('checkbox', { name: /Gaming-PC/ }).click();
    await page.getByRole('button', { name: /Remove Gaming-PC/ }).click();
    await page.getByRole('checkbox', { name: /Gaming-PC/ }).click();
    const dialog = page.getByRole('dialog').element();
    expect(dialog.scrollWidth).toBeLessThanOrEqual(dialog.clientWidth);
    await click('Add 2 rules');
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await click('Save');
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(
        expect.objectContaining({
          automatic: false,
          custom: true,
          presets: [expect.objectContaining({ name: 'My games' })],
          rules: ['My server', 'My games', 'My games', 'League of Legends', 'League of Legends'].map((name): unknown =>
            expect.objectContaining({ name }),
          ),
        }),
      );
    });
  });
}

test('a rule moved follows the focus: pressing Move up twice takes it up two places', async () => {
  const d = load(queue());
  const screen = await draw(d);
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  for (const name of ['one', 'two', 'three']) {
    await screen.getByRole('button', { name: 'Add rule', exact: true }).click();
    const rules = screen.getByLabelText('Rule name');
    await rules.nth(rules.elements().length - 1).fill(name);
  }
  const names = (): string[] =>
    screen
      .getByLabelText('Rule name')
      .elements()
      .map((e) => (e as HTMLInputElement).value);
  expect(names()).toEqual(['one', 'two', 'three']);
  await screen
    .getByRole('group', { name: /Rule 3/ })
    .getByRole('button', { name: 'Move up' })
    .click();
  await vi.waitFor(() => {
    expect(document.activeElement?.textContent).toBe('Move up');
    expect(document.activeElement?.closest('fieldset')?.querySelector('legend')?.textContent).toContain('Rule 2');
  });
  // the same key again, as a keyboard user would: the rule goes on up, not back down
  (document.activeElement as HTMLElement).click();
  await vi.waitFor(() => {
    expect(names()).toEqual(['three', 'one', 'two']);
  });
  // at the top Move up is off: focus goes to the button that can still move it
  await vi.waitFor(() => {
    expect(document.activeElement?.textContent).toBe('Move down');
    expect(document.activeElement?.closest('fieldset')?.querySelector('legend')?.textContent).toContain('Rule 1');
  });
});

test('both switches off again: Queue settings show what the save puts back, and wait for it', async () => {
  // priorities on, turned on over a Simple queue that kept no priorities on downloads
  const before = { script: 'piece_of_cake.qos', dscp_restore: null };
  const d = sqmData({
    sqm: [queue({ script: 'layer_cake.qos', iqdisc_opts: 'diffserv4 wash', eqdisc_opts: 'diffserv4', squash_ingress: '0' })],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [
      section('cake', 'cake', { dscp_restore: '1' }),
      section('priorities', 'priorities', {
        enabled: '1',
        automatic: '0',
        custom: '1',
        restore: JSON.stringify({ script: [before.script, 'layer_cake.qos'], dscp_restore: [before.dscp_restore, '1'] }),
      }),
    ],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth0', 'eth1'],
  });
  const screen = await draw(d);
  await screen.getByRole('button', { name: /Queue settings/ }).click();
  const mode = screen.getByRole('combobox', { name: 'Mode' });
  const keep = screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' });
  const shows = (text: RegExp): Promise<void> =>
    vi.waitFor(() => {
      expect(mode.element().textContent).toMatch(text);
    });
  await shows(/^Prioritise by traffic type/);
  await expect.element(mode).toBeDisabled();
  await expect.element(keep).toBeChecked();
  await page.getByRole('button', { name: 'Done' }).click();
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  await expect.element(screen.getByText(/Saving puts these back as they were/)).toBeVisible();
  await shows(/^Simple/);
  await expect.element(mode).toBeDisabled();
  await expect.element(keep).not.toBeChecked();
  await expect.element(keep).toBeDisabled();
  await expect.element(page.getByText('Simple · Download priorities off', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Done' }).click();
  // back on before saving: as saved again
  await screen.getByRole('switch', { name: 'Custom rules and presets' }).click();
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  await shows(/^Prioritise by traffic type/);
  await expect.element(keep).toBeChecked();
});

test('a stock queue shows no conflict the first time priorities are turned on; one set in LuCI says it will change', async () => {
  const stock = await draw(load(queue({ squash_dscp: '1', squash_ingress: '1' })));
  await stock.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await expect.element(stock.getByText('Changes on save')).toBeVisible();
  expect(stock.getByText(/LuCI/).query()).toBeNull();
  await cleanup();
  const luci = await draw(load(queue({ iqdisc_opts: 'diffserv8 nowash' })));
  await luci.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await expect.element(luci.getByText('Queue options set in LuCI will change')).toBeVisible();
});

test('P2P detection thresholds: a swarm’s size and pace, with their limits', async () => {
  const save = vi.fn();
  const screen = await draw(load(queue()), save);
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  const fold = screen.getByRole('button', { name: /^P2P detection thresholds/ });
  await expect.element(fold).toHaveAttribute('aria-expanded', 'false');
  await fold.click();
  const peers = screen.getByLabelText('Peers that make a swarm');
  const pace = screen.getByLabelText('Slowest swarm to count');
  await expect.element(peers).toHaveValue('10');
  await expect.element(pace).toHaveValue('2');
  await peers.fill('2');
  await expect.element(screen.getByText('A whole number from 3 to 100.')).toBeVisible();
  await peers.fill('16');
  await pace.fill('0.5');
  await vi.waitFor(() => {
    expect(fold.element().textContent).toContain('16 peers · 0.5 Mbit/s');
  });
  await fold.click();
  await expect.element(fold.getByText('16 peers · 0.5 Mbit/s', { exact: true })).toBeVisible();
  await fold.click();
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ automatic: true, p2pPeers: '16', p2pMinMbit: '0.5' }));
  });
  // with the detector off there is nothing for them to set
  await screen.getByRole('combobox', { name: 'P2P transfers' }).click();
  await page.getByRole('option', { name: 'Off', exact: true }).click();
  await expect.element(peers).toBeDisabled();
  await expect.element(pace).toBeDisabled();
});

test('calculate limits stages both measurements once, without saving or scaling existing limits', async () => {
  const save = vi.fn();
  const screen = await draw(load(queue()), save);
  await screen.getByRole('button', { name: 'Calculate limits' }).click();
  const use = page.getByRole('button', { name: 'Use these limits' });
  await expect.element(use).toBeDisabled();
  await page.getByLabelText('Measured download').fill('500');
  await page.getByLabelText('Measured upload').fill('17.5');
  await use.click();
  await expect.element(screen.getByLabelText('Download limit')).toHaveValue('450');
  await expect.element(screen.getByLabelText('Upload limit')).toHaveValue('15.75');
  expect(save).not.toHaveBeenCalled();
});

test('the single queue shortcut is reversible and keeps both Background choices', async () => {
  const save = vi.fn();
  const screen = await draw(load(queue({ use_mq: '1' })), save);
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  const one = screen.getByRole('button', { name: 'Use one download queue' });
  await one.click();
  await screen.getByRole('button', { name: 'Undo queue change' }).click();
  await one.click();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ multiQueue: 'off', p2p: 'background', downloads: 'background' }));
  });
});

test('Observe transfers leaves a disabled detector and the queue choice alone', async () => {
  const save = vi.fn();
  const screen = await draw(load(queue({ use_mq: '1' })), save);
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await screen.getByRole('combobox', { name: 'Large downloads' }).click();
  await page.getByRole('option', { name: 'Off', exact: true }).click();
  await screen.getByRole('button', { name: 'Observe transfers' }).click();
  await expect.element(screen.getByRole('combobox', { name: 'P2P transfers' })).toHaveTextContent('Observe');
  await expect.element(screen.getByRole('combobox', { name: 'Large downloads' })).toHaveTextContent('Off');
  expect(screen.getByText('Background transfers can delay games and calls').query()).toBeNull();
  expect(save).not.toHaveBeenCalled();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ multiQueue: 'on', p2p: 'observe', downloads: 'off' }));
  });
});

test('trying automatic priorities preserves a pending manual Wi-Fi setting', async () => {
  const screen = await draw(load(queue()));
  await screen.getByRole('button', { name: /Queue settings/ }).click();
  const keep = screen.getByRole('switch', { name: 'Keep devices’ priorities on downloads' });
  await keep.click();
  await page.getByRole('button', { name: 'Done' }).click();
  const auto = screen.getByRole('switch', { name: 'Automatic traffic priorities' });
  await auto.click();
  await auto.click();
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  await expect.element(keep).toBeEnabled();
  await expect.element(keep).toBeChecked();
  await expect
    .element(page.getByRole('dialog', { name: 'Queue settings' }).getByText('Simple · Priorities for Wi-Fi only'))
    .toBeVisible();
});

for (const width of [375, 900]) {
  test('search and edit rules in their original order at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const save = vi.fn();
    const d = load(queue());
    d.form.custom = true;
    d.form.rules = ['02:00:00:00:00:50', '02:00:00:00:00:51'].flatMap((device) =>
      ['5000-5500', '7000-8000'].map((ports) => ({
        name: 'League of Legends',
        enabled: true,
        device,
        ports,
        priority: 'gaming' as const,
        preset: true,
        protocol: 'udp' as const,
        subnet: '',
      })),
    );
    const screen = await draw(d, save);
    const panel = screen.getByRole('region', { name: 'Rules and exceptions' });
    const search = panel.getByRole('searchbox', { name: 'Search rules' });
    const third = panel.getByRole('group', { name: /Rule 3/ });
    const button = third.getByRole('button', { name: /League of Legends.*Gaming/ });
    await expect.element(button).toHaveAttribute('aria-expanded', 'false');
    await expect.element(third.getByText('Previously matched')).toBeVisible();
    await button.click();
    await expect.element(third.getByText(/Since rules loaded.*1,042 packets/)).toBeVisible();
    await expect.element(button).toHaveAttribute('aria-expanded', 'true');
    await button.click();
    await search.fill('league 5200');
    await expect.element(panel.getByRole('status')).toHaveTextContent('2 of 4 rules match');
    expect(panel.getByRole('group').elements()).toHaveLength(2);
    await search.fill('gaming-pc 7300');
    await expect.element(panel.getByRole('group', { name: /Rule 2/ })).toBeVisible();
    expect(third.query()).toBeNull();
    await search.fill('unknown host');
    await expect.element(panel.getByText('No matching rules')).toBeVisible();
    await panel.getByRole('button', { name: 'Clear search' }).click();
    await panel.getByRole('combobox', { name: 'Filter rules by priority' }).click();
    await page.getByRole('option', { name: 'Normal', exact: true }).click();
    await expect.element(panel.getByText('No matching rules')).toBeVisible();
    await panel.getByRole('button', { name: 'Clear filters' }).click();
    await search.fill('league 00:51 5100');
    await expect.element(button).toBeVisible();
    expect(panel.getByRole('group').elements()).toHaveLength(1);
    await userEvent.keyboard('{Enter}');
    await expect.element(button).toHaveAttribute('aria-expanded', 'true');
    await expect.element(button).toHaveFocus();
    expect(save).not.toHaveBeenCalled();
    expect(third.getByRole('button', { name: 'Move up' }).query()).toBeNull();
    await third.getByLabelText('Rule name').fill('Tournament');
    await expect.element(third.getByLabelText('Rule name')).toHaveValue('Tournament');
    await panel.getByRole('button', { name: 'Clear filters', exact: true }).click();
    await expect.element(panel.getByRole('group', { name: /Rule 3.*Tournament/ })).toBeVisible();
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await screen.getByRole('button', { name: 'Save', exact: true }).click();
    await vi.waitFor(() => {
      expect(save).toHaveBeenCalledWith(
        expect.objectContaining({
          rules: d.form.rules.map((r, i) => ({ ...r, name: i === 2 ? 'Tournament' : r.name })),
        }),
      );
    });
  });
}

test('filtering preserves original hit counters, enable state, and deletion targets', async () => {
  await page.viewport(375, 920);
  const save = vi.fn();
  const d = load(queue());
  d.form.custom = true;
  d.form.rules = ['Office', 'Backups', 'Work calls'].map((name, i) => ({
    name,
    enabled: true,
    device: '192.168.1.' + String(i + 11),
    ports: '',
    protocol: 'any',
    subnet: '',
    priority: i === 1 ? 'background' : 'normal',
  }));
  const screen = await draw(d, save);
  const panel = screen.getByRole('region', { name: 'Rules and exceptions' });
  const search = panel.getByRole('searchbox');
  await panel.getByRole('combobox', { name: 'Filter rules by priority' }).click();
  await page.getByRole('option', { name: 'Background', exact: true }).click();
  await expect.element(panel.getByRole('button', { name: /Rule 2.*Backups.*Waiting for readings/ })).toBeVisible();
  await panel.getByRole('button', { name: 'Clear filters' }).click();
  await search.fill('#3');
  await expect.element(panel.getByRole('button', { name: /Rule 3.*Work calls.*Previously matched/ })).toBeVisible();
  await panel.getByRole('switch', { name: 'Enable rule 3' }).click();
  await search.fill('backups');
  await panel.getByRole('button', { name: /Rule 2.*Backups/ }).click();
  await panel.getByRole('button', { name: 'Delete' }).click();
  await expect.element(panel.getByText('No matching rules')).toBeVisible();
  await expect.element(search).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(panel.getByRole('switch', { name: 'Enable rule 2' })).not.toBeChecked();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(save).toHaveBeenCalledWith(
      expect.objectContaining({
        rules: [
          expect.objectContaining({ name: 'Office', enabled: true }),
          expect.objectContaining({ name: 'Work calls', enabled: false }),
        ],
      }),
    );
  });
});

test('long names, IPv6 and disabled rules fit a narrow screen and a desktop table', async () => {
  const d = load(queue());
  d.form.custom = true;
  d.form.rules = [
    {
      name: 'X'.repeat(64),
      device: '2001:db8:1234:5678:abcd:cdef:4321:1000',
      enabled: false,
      ports: '30000-41000',
      sourcePorts: '39000-41000',
      protocol: 'tcp',
      subnet: '2001:db8::/32',
      priority: 'background',
    },
  ];
  const screen = await draw(d);
  const panel = screen.getByRole('region', { name: 'Rules and exceptions' });
  const toggle = panel.getByRole('button', { name: /Rule 1.*Disabled/ });
  await toggle.click();
  for (const width of [320, 768, 985, 1280]) {
    await page.viewport(width, 850);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    const row = toggle.element();
    expect(row.scrollWidth).toBeLessThanOrEqual(row.clientWidth);
  }
  await panel.getByRole('button', { name: 'Collapse', exact: true }).click();
  await expect.element(toggle).toHaveFocus();
  await expect.element(toggle).toHaveAttribute('aria-expanded', 'false');
});

test('an upload override offers Observe without offering a redundant download change', async () => {
  const screen = await draw(load(queue({ use_mq: '0', use_mq_egress: '1' })));
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await expect.element(screen.getByText(/Upload multi-queue is on separately/)).toBeVisible();
  expect(screen.getByRole('button', { name: 'Use one download queue' }).query()).toBeNull();
  await screen.getByRole('button', { name: 'Observe transfers' }).click();
  expect(screen.getByText('Background transfers can delay games and calls').query()).toBeNull();
});

test('disabling device mark restoration previews the removal of its download sort flag', async () => {
  const screen = await draw(load(queue({ script: 'layer_cake.qos', squash_ingress: '0' }), { dscp_restore: '1' }));
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  const sheet = page.getByRole('dialog', { name: 'Queue settings' });
  await sheet.getByRole('switch', { name: 'Keep devices’ priorities on downloads' }).click();
  await expect.element(sheet.getByText('By traffic type · Download priorities off', { exact: true })).toBeVisible();
  await expect.element(screen.getByText(/Use priority marks on uploads/)).toBeVisible();
});
