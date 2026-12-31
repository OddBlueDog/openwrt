// The sheet that adds or edits a group of devices, against the pretend router's
// busy household: a time added from a preset and one removed go through the
// form's list, the save is held back until there's a name and a device, and
// a save that fails keeps the sheet open with the failure while one that
// goes through hands the changes over once. A device ticked stays where it
// is in the list, which shows each one's MAC after its address. A group saved
// with no times opens ready to save, and Filtered Milk is turned on before a
// save that needs it.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { clientsQueries } from '@/features/clients/queries';
import { type DcData, loadDeviceControl } from '@/features/device-control/api';
import { parsePeople } from '@/features/device-control/model';
import { PersonSheet, type SheetData } from '@/features/device-control/person-sheet';
import { entries } from '@/features/device-control/view';
import type { Change, Section } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

/** What the router answers instead of the busy household's, by `object method`. */
const router = vi.hoisted((): { told: Record<string, unknown> } => ({ told: {} }));

/** What turning Filtered Milk on is answered with, and what was asked. */
const filterAnswers = vi.hoisted((): { next: unknown; asked: unknown[] } => ({ next: { ok: true }, asked: [] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'milkflint.dnsfilter' && method === 'enable') {
        filterAnswers.asked.push(params);
        return schema.parse(filterAnswers.next);
      }
      const { answer } = await import('./router');
      const raw = router.told[`${object} ${method}`] ?? answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(async () => {
  await cleanup();
  filterAnswers.asked.length = 0;
  router.told = {};
});

const sheetData = (d: DcData): SheetData => ({
  cfg: d.fw.cfg,
  firewall: d.fw.sections,
  milkflint: d.milkflint,
  people: d.people,
  devices: d.devices,
  guestZones: d.guestZones,
  adguard: 'none',
  intercept: d.intercept,
  blockDot: d.blockDot,
});

async function draw(
  onSubmit: (changes: Change[]) => Promise<string | undefined>,
  onClose = vi.fn(),
  /** what the sheet opens with in place of the busy router's */
  over: { milkflint?: Section[]; editing?: string; onDelete?: () => void } = {},
): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  const loaded = await loadDeviceControl();
  const milkflint = over.milkflint ?? loaded.milkflint;
  const data = { ...loaded, milkflint, people: parsePeople(milkflint) };
  const names = new Map(data.devices.map((d) => [d.mac, d.name]));
  const deviceName = (mac: string): string | undefined => names.get(mac);
  return renderWithProviders(
    <TooltipProvider>
      <PersonSheet
        data={sheetData(data)}
        entry={entries(data.fw.cfg, data.fw.sections, data.people, deviceName).find((e) => e.key === over.editing)}
        kind="person"
        me={undefined}
        deviceName={deviceName}
        onClose={onClose}
        onSubmit={onSubmit}
        onDelete={over.onDelete}
      />
    </TooltipProvider>,
  );
}

async function fillIn(screen: Awaited<ReturnType<typeof draw>>): Promise<void> {
  await screen.getByLabelText('Group name').fill('Kids');
  await screen.getByRole('checkbox').first().click();
  await screen.getByRole('group', { name: 'Add a time' }).getByRole('button').first().click();
}

test('times come and go through the form’s list; Add waits for a name, a device and a time', async () => {
  const screen = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>());
  const add = screen.getByRole('button', { name: 'Add', exact: true }).last();
  await expect.element(add).toBeDisabled();
  await screen.getByLabelText('Group name').fill('Kids');
  await screen.getByRole('checkbox').first().click();
  await expect.element(screen.getByText('Add a time, or choose Always or No set times.')).toBeVisible();
  const presets = screen.getByRole('group', { name: 'Add a time' }).getByRole('button');
  await presets.first().click();
  await presets.nth(1).click();
  const removes = screen.getByRole('button', { name: /^Remove / });
  await expect.poll(() => removes.elements().length).toBe(2);
  await removes.first().click();
  await expect.poll(() => removes.elements().length).toBe(1);
  await expect.element(add).toBeEnabled();
});

