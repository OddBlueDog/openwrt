// Filtered Milk's card of who gets what: each home network with its choice,
// the groups and devices with their own, and a network's choice saved from
// its sheet, with a warning before anything goes unfiltered.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { ChoicesCard } from '@/features/dnsfilter/choices-card';
import { parseFirewall } from '@/features/firewall/model';
import { everyone, type Household } from '@/features/dnsfilter/who';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const applied: Uci.Change[][] = vi.hoisted(() => []);

vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  applyChanges: (changes: readonly Uci.Change[]) => {
    applied.push([...changes]);
    return Promise.resolve({ nothingChanged: false });
  },
}));

// the apps the router can block
vi.mock('@/lib/ubus', async (importOriginal) => ({
  ...(await importOriginal<typeof Ubus>()),
  call: (_object: string, _method: string, _params: unknown, schema: { parse: (v: unknown) => unknown }) =>
    Promise.resolve(schema.parse({ apps: [{ id: 'tiktok', name: 'TikTok', category: 'social' }] })),
}));

afterEach(async () => {
  await cleanup();
});

const household: Household = { networks: ['lan', 'guest'], devices: [{ mac: '02:00:00:00:00:01', name: 'tablet' }] };

const milkflint: Uci.Section[] = [
  {
    '.type': 'person',
    '.name': 'devctl_kid1',
    name: 'Kids',
    device: ['02:00:00:00:00:01'],
    safesearch: '1',
  },
];

test('each network and everyone with a choice, and a network’s choice saved', async () => {
  const screen = await renderWithProviders(
    <ChoicesCard household={household} milkflint={milkflint} who={everyone(milkflint, household.devices)} />,
  );
  // by the names the other pages give them
  await expect.element(screen.getByText('Everyone on Main network')).toBeVisible();
  await expect.element(screen.getByText('Everyone on Guests')).toBeVisible();
  await expect.element(screen.getByText('Kids', { exact: true })).toBeVisible();
  await expect
    .element(screen.getByRole('link', { name: 'Change filtering for Kids' }))
    .toHaveAttribute('href', expect.stringContaining('device-control/devctl_kid1'));

  await screen.getByRole('button', { name: 'Change filtering for Everyone on Guests' }).click();
  await screen.getByRole('radio', { name: 'Unfiltered' }).click();
  await expect.element(screen.getByText('Nothing is blocked, not even malware and phishing sites.')).toBeVisible();
  // nothing is added to nothing
  await expect.element(screen.getByRole('switch', { name: 'Gambling' })).not.toBeInTheDocument();
  await screen.getByRole('radio', { name: 'Security lists only' }).click();
  await screen.getByRole('switch', { name: 'Adult sites' }).click();
  await screen.getByRole('button', { name: 'Save' }).click();

  await expect
    .poll(() => applied)
    .toEqual([
      [
        {
          op: 'add',
          config: 'milkflint',
          type: 'dnsfilter_network',
          name: 'net_guest',
          values: { network: 'guest', dns_mode: 'security', dns_list: ['hagezi-nsfw'] },
        },
      ],
    ]);
  await expect.element(screen.getByRole('radio', { name: 'Unfiltered' })).not.toBeInTheDocument();
});

test('one tap leaves a device with no choice of its own only the security lists', async () => {
  applied.length = 0;
  const two: Household = {
    networks: ['lan'],
    devices: [...household.devices, { mac: '02:00:00:00:00:07', name: 'Television' }],
    firewall: { cfg: parseFirewall([], []), sections: [] },
  };
  const screen = await renderWithProviders(
    <ChoicesCard household={two} milkflint={milkflint} who={everyone(milkflint, two.devices)} />,
  );
  const action = screen.getByRole('button', { name: 'Skip ad lists' });
  await expect.element(action).toBeDisabled();
  await screen.getByRole('combobox', { name: 'Skip ad lists for a device' }).click();
  // the one already in a group is changed there instead
  await expect.element(screen.getByRole('option', { name: 'tablet' })).not.toBeInTheDocument();
  await screen.getByRole('option', { name: 'Television' }).click();
  await action.click();

  await expect
    .poll(() => applied[0]?.find((c) => c.op === 'add' && c.config === 'milkflint'))
    .toMatchObject({ type: 'person', values: { device: ['02:00:00:00:00:07'], dns_mode: 'security' } });
});

test('apps blocked for a whole network are saved from its sheet', async () => {
  applied.length = 0;
  const screen = await renderWithProviders(
    <ChoicesCard household={household} milkflint={milkflint} who={everyone(milkflint, household.devices)} />,
  );
  await screen.getByRole('button', { name: 'Change filtering for Everyone on Main network' }).click();
  await expect.element(screen.getByText('App blocks aren’t foolproof')).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Block apps' }).click();
  await expect.element(screen.getByText('App blocks aren’t foolproof')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
  await screen.getByRole('checkbox', { name: 'TikTok' }).click();
  await screen.getByRole('button', { name: 'Save' }).click();
  await expect
    .poll(() => applied)
    .toEqual([
      [
        {
          op: 'add',
          config: 'milkflint',
          type: 'devctl_apps',
          name: 'net_lan_a1',
          values: { target: 'net_lan', app: ['tiktok'] },
        },
      ],
    ]);
});
