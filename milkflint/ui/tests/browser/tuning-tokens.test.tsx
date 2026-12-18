import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { TuningPage } from '@/features/tuning/page';
import { tuningQueries } from '@/features/tuning/queries';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { applied, section } from '../uci-fixture';
import { renderWithProviders } from './render';

interface TestRouter {
  config: Record<string, Uci.Section[]>;
  loaded: boolean | null;
  changes: Uci.Change[];
  wed: { wanted: boolean; loaded: boolean; active: boolean };
}

const router = vi.hoisted((): TestRouter => ({
  config: {},
  loaded: false,
  changes: [],
  wed: { wanted: false, loaded: false, active: false },
}));

vi.mock('@/hooks/use-network-live', () => ({ useNetworkLive: () => ({ data: undefined }) }));
vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  getConfig: (name: string) => Promise.resolve(router.config[name] ?? []),
  applyChanges: (changes: Uci.Change[]) => {
    router.changes = changes;
    router.config = applied(router.config, changes);
    return Promise.resolve({ nothingChanged: false });
  },
}));
vi.mock('@/lib/ubus', async (importOriginal) => ({
  ...(await importOriginal<typeof Ubus>()),
  call: (_object: string, _method: string, _params: unknown, schema: { parse: (data: unknown) => unknown }) =>
    Promise.resolve(
      schema.parse({
        radios: [],
        steering: { cpus: 4, ethernet: [], wifi: [], rps: [] },
        knobs: { rx_delay: 80, cake_ecn: null, cake_loaded: false, wifi_retries: 15, wifi_indexed_tokens: router.loaded },
        wed: router.wed,
      }),
    ),
}));

beforeEach(() => {
  router.loaded = false;
  router.changes = [];
  router.wed = { wanted: false, loaded: false, active: false };
  router.config = {
    milkflint: [section('wifi', 'wifi', { indexed_tokens: '0', tx_segments: '1' })],
    firewall: [section('defaults', 'cfg01', { flow_offloading: '1' })],
  };
});

afterEach(async () => {
  await cleanup();
});

function renderTuning(): ReturnType<typeof renderWithProviders> {
  return renderWithProviders(
    <TooltipProvider>
      <TuningPage />
    </TooltipProvider>,
  );
}

test('Restore defaults clears a lone token opt-out and explains when the running driver will change', async () => {
  const screen = await renderTuning();
  const restore = screen.getByRole('button', { name: 'Restore defaults' });
  await expect.element(restore).toBeEnabled();
  await restore.click();
  const dialog = page.getByRole('dialog');
  await expect.element(dialog.getByText(/On at the next router restart/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Restore defaults' }).click();
  const notice = screen.getByText(/applies the indexed TX token setting/);
  await expect.element(notice).toBeVisible();
  expect(router.changes).toEqual([{ op: 'unset', config: 'milkflint', section: 'wifi', options: ['indexed_tokens'] }]);
  await expect.element(restore).toBeDisabled();
  await expect.element(screen.getByRole('button', { name: 'Restart the router' })).toBeVisible();
  router.loaded = true;
  await screen.client.invalidateQueries({ queryKey: tuningQueries.status().queryKey });
  await expect.element(notice).not.toBeInTheDocument();
});

test('the expert switch opts out, and reverting a draft does not request a restart', async () => {
  router.config['milkflint'] = [section('wifi', 'wifi', { tx_segments: '1' })];
  router.loaded = true;
  const screen = await renderTuning();
  await screen.getByRole('button', { name: 'Show expert options' }).click();
  const toggle = screen.getByRole('switch', { name: 'Indexed Wi-Fi TX tokens' });
  const restart = screen.getByRole('button', { name: 'Restart the router' });
  await expect.element(toggle).toBeChecked();
  await toggle.click();
  await expect.element(screen.getByText('Changed: Indexed Wi-Fi TX tokens.')).toBeVisible();
  await expect.element(restart).not.toBeInTheDocument();
  await toggle.click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).not.toBeInTheDocument();
  await toggle.click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(restart).toBeVisible();
  expect(router.changes).toEqual([{ op: 'set', config: 'milkflint', section: 'wifi', values: { indexed_tokens: '0' } }]);
});

test('a saved opt-out can be cleared with WED active without asking for a restart', async () => {
  router.config['milkflint'] = [section('wifi', 'wifi', { wed: '1', indexed_tokens: '0' })];
  router.config['firewall'] = [section('defaults', 'cfg01', { flow_offloading: '1', flow_offloading_hw: '1' })];
  router.wed = { wanted: true, loaded: true, active: true };
  const screen = await renderTuning();
  await screen.getByRole('button', { name: 'Show expert options' }).click();
  const toggle = screen.getByRole('switch', { name: 'Indexed Wi-Fi TX tokens' });
  await expect.element(toggle).not.toBeChecked();
  await expect.element(screen.getByText('Off while WED is active')).toBeVisible();
  await toggle.click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).not.toBeInTheDocument();
  expect(router.changes).toEqual([{ op: 'unset', config: 'milkflint', section: 'wifi', options: ['indexed_tokens'] }]);
  await expect.element(screen.getByRole('button', { name: 'Restart the router' })).not.toBeInTheDocument();
});

test('while WED is being turned off only its own restart notice is shown', async () => {
  router.wed = { wanted: false, loaded: true, active: true };
  router.loaded = true;
  const screen = await renderTuning();
  await expect.element(screen.getByText(/lets go of WED/)).toBeVisible();
  await expect.element(screen.getByText(/applies the indexed TX token setting/)).not.toBeInTheDocument();
  await expect.element(screen.getByRole('button', { name: 'Restart the router' })).toBeVisible();
});

test('missing module status cannot imply a pending token restart', async () => {
  router.loaded = null;
  const screen = await renderTuning();
  await screen.getByRole('button', { name: 'Show expert options' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Indexed Wi-Fi TX tokens' })).not.toBeChecked();
  await expect.element(screen.getByText('Token setting at driver load')).not.toBeInTheDocument();
  await expect.element(screen.getByRole('button', { name: 'Restart the router' })).not.toBeInTheDocument();
});