test('a save that fails keeps the sheet open with the failure', async () => {
  const onClose = vi.fn();
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() =>
    Promise.resolve('The router is not responding'),
  );
  const screen = await draw(onSubmit, onClose);
  await fillIn(screen);
  await screen.getByRole('button', { name: 'Add', exact: true }).last().click();
  await expect.element(screen.getByText('The router is not responding')).toBeVisible();
  expect(onSubmit).toHaveBeenCalledTimes(1);
  expect(onSubmit.mock.calls[0]?.[0].length).toBeGreaterThan(0);
  expect(onClose).not.toHaveBeenCalled();
});

test('a save that goes through hands the changes over once', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(onSubmit);
  await fillIn(screen);
  await screen.getByRole('button', { name: 'Add', exact: true }).last().click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect(screen.getByText('The router is not responding').elements()).toHaveLength(0);
});

/** A group with an app block alone, on a router whose Filtered Milk is off. */
const KIDS: Section[] = [
  { '.type': 'person', '.name': 'devctl_k1ds', name: 'Kids', device: ['02:00:00:00:00:01'] },
  { '.type': 'devctl_apps', '.name': 'devctl_k1ds_a1', target: 'devctl_k1ds', app: ['tiktok'] },
];

test('a group with only apps blocked opens ready to save; what holds a save back is said beside Delete', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(onSubmit, vi.fn(), { milkflint: KIDS, editing: 'devctl_k1ds', onDelete: vi.fn() });
  await expect.element(screen.getByRole('radio', { name: 'No set times' })).toBeChecked();
  const save = screen.getByRole('button', { name: 'Save' });
  await expect.element(save).toBeEnabled();
  await screen.getByRole('checkbox', { name: 'TikTok' }).click();
  await expect.element(save).toBeDisabled();
  await expect.element(screen.getByRole('button', { name: 'Delete' })).toBeVisible();
  await expect.element(screen.getByText('Pick at least one app.').last()).toBeVisible();
  await screen.getByRole('checkbox', { name: 'TikTok' }).click();
  await expect.element(save).toBeEnabled();
});

test('a device behind a repeater: the sheet says the rules don’t reach it, once it’s chosen and when it’s edited later', async () => {
  const [repeater, server] = ['02:aa:00:00:00:01', '02:bb:00:00:00:02'];
  const n = (ip: string, mac: string) => ({ ip, mac, dev: 'br-lan', state: 2, active: true, answered: 5, via_wifi: true });
  const lease = (macaddr: string, ipaddr: string, hostname: string) => ({ macaddr, ipaddr, hostname, expires: 39000 });
  const told = (at: string): Record<string, unknown> => ({
    'milkflint neighbors': { neighbors: [n('192.168.1.50', repeater), n('192.168.1.60', at)] },
    'luci-rpc getDHCPLeases': {
      dhcp_leases: [lease(repeater, '192.168.1.50', 'hall-repeater'), lease(server, '192.168.1.60', 'server')],
    },
  });
  const note = /^server is behind hall-repeater, which puts its own MAC address on its traffic/;
  router.told = told(repeater);
  const screen = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>());
  // the repeater's own rules do work
  await screen.getByRole('checkbox', { name: /hall-repeater/ }).click();
  await screen.getByRole('checkbox', { name: /server/ }).click();
  await expect.element(screen.getByText(note)).toBeVisible();
  expect(screen.getByText(/^hall-repeater is behind/).elements()).toHaveLength(0);
  await screen.getByRole('checkbox', { name: /server/ }).click();
  await expect.element(screen.getByText(note)).not.toBeInTheDocument();
  await cleanup();

  const saved: Section[] = [
    { '.type': 'person', '.name': 'devctl_k1ds', name: 'Kids', device: [server] },
    { '.type': 'devctl_apps', '.name': 'devctl_k1ds_a1', target: 'devctl_k1ds', app: ['tiktok'] },
  ];
  const editing = { milkflint: saved, editing: 'devctl_k1ds' };
  const later = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>(), vi.fn(), editing);
  await expect.element(later.getByText(note)).toBeVisible();
  await cleanup();

  // joined to this router again
  router.told = told(server);
  const direct = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>(), vi.fn(), editing);
  await vi.waitFor(() => {
    expect(direct.client.getQueryState(clientsQueries.devices().queryKey)?.status).toBe('success');
  });
  expect(direct.getByText(note).elements()).toHaveLength(0);
});

