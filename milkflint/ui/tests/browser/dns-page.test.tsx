import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DnsPage } from '@/features/dns/page';
import * as uci from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { applied, section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/lib/api/uci', { spy: true });
vi.mock('@/lib/ubus', { spy: true });

afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
});

test('a dotted local domain can be saved and appears in the refreshed DNS summary', async () => {
  let configs: Record<string, uci.Section[]> = {
    dhcp: [section('dnsmasq', 'cfg01', { domain: 'lan', local: '/lan/' })],
  };
  vi.mocked(call).mockRejectedValue(new Error('Status unavailable'));
  vi.mocked(uci.getConfig).mockImplementation((config) => Promise.resolve(configs[config] ?? []));
  vi.mocked(uci.applyChanges).mockImplementation((changes) => {
    configs = applied(configs, changes);
    return Promise.resolve({ nothingChanged: false });
  });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <DnsPage />
    </TooltipProvider>,
  );
  await screen.getByRole('button', { name: 'More settings' }).click();
  const domain = screen.getByRole('textbox', { name: 'Local domain' });
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await domain.fill('home..arpa');
  await expect.element(save).toBeDisabled();
  await domain.fill('home.arpa');
  await expect.element(save).toBeEnabled();
  await save.click();
  const summary = screen.getByRole('region', { name: 'DNS now' });
  await expect.element(summary.getByText(/name\.home\.arpa/)).toBeVisible();
  await expect.element(domain).toHaveValue('home.arpa');
});
