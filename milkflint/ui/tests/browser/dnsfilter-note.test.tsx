// Home's warning about Filtered Milk (the DNS filter): none while it filters, is off or is
// starting; a warning with its sentence and the page's link when it stopped
// after failing three times, isn't answering, or waits for AdGuard Home.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Api from '@/features/dnsfilter/api';
import { DnsFilterNote } from '@/features/dnsfilter/dashboard-note';
import { renderWithProviders } from './render';

const answer: { status: Api.DnsFilterStatus | undefined } = vi.hoisted(() => ({ status: undefined }));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  return { ...real, getStatus: () => Promise.resolve(answer.status) };
});

const status = (state: string, enabled = true): Api.DnsFilterStatus => ({
  installed: true,
  enabled,
  mode: 'block',
  fallback: 'open',
  state: { state, redirect: state === 'filtering', index: null, ends: 0 },
  front: null,
  update: null,
  adguardhome: false,
  access_point: false,
  memory: { lists: 2, unknown: 0, needed_kb: 9000, available_kb: 500_000, reserve_kb: 50_000, ok: true },
});

afterEach(async () => {
  await cleanup();
});

test('a filter that stopped after failing three times: a warning with its page', async () => {
  answer.status = status('crash-loop');
  const screen = await renderWithProviders(<DnsFilterNote />);
  await expect.element(screen.getByText('Filtered Milk: stopped after it failed three times')).toBeVisible();
  await expect.element(screen.getByRole('link', { name: 'Filtered Milk page' })).toBeVisible();
});

test('filtering, or off: nothing', async () => {
  answer.status = status('filtering');
  const screen = await renderWithProviders(
    <div data-testid="home">
      <DnsFilterNote />
    </div>,
  );
  await expect.element(screen.getByTestId('home')).toBeEmptyDOMElement();
  answer.status = status('crash-loop', false);
  const off = await renderWithProviders(
    <div data-testid="off">
      <DnsFilterNote />
    </div>,
  );
  await expect.element(off.getByTestId('off')).toBeEmptyDOMElement();
});

test('access point mode: stopped on purpose, its state gone: nothing', async () => {
  answer.status = { ...status('down'), state: null, access_point: true };
  const screen = await renderWithProviders(
    <div data-testid="ap">
      <DnsFilterNote />
    </div>,
  );
  // its status read: the same, not in access point mode, warns
  await expect.poll(() => screen.client.getQueryData(['dnsfilter', 'status'])).toBeDefined();
  await expect.element(screen.getByTestId('ap')).toBeEmptyDOMElement();
  answer.status = { ...status('down'), state: null };
  const router = await renderWithProviders(<DnsFilterNote />);
  await expect.element(router.getByText('Filtered Milk: not answering')).toBeVisible();
});