test('Filtered Milk is turned on before the save that needs it; refused, nothing is saved', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  filterAnswers.next = { error: 'adguardhome_on' };
  const screen = await draw(onSubmit, vi.fn(), { milkflint: KIDS, editing: 'devctl_k1ds' });
  await screen.getByRole('switch', { name: 'SafeSearch' }).click();
  // offered, and not chosen for someone who saved such settings with it off before
  const offer = screen.getByRole('switch', { name: 'Turn on Filtered Milk' });
  await expect.element(offer).not.toBeChecked();
  await expect.element(screen.getByText(/Until then, no app is blocked/)).toBeVisible();
  await offer.click();
  const save = screen.getByRole('button', { name: 'Save' });
  await save.click();
  await expect.element(screen.getByRole('alert')).toBeVisible();
  expect(filterAnswers.asked).toEqual([{ on: true, rules_only: true }]);
  expect(onSubmit).not.toHaveBeenCalled();
  filterAnswers.next = { ok: true };
  await save.click();
  await expect.poll(() => onSubmit.mock.calls.length).toBe(1);
  // the filter's own call turns it on: the save touches none of its settings
  expect(onSubmit.mock.calls[0]?.[0].some((c) => c.config === 'milkflint' && c.op === 'set' && c.section === 'dnsfilter')).toBe(
    false,
  );
});

const listed = (): string[] =>
  [...document.querySelectorAll('ul[aria-label="Devices"] li label > span.truncate')].map((s) => s.textContent);

test('a device ticked stays where it is in the list, and each shows its MAC after its address', async () => {
  const screen = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>());
  await vi.waitFor(() => {
    expect(listed().length).toBeGreaterThanOrEqual(2);
  });
  const before = listed();
  // the last one that can be ticked (a device in Sam's or Alex's group can't)
  const boxes = [...document.querySelectorAll<HTMLInputElement>('ul[aria-label="Devices"] input[type="checkbox"]')];
  const last = boxes.findLastIndex((b) => !b.disabled);
  expect(last).toBeGreaterThan(0);
  await screen.getByRole('checkbox').nth(last).click();
  await expect.element(screen.getByRole('checkbox').nth(last)).toBeChecked();
  expect(listed()).toEqual(before);
  const data = await loadDeviceControl();
  const withIp = data.devices.find((d) => d.ip !== undefined && d.name !== undefined);
  expect(withIp).toBeDefined();
  if (withIp?.ip !== undefined)
    await expect.element(screen.getByText(new RegExp(`${withIp.ip.replaceAll('.', '\\.')} · ${withIp.mac}`))).toBeVisible();
});

test('a device typed in by its MAC comes first, so it can be seen', async () => {
  const screen = await draw(vi.fn<(changes: Change[]) => Promise<string | undefined>>());
  await screen.getByLabelText('A device’s MAC address').fill('02:00:00:00:00:99');
  await screen.getByRole('button', { name: 'Add', exact: true }).first().click();
  await vi.waitFor(() => {
    expect(listed()[0]).toBe('02:00:00:00:00:99');
  });
});

test('a group’s filtering is saved with it', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(onSubmit);
  await fillIn(screen);
  await screen.getByRole('radio', { name: 'Security lists only' }).click();
  await screen.getByRole('switch', { name: 'Gambling' }).click();
  await screen.getByRole('switch', { name: 'SafeSearch' }).click();
  await screen.getByRole('radio', { name: 'Strict' }).click();
  // Filtered Milk is on here, so nothing waits for it
  await expect.element(screen.getByText(/safe results on these devices, through Filtered Milk/)).toBeVisible();
  await screen.getByRole('button', { name: 'Add', exact: true }).last().click();
  await expect.poll(() => onSubmit.mock.calls.length).toBe(1);
  const person = onSubmit.mock.calls[0]?.[0].find((c) => c.op === 'add' && c.type === 'person');
  expect(person?.op === 'add' ? person.values : undefined).toMatchObject({
    name: 'Kids',
    dns_mode: 'security',
    dns_list: ['hagezi-gambling-blocklist'],
    safesearch: '1',
    youtube: 'strict',
  });
});
