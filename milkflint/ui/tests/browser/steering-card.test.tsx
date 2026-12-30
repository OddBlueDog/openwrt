// Performance Tuning's packet steering card in a real browser: what
// Automatic uses on a PPPoE line and on another one, and the warning when
// RSS is chosen on a PPPoE line, whose packets RSS can't spread.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { RestoreDialog } from '@/features/tuning/dialogs';
import { SteeringCard } from '@/features/tuning/essentials';
import { CpuCard } from '@/features/tuning/expert';
import { defaults, type Steering, type TuningData } from '@/features/tuning/model';
import type { NetworkLive } from '@/hooks/use-network-live';
import { renderWithProviders } from './render';

afterEach(async () => {
  await cleanup();
});

// a router with the four rings, RSS spreading (as the GL-MT6000 has it)
const live: NetworkLive = {
  cpus: [],
  rss: { table: [0, 43, 43, 42], hash: 'toeplitz', spreading: true },
  rings: [],
  send: undefined,
  ethSoftirq: true,
  wifi: { irqs: [], cpus: [], load: undefined, threads: 0 },
  rps: [],
  threads: [],
  queues: [],
  qdiscs: [],
  rates: new Map(),
};

function data(steering: Steering, pppoe: boolean): TuningData {
  return {
    form: { ...defaults, steering },
    milkflint: [],
    globals: 'globals',
    packetSteering: undefined,
    firewall: undefined,
    sqm: undefined,
    wed: { milkflint: [], sqm: [], firewall: [] },
    accessPoint: false,
    extraPasswords: false,
    pppoe,
  };
}

async function card(steering: Steering, pppoe: boolean): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <SteeringCard form={{ ...defaults, steering }} data={data(steering, pppoe)} live={live} set={() => undefined} />
    </TooltipProvider>,
  );
}

test('Automatic on a PPPoE line uses RPS, says why, and that each CPU gets its own Smart Queue queue', async () => {
  const screen = await card('auto', true);
  await expect.element(screen.getByText('Automatic (default)')).toBeVisible();
  await expect
    .element(
      screen.getByText(
        'RPS, as your internet connection is PPPoE, which the hardware’s RSS can’t spread: CPU 0 receives every download and packet steering spreads the connections over CPUs 1–3, each with its own Smart Queue queue when multi-queue is on',
      ),
    )
    .toBeVisible();
});

test('Automatic on another line uses RSS', async () => {
  const screen = await card('auto', false);
  await expect.element(screen.getByText('RSS', { exact: true })).toBeVisible();
});

test('the CPU card with RSS: hardware LAN hashing is off, and the switches older versions had are gone', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <CpuCard form={defaults} saved={defaults} status={undefined} rss set={vi.fn()} />
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('switch', { name: 'Let RSS spread what the LAN ports receive' })).not.toBeChecked();
  for (const gone of [
    'Spread what the LAN ports receive',
    'Wi-Fi threads on every CPU',
    'Internet receive threads first',
    'Group what the LAN ports receive in one pass',
  ])
    expect(screen.getByText(gone, { exact: true }).query(), gone).toBeNull();
});

test('Priority: Wi-Fi by default, with what it does; Ethernet is one choice away', async () => {
  const set = vi.fn();
  const screen = await renderWithProviders(
    <TooltipProvider>
      <SteeringCard form={defaults} data={data('auto', false)} live={live} set={set} />
    </TooltipProvider>,
  );
  const priority = screen.getByRole('combobox', { name: 'Priority' });
  await expect.element(priority).toHaveTextContent('Wi-Fi (default)');
  await expect.element(screen.getByText(/^The Wi-Fi driver may use every CPU/)).toBeVisible();
  // Radix's Select opens by keyboard
  const button = priority.element() as HTMLElement;
  button.focus();
  await expect.element(priority).toHaveFocus();
  await userEvent.keyboard('{Enter}');
  // (once open, it hides the rest of the page, this button too, from roles)
  await vi.waitFor(() => {
    expect(button.getAttribute('aria-expanded')).toBe('true');
  });
  await page.getByRole('option', { name: 'Ethernet' }).click();
  expect(set).toHaveBeenCalledWith('priority', 'ethernet');
});

test('Priority set to Ethernet says what that does, and why gives the options and speeds', async () => {
  const saved = data('auto', false);
  saved.sqm = {
    section: 'eth1',
    multiQueue: true,
    multiQueueAuto: true,
    priority: 'ethernet',
    download: 800_000,
    iqdiscOpts: 'nat',
    targetMs: 5,
  };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <SteeringCard form={{ ...defaults, priority: 'ethernet' }} data={saved} live={live} set={() => undefined} />
    </TooltipProvider>,
  );
  const hint = screen.getByText(/^The Wi-Fi driver keeps off CPU 0/);
  await expect.element(hint).toBeVisible();
  await hint.getByRole('button', { name: 'Why?' }).click();
  await expect.element(page.getByText('milkflint.steering.priority')).toBeVisible();
  await expect.element(page.getByText('sqm.eth1.use_mq')).toBeVisible();
  await expect
    .element(page.getByText(/With Ethernet, multi-queue starts at 600 Mbit\/s and grouped packets are kept whole from 1 Gbit\/s/))
    .toBeVisible();
});

test('Restore defaults shows that Priority goes back to Wi-Fi', async () => {
  const saved = data('auto', false);
  saved.form.priority = 'ethernet';
  await renderWithProviders(
    <RestoreDialog open data={saved} dirty={false} onCancel={() => undefined} onRestore={() => undefined} />,
  );
  const row = page.getByRole('listitem').filter({ hasText: /^Priority: Wi-Fi/ });
  await expect.element(row.getByText('now Ethernet')).toBeVisible();
});

test('RSS chosen on a PPPoE line: a warning that it spreads nothing, and what Automatic does', async () => {
  const screen = await card('rss', true);
  await expect.element(screen.getByText(/Your internet connection is PPPoE, which RSS can’t spread/)).toBeVisible();
  expect(screen.getByText('Automatic uses').query()).toBeNull();
});

test('RSS chosen on another line, or RPS on PPPoE: no warning', async () => {
  for (const [steering, pppoe] of [
    ['rss', false],
    ['rps', true],
  ] as const) {
    const screen = await card(steering, pppoe);
    expect(screen.getByText(/which RSS can’t spread/).query()).toBeNull();
    await cleanup();
  }
});
