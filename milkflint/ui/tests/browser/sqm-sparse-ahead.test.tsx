// Smart Queue's Advanced sheet, sch_cake's and ifb's own settings. sparse_ahead's list has
// Custom…, which shows a figure to type. Custom stays picked while the figure
// is typed, through one the list has (100 on the way to 1000); a figure out of
// range is marked and Save stays off; a preset picked after it hides the box.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { advancedData } from '@/features/sqm/advanced';
import { AdvancedSheet } from '@/features/sqm/advanced-sheet';
import type { Change } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { section } from '../uci-fixture';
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

const queue = section('queue', 'wan', {
  enabled: '1',
  interface: 'eth1',
  download: '800000',
  upload: '60000',
  qdisc: 'cake',
  script: 'piece_of_cake.qos',
});

const LABEL = 'Let a new flow’s first packets go ahead of the shaper';

test('Custom… stays picked while a figure is typed, through one the list has, and saves it', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AdvancedSheet data={advancedData(queue, [], false, 'eth1')} onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
  const pick = screen.getByRole('combobox', { name: LABEL });
  await expect.element(pick).toHaveTextContent('Off (default)');
  await pick.click();
  await screen.getByRole('option', { name: 'Custom…' }).click();
  const figure = screen.getByRole('textbox', { name: 'Microseconds ahead' });
  await expect.element(figure).toBeVisible();
  // 100 is in the list: Custom stays, so the 0s after it can be typed
  await figure.click();
  await userEvent.keyboard('100');
  await expect.element(pick).toHaveTextContent('Custom…');
  await userEvent.keyboard('0');
  await expect.element(figure).toHaveValue('1000');
  await expect.element(figure).toHaveAttribute('aria-invalid', 'false');
  // over the most: marked, and Save stays off
  await userEvent.keyboard('0');
  await expect.element(figure).toHaveAttribute('aria-invalid', 'true');
  await expect.element(screen.getByText('Microseconds, 1 to 1000.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: /Save/ })).toBeDisabled();
  await figure.fill('750');
  await expect.element(figure).toHaveValue('750');
  await screen.getByRole('button', { name: /Save/ }).click();
  await expect.poll(() => onSubmit.mock.calls.length).toBe(1);
  expect(onSubmit.mock.calls[0]?.[0]).toEqual([
    { op: 'add', config: 'milkflint', type: 'cake', name: 'cake', values: { sparse_ahead: '750' } },
  ]);
});

test('one saved by hand opens on Custom… with its figure; a preset picked hides the box', async () => {
  const cake = section('cake', 'cake', { sparse_ahead: '750' });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AdvancedSheet data={advancedData(queue, [cake], false, 'eth1')} onClose={vi.fn()} onSubmit={vi.fn()} />
    </TooltipProvider>,
  );
  const pick = screen.getByRole('combobox', { name: LABEL });
  await expect.element(pick).toHaveTextContent('Custom…');
  await expect.element(screen.getByRole('textbox', { name: 'Microseconds ahead' })).toHaveValue('750');
  await pick.click();
  await screen.getByRole('option', { name: 'Up to 250 µs ahead' }).click();
  await expect.element(pick).toHaveTextContent('Up to 250 µs ahead');
  expect(screen.getByRole('textbox', { name: 'Microseconds ahead' }).query()).toBeNull();
});

test('the batching delay: on the Queue tab, 0 µs, 300 µs or a figure, saved without restarting Smart Queue', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AdvancedSheet data={advancedData(queue, [], false, 'eth1')} tab="queue" onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
  const pick = screen.getByRole('combobox', { name: 'Batching delay' });
  await expect.element(pick).toHaveTextContent('0 µs (default)');
  await pick.click();
  await screen.getByRole('option', { name: 'Custom…' }).click();
  const figure = screen.getByRole('textbox', { name: 'Delay in microseconds' });
  await figure.fill('2000');
  await expect.element(screen.getByText('Microseconds, 1 to 1000.')).toBeVisible();
  // the tab with the problem is the Queue tab
  await expect.element(screen.getByRole('tab', { name: /Queue/ }).getByRole('img')).toBeVisible();
  await pick.click();
  await screen.getByRole('option', { name: '300 µs' }).click();
  expect(figure.query()).toBeNull();
  await expect.element(screen.getByText('milkflint.cake.wake_slack', { exact: false })).toBeVisible();
  expect(screen.getByText(/Smart Queue restarts/).elements()).toHaveLength(0);
  await screen.getByRole('button', { name: /Save/ }).click();
  await expect.poll(() => onSubmit.mock.calls.length).toBe(1);
  expect(onSubmit.mock.calls[0]?.[0]).toEqual([
    { op: 'add', config: 'milkflint', type: 'cake', name: 'cake', values: { wake_slack: '300' } },
  ]);
});

test('ifb’s hand-back: a switch on the Queue tab, on, saved off without restarting Smart Queue', async () => {
  const onSubmit = vi.fn<(changes: Change[]) => Promise<string | undefined>>(() => Promise.resolve(undefined));
  const screen = await renderWithProviders(
    <TooltipProvider>
      <AdvancedSheet data={advancedData(queue, [], false, 'eth1')} tab="queue" onClose={vi.fn()} onSubmit={onSubmit} />
    </TooltipProvider>,
  );
  const toggle = screen.getByRole('switch', { name: 'Hand what CAKE lets through straight back to the router' });
  await expect.element(toggle).toBeChecked();
  // with CAKE's settings, not an experiment
  const tab = screen.getByRole('tabpanel');
  await expect.element(tab.getByRole('switch', { name: /^Hand what CAKE/ })).toBeVisible();
  expect(tab.getByText('Experimental').elements()).toHaveLength(0);
  await toggle.click();
  await expect.element(screen.getByText('milkflint.cake.ifb_direct', { exact: false })).toBeVisible();
  expect(screen.getByText(/Smart Queue restarts/).elements()).toHaveLength(0);
  await screen.getByRole('button', { name: /Save/ }).click();
  await expect.poll(() => onSubmit.mock.calls.length).toBe(1);
  expect(onSubmit.mock.calls[0]?.[0]).toEqual([
    { op: 'add', config: 'milkflint', type: 'cake', name: 'cake', values: { ifb_direct: '0' } },
  ]);
});
