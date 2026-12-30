// The port forward sheet against the pretend router's busy household: an
// empty field isn't marked wrong (Save stays off and the footer says what's
// still needed), a preset fills the form, a typed port shows its error, and
// a save that fails keeps the sheet open with the failure while one that
// goes through closes it.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { type FirewallData, loadFirewall } from '@/features/firewall/api';
import { parseFirewall } from '@/features/firewall/model';
import { ForwardSheet } from '@/features/port-forwards/forward-sheet';
import type { Change } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';
import { extraHosts } from './router';

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      const raw = answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(async () => {
  extraHosts.sections = [];
  await cleanup();
});

async function draw(
  data: FirewallData,
  onSubmit: (changes: Change[]) => Promise<string | undefined>,
  onClose = vi.fn(),
): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <ForwardSheet forward={undefined} data={data} onClose={onClose} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
}

test('empty fields aren’t marked wrong: Save is off and the footer says what’s still needed', async () => {
  const data = await loadFirewall();
  const screen = await draw(data, vi.fn());
  await expect.element(screen.getByText(/^Still needed: the device, a name and the internet port\./)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Open the port' })).toBeDisabled();
  expect(document.querySelectorAll('[aria-invalid="true"]')).toHaveLength(0);
});

test('a preset fills the name and ports; a bad port typed shows its error', async () => {
  const data = await loadFirewall();
  const screen = await draw(data, vi.fn());
  await screen.getByRole('button', { name: 'Minecraft', exact: true }).click();
  await expect.element(screen.getByRole('textbox', { name: 'Name' })).toHaveValue('Minecraft');
  await expect.element(screen.getByRole('textbox', { name: 'Internet port' })).toHaveValue('25565');
  await expect.element(screen.getByRole('textbox', { name: 'Device port' })).toHaveValue('25565');
  // the device's port follows the internet port while they're the same
  await screen.getByRole('textbox', { name: 'Internet port' }).fill('70000');
  await expect.element(screen.getByRole('textbox', { name: 'Device port' })).toHaveValue('70000');
  await expect.element(screen.getByText('A port (1–65535) or a range like 8000-8010.').first()).toBeVisible();
});

async function fillIn(screen: Awaited<ReturnType<typeof draw>>): Promise<void> {
  await screen.getByRole('button', { name: 'Minecraft', exact: true }).click();
  await screen.getByRole('button', { name: 'Type an address instead' }).click();
  await screen.getByRole('textbox', { name: 'Device' }).fill('192.168.1.20');
  await expect.element(screen.getByRole('button', { name: 'Open the port' })).toBeEnabled();
}

test('a save that fails keeps the sheet open with the failure', async () => {
  const data = await loadFirewall();
  const onClose = vi.fn();
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() =>
    Promise.resolve('The router is not responding'),
  );
  const screen = await draw(data, onSubmit, onClose);
  await fillIn(screen);
  await screen.getByRole('button', { name: 'Open the port' }).click();
  await expect.element(screen.getByText('The router is not responding')).toBeVisible();
  expect(onSubmit).toHaveBeenCalledTimes(1);
  const changes = onSubmit.mock.calls[0]?.[0];
  expect(changes?.[0]).toMatchObject({ op: 'add', config: 'firewall', type: 'redirect' });
  expect(onClose).not.toHaveBeenCalled();
});

