// The traffic rule sheet against the pretend router's busy household: a new
// rule opening every port is held back, a service preset fills it in, and a
// save that fails keeps the sheet open with the failure while one that goes
// through hands over the changes.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { loadFirewall } from '@/features/firewall/api';
import { RuleSheet } from '@/features/firewall/rule-sheet';
import type { Change } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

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
  await cleanup();
});

type Submit = (changes: Change[]) => Promise<string | undefined>;

async function draw(onSubmit: Submit): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  const data = await loadFirewall();
  return renderWithProviders(
    <TooltipProvider>
      <RuleSheet rule={undefined} preset={undefined} data={data} onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
}

test('a new rule that would open every port is held back until it names ports', async () => {
  const screen = await draw(vi.fn<Submit>());
  await screen.getByRole('textbox', { name: 'Name' }).fill('Allow-x');
  await expect.element(screen.getByText('Saving this opens every port')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save rule' })).toBeDisabled();
  await screen.getByRole('button', { name: 'WireGuard' }).click();
  await expect.element(screen.getByRole('textbox', { name: 'Name' })).toHaveValue('Allow-WireGuard');
  await expect.element(screen.getByRole('button', { name: 'Save rule' })).toBeEnabled();
});

test('a save that fails keeps the sheet open with the failure; the next one hands over the changes', async () => {
  const onSubmit = vi.fn<Submit>(() => Promise.resolve('The router is not responding'));
  const screen = await draw(onSubmit);
  await screen.getByRole('button', { name: 'WireGuard' }).click();
  await screen.getByRole('button', { name: 'Save rule' }).click();
  await expect.element(screen.getByText('The router is not responding')).toBeVisible();
  expect(onSubmit.mock.calls[0]?.[0][0]).toMatchObject({ op: 'add', config: 'firewall', type: 'rule' });
  onSubmit.mockImplementation(() => Promise.resolve(undefined));
  await screen.getByRole('button', { name: 'Save rule' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(2);
  });
  await vi.waitFor(() => {
    expect(screen.getByText('The router is not responding').elements()).toHaveLength(0);
  });
});

test('Traffic, Action and Schedule keep edits across tabs and save a restricted WireGuard rule', async () => {
  const onSubmit = vi.fn<Submit>(() => Promise.resolve(undefined));
  const screen = await draw(onSubmit);
  const tab = (name: string) => screen.getByRole('tab', { name, exact: true });
  await expect.element(tab('Traffic has a problem')).toHaveAttribute('aria-selected', 'true');
  await expect.element(tab('Traffic has a problem')).toHaveAccessibleDescription('TCP and UDP');
  await screen.getByRole('button', { name: 'WireGuard' }).click();
  await expect.element(tab('Traffic')).toHaveAccessibleDescription('UDP · 51820');
  await expect.element(tab('Schedule')).toHaveAccessibleDescription('Always');
  await tab('Traffic').click();
  await userEvent.keyboard('{ArrowRight}');
  await expect.element(tab('Action')).toHaveFocus();
  await screen.getByRole('radio', { name: 'reject' }).click();
  await expect.element(tab('Action')).toHaveAccessibleDescription(/reject/i);
  await tab('Schedule').click();
  await screen.getByRole('radio', { name: 'At set times' }).click();
  const schedule = screen.getByRole('tabpanel', { name: 'Schedule' });
  await schedule.getByLabelText('From', { exact: true }).fill('06:30');
  await expect.element(schedule.getByText('By the router’s clock.', { exact: true })).toBeVisible();
  await schedule.getByLabelText('From', { exact: true }).fill('21:15');
  await schedule.getByLabelText('Until', { exact: true }).fill('06:45');
  await expect.element(schedule.getByText(/midnight to 06:45 and from 21:15 to midnight/)).toBeVisible();
  const days = screen.getByRole('group', { name: 'Days' });
  await days.getByRole('button', { name: 'Sat' }).click();
  await days.getByRole('button', { name: 'Sun' }).click();
  await expect.element(tab('Schedule')).toHaveAccessibleDescription('21:15–06:45');
  await expect.element(schedule.getByRole('figure', { name: '21:15–06:45, Mon–Fri' })).toBeVisible();
  await tab('Traffic').click();
  await expect.element(screen.getByRole('textbox', { name: 'Name' })).toHaveValue('Allow-WireGuard');
  await tab('Action').click();
  await expect.element(screen.getByRole('radio', { name: 'reject' })).toBeChecked();
  await tab('Schedule').click();
  await expect.element(days.getByRole('button', { name: 'Sat' })).toHaveAttribute('aria-pressed', 'false');
  await screen.getByRole('button', { name: 'Save rule' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect(onSubmit.mock.calls[0]?.[0][0]).toMatchObject({
    op: 'add',
    config: 'firewall',
    type: 'rule',
    values: {
      proto: ['udp'],
      src: 'wan',
      dest_port: ['51820'],
      target: 'REJECT',
      weekdays: 'Mon Tue Wed Thu Fri',
      start_time: '21:15:00',
      stop_time: '06:45:00',
    },
  });
});

test('the phone editor keeps all seven days on one line and shortcuts only change the selected days', async ({
  onTestFinished,
}) => {
  await page.viewport(320, 740);
  onTestFinished(() => page.viewport(1400, 1000));
  const save = vi.fn<Submit>(() => Promise.resolve(undefined));
  const screen = await draw(save);
  await screen.getByRole('button', { name: 'OpenVPN' }).click();
  await screen.getByRole('tab', { name: 'Traffic' }).click();
  await userEvent.keyboard('{End}');
  const schedule = screen.getByRole('tabpanel', { name: 'Schedule' });
  await expect.element(screen.getByRole('tab', { name: 'Schedule' })).toHaveFocus();
  await expect.element(schedule.getByRole('figure', { name: /all day, every day/i })).toBeVisible();
  await schedule.getByRole('radio', { name: 'At set times' }).click();
  await schedule.getByLabelText('From', { exact: true }).fill('08:30');
  await schedule.getByLabelText('Until', { exact: true }).fill('17:30');
  const days = schedule.getByRole('group', { name: 'Days' });
  const buttons = days.getByRole('button').elements();
  expect(buttons).toHaveLength(7);
  expect(new Set(buttons.map((b) => b.getBoundingClientRect().top)).size).toBe(1);
  const selected = () => buttons.filter((b) => b.getAttribute('aria-pressed') === 'true').map((b) => b.textContent);
  await schedule.getByRole('button', { name: /^weekends$/i }).click();
  expect(selected()).toEqual(['Sat', 'Sun']);
  await expect.element(schedule.getByRole('figure', { name: '08:30–17:30, weekends' })).toBeVisible();
  await schedule.getByRole('button', { name: /^every day$/i }).click();
  expect(selected()).toHaveLength(7);
  await schedule.getByRole('button', { name: 'Mon–Fri', exact: true }).click();
  expect(selected()).toEqual(['Mon', 'Tue', 'Wed', 'Thu', 'Fri']);
  await days.getByRole('button', { name: 'Wed' }).click();
  await expect.element(schedule.getByRole('figure', { name: '08:30–17:30, Mon, Tue, Thu, Fri' })).toBeVisible();
  await expect.element(screen.getByRole('tab', { name: 'Traffic' })).toHaveAccessibleDescription('UDP · 1194');
  expect(save).not.toHaveBeenCalled();
  await screen.getByRole('button', { name: 'Save rule' }).click();
  await expect
    .poll(() => save.mock.calls[0]?.[0][0])
    .toMatchObject({
      op: 'add',
      values: {
        start_time: '08:30:00',
        stop_time: '17:30:00',
        weekdays: 'Mon Tue Thu Fri',
        dest_port: ['1194'],
        target: 'ACCEPT',
      },
    });
});

test('changing tabs resets the scroll position and exposes the disabled state without changing the target', async () => {
  const screen = await draw(vi.fn<Submit>());
  await screen.getByRole('button', { name: 'WireGuard' }).click();
  const action = screen.getByRole('tab', { name: 'Action' });
  const copy = screen.getByRole('button', { name: 'Copy', exact: true });
  copy.element().scrollIntoView({ block: 'start' });
  await action.click();
  const heading = screen.getByRole('heading', { name: /What it does/ });
  await expect
    .poll(() => heading.element().getBoundingClientRect().top)
    .toBeGreaterThan(action.element().getBoundingClientRect().bottom);
  const enabled = screen.getByRole('switch', { name: /Rule on/ });
  await screen.getByRole('radio', { name: 'drop' }).click();
  await expect.element(action).toHaveAccessibleDescription(/drop/i);
  await enabled.click();
  await expect.element(action).toHaveAccessibleDescription('Off');
  await expect.element(screen.getByRole('radio', { name: 'drop' })).toBeChecked();
  await enabled.click();
  await expect.element(action).toHaveAccessibleDescription(/drop/i);
});

test('the actual internet zone supplies service presets when the WAN zone was renamed', async () => {
  const data = await loadFirewall();
  const wan = data.cfg.zones.find((z) => z.name === 'wan');
  if (wan === undefined) throw new Error('no internet zone');
  const cfg = { ...data.cfg, zones: data.cfg.zones.map((z) => (z === wan ? { ...z, name: 'uplink', networks: ['wan'] } : z)) };
  const onSubmit = vi.fn<Submit>(() => Promise.resolve(undefined));
  const screen = await renderWithProviders(
    <TooltipProvider>
      <RuleSheet rule={undefined} preset={undefined} data={{ ...data, cfg }} onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
  await screen.getByRole('button', { name: 'OpenVPN' }).click();
  await screen.getByRole('button', { name: 'Save rule' }).click();
  await vi.waitFor(() => {
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
  expect(onSubmit.mock.calls[0]?.[0][0]).toMatchObject({
    op: 'add',
    config: 'firewall',
    type: 'rule',
    values: { src: 'uplink', proto: ['udp'], dest_port: ['1194'] },
  });
});

test('an invalid schedule stays marked when switching tabs and cannot be submitted', async () => {
  const save = vi.fn<Submit>();
  const screen = await draw(save);
  await screen.getByRole('button', { name: 'Tailscale' }).click();
  await screen.getByRole('tab', { name: 'Schedule' }).click();
  await screen.getByRole('radio', { name: 'At set times' }).click();
  for (const name of ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'])
    await screen.getByRole('group', { name: 'Days' }).getByRole('button', { name }).click();
  await expect.element(screen.getByText('At least one day.')).toBeVisible();
  await expect.element(screen.getByRole('tab', { name: 'Schedule has a problem' })).toHaveAccessibleDescription('At set times');
  await expect.element(screen.getByRole('figure', { name: 'At set times' })).toBeVisible();
  await screen.getByRole('tab', { name: 'Action' }).click();
  await expect.element(screen.getByRole('tab', { name: 'Schedule has a problem' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save rule' })).toBeDisabled();
  expect(save).not.toHaveBeenCalled();
  await screen.getByRole('tab', { name: 'Schedule has a problem' }).click();
  await screen.getByRole('radio', { name: 'Always' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save rule' })).toBeEnabled();
});