test('studio-mac’s address free: “Keep” on, and saved with the forward', async () => {
  const data = await loadFirewall();
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(data, onSubmit);
  await fillIn(screen);
  await expect.element(screen.getByRole('switch', { name: 'Keep 192.168.1.20 for studio-mac' })).toBeChecked();
  await screen.getByRole('button', { name: 'Open the port' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  const dhcp = (onSubmit.mock.calls[0]?.[0] ?? []).filter((c) => c.config === 'dhcp');
  expect(dhcp).toEqual([
    {
      op: 'add',
      config: 'dhcp',
      type: 'host',
      values: { mac: 'aa:00:00:00:01:20', name: 'studio-mac', dns: '1', ip: '192.168.1.20' },
    },
  ]);
});

test('an address another device has reserved: no “Keep” for the one using it, the sheet says whose it is, nothing written to dhcp', async () => {
  extraHosts.sections = [['nas_fixed', { name: 'nas', mac: ['02:00:00:00:00:51'], ip: '192.168.1.20' }]];
  const data = await loadFirewall();
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(data, onSubmit);
  await fillIn(screen);
  await expect
    .element(screen.getByText('192.168.1.20 is the fixed address of nas, so it can’t be kept for studio-mac.'))
    .toBeVisible();
  expect(screen.getByRole('switch', { name: /^Keep / }).elements()).toHaveLength(0);
  await screen.getByRole('button', { name: 'Open the port' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect((onSubmit.mock.calls[0]?.[0] ?? []).filter((c) => c.config === 'dhcp')).toEqual([]);
});

/** The household with a forward in a section named `name`, to studio-mac unless told: nothing keeps its address. */
async function withForward(name: string, dest_ip = '192.168.1.20'): Promise<FirewallData> {
  const data = await loadFirewall();
  const values = { name: 'Game', src: 'wan', dest: 'lan', proto: 'tcpudp', src_dport: '3074', dest_ip };
  const sections = [...data.sections, section('redirect', name, values)];
  return { ...data, sections, cfg: parseFirewall(sections, data.milkflint) };
}

test('a forward that’s there: nothing to save until it’s edited, “Keep” only offered', async () => {
  const data = await withForward('game');
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const forward = data.cfg.redirects.at(-1);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <ForwardSheet forward={forward} data={data} onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
  const save = screen.getByRole('button', { name: 'Save', exact: true });
  await expect.element(screen.getByRole('switch', { name: 'Keep 192.168.1.20 for studio-mac' })).not.toBeChecked();
  await expect.element(save).toBeDisabled();
  await screen.getByRole('textbox', { name: 'Name' }).fill('Console');
  await save.click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect(onSubmit.mock.calls[0]?.[0]).toEqual([{ op: 'set', config: 'firewall', section: 'game', values: { name: 'Console' } }]);
});

test('another device chosen for a forward that’s there: “Keep” starts on for it, as for a new forward', async () => {
  const data = await withForward('game', '192.168.1.60');
  const screen = await renderWithProviders(
    <TooltipProvider>
      <ForwardSheet forward={data.cfg.redirects.at(-1)} data={data} onClose={vi.fn()} onSubmit={vi.fn()} />
    </TooltipProvider>,
  );
  const device = screen.getByRole('textbox', { name: 'Device' });
  await device.fill('192.168.1.20');
  await expect.element(screen.getByRole('switch', { name: 'Keep 192.168.1.20 for studio-mac' })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: 'Save', exact: true })).toBeEnabled();
  await device.fill('192.168.1.60');
  await expect.element(screen.getByRole('button', { name: 'Save', exact: true })).toBeDisabled();
});

test('a forward renamed by UCI while its sheet is open can’t be saved as a second one, and keeps what was typed', async () => {
  const before = await withForward('cfg0a1234');
  const forward = before.cfg.redirects.at(-1);
  const sheet = (data: FirewallData) => (
    <TooltipProvider>
      <ForwardSheet forward={forward} data={data} onClose={vi.fn()} onSubmit={vi.fn()} />
    </TooltipProvider>
  );
  const screen = await renderWithProviders(sheet(before));
  const name = screen.getByRole('textbox', { name: 'Name' });
  await name.fill('Console');
  const save = screen.getByRole('button', { name: 'Save', exact: true });
  await expect.element(save).toBeEnabled();
  await screen.rerender(sheet(await withForward('cfg09abcd')));
  await expect.element(save).toBeDisabled();
  await expect
    .element(screen.getByText('The firewall has changed since you opened this. Close it and open it again.'))
    .toBeVisible();
  await expect.element(name).toHaveValue('Console');
});

test('a save that goes through hands over the changes once', async () => {
  const data = await loadFirewall();
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await draw(data, onSubmit);
  await fillIn(screen);
  await screen.getByRole('button', { name: 'Open the port' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect(screen.getByText('The router is not responding').elements()).toHaveLength(0);
});
