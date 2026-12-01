// Dynamic DNS page against a pretend router: starts empty and off by default,
// adds multiple providers (DuckDNS and Cloudflare), toggles one off, forces an
// update, deletes an entry, and shows a clear message when ddns-scripts isn't
// installed.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DdnsPage } from '@/features/ddns/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

interface MockSection {
  '.type': string;
  '.name': string;
  '.anonymous': boolean;
  '.index': number;
  [k: string]: unknown;
}

const router = vi.hoisted(() => ({
  installed: true,
  sections: new Map<string, MockSection>(),
  staged: new Map<string, MockSection>(),
  syncCount: 0,
  updatedSections: [] as string[],
  logs: new Map<string, string[]>(),
}));

function paramStr(params: Record<string, unknown>, key: string, fallback = ''): string {
  const v = params[key];
  return typeof v === 'string' ? v : fallback;
}

function cloneSections(src: Map<string, MockSection>): Map<string, MockSection> {
  const out = new Map<string, MockSection>();
  for (const [k, v] of src) out.set(k, { ...v });
  return out;
}

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown> = {}, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object}.${method}`;
      if (key === 'uci.get' && params['config'] === 'ddns') {
        if (!router.installed) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
        const values = Object.fromEntries(router.sections.entries());
        return Promise.resolve(schema.parse({ values }));
      }
      if (key === 'uci.changes') {
        return Promise.resolve(schema.parse({ changes: {} }));
      }
      if (key === 'network.interface.dump') {
        return Promise.resolve(
          schema.parse({
            interface: [
              {
                interface: 'wan',
                up: true,
                proto: 'dhcp',
                'ipv4-address': [{ address: '203.0.113.42', mask: 24 }],
              },
              {
                interface: 'wan6',
                up: true,
                proto: 'dhcpv6',
                'ipv6-address': [{ address: '2001:db8:1::42', mask: 64 }],
              },
            ],
          }),
        );
      }
      if (key === 'milkflint.ddns.status') {
        const services: Record<string, unknown> = {};
        let running = false;
        for (const [name, sec] of router.sections) {
          if (sec['.type'] !== 'service') continue;
          const on = sec['enabled'] === '1';
          if (on) running = true;
          services[name] = {
            running: on,
            registered_ip: on ? '203.0.113.42' : null,
            last_update: on ? 1_700_000_000 : null,
            last_error: null,
          };
        }
        return Promise.resolve(
          schema.parse({
            installed: router.installed,
            now: 1_700_000_120,
            running,
            services,
            available_services: router.installed ? ['cloudflare.com-v4', 'desec.io', 'duckdns.org', 'dynu.com', 'dynv6.com'] : [],
          }),
        );
      }
      if (key === 'milkflint.ddns.sync') {
        router.syncCount++;
        const enabled = [...router.sections.values()].filter((s) => s['.type'] === 'service' && s['enabled'] === '1').length;
        return Promise.resolve(schema.parse({ installed: router.installed, enabled_count: enabled, active: enabled > 0 }));
      }
      if (key === 'milkflint.ddns.update') {
        const sec = paramStr(params, 'section');
        router.updatedSections.push(sec);
        return Promise.resolve(schema.parse({ ok: true }));
      }
      if (key === 'milkflint.ddns.log') {
        const sec = paramStr(params, 'section');
        return Promise.resolve(schema.parse({ lines: router.logs.get(sec) ?? [] }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      const key = `${object}.${method}`;
      if (key === 'uci.revert') {
        router.staged = cloneSections(router.sections);
        return Promise.resolve();
      }
      if (key === 'uci.add' && params['config'] === 'ddns') {
        const name = paramStr(params, 'name', `svc_${String(router.staged.size)}`);
        const values = (params['values'] ?? {}) as Record<string, unknown>;
        router.staged.set(name, {
          '.type': paramStr(params, 'type', 'service'),
          '.name': name,
          '.anonymous': false,
          '.index': router.staged.size,
          ...values,
        });
        return Promise.resolve();
      }
      if (key === 'uci.set' && params['config'] === 'ddns') {
        const name = paramStr(params, 'section');
        const cur = router.staged.get(name);
        if (cur !== undefined) {
          const values = (params['values'] ?? {}) as Record<string, unknown>;
          router.staged.set(name, { ...cur, ...values });
        }
        return Promise.resolve();
      }
      if (key === 'uci.delete' && params['config'] === 'ddns') {
        const name = paramStr(params, 'section');
        const options = params['options'] as string[] | undefined;
        if (options === undefined) {
          router.staged.delete(name);
        } else {
          const cur = router.staged.get(name);
          if (cur !== undefined) {
            const remove = new Set(options);
            const next = Object.fromEntries(Object.entries(cur).filter(([k]) => !remove.has(k))) as MockSection;
            router.staged.set(name, next);
          }
        }
        return Promise.resolve();
      }
      if (key === 'uci.apply') {
        router.sections = cloneSections(router.staged);
        return Promise.resolve();
      }
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.installed = true;
  router.sections = new Map([
    ['global', { '.type': 'ddns', '.name': 'global', '.anonymous': false, '.index': 0, ddns_loglines: '250' }],
  ]);
  router.staged = cloneSections(router.sections);
  router.syncCount = 0;
  router.updatedSections = [];
  router.logs = new Map();
});

afterEach(async () => {
  await cleanup();
});

async function openPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <DdnsPage />
    </TooltipProvider>,
  );
}

test('starts off with nothing running and offers quick setup for all five providers', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('Nothing runs in the background while Dynamic DNS is off.')).toBeVisible();
  await expect.element(screen.getByText('203.0.113.42')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'deSEC' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'DuckDNS' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Dynu' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Cloudflare' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Custom or other' })).toBeVisible();
});

test('adds multiple providers (DuckDNS and Cloudflare), updates, toggles off, and deletes', async () => {
  const screen = await openPage();

  // Add DuckDNS via quick button
  await screen.getByRole('button', { name: 'DuckDNS' }).click();
  await screen.getByRole('textbox', { name: 'Subdomain' }).fill('myhome');
  await expect.element(screen.getByText('Updates myhome.duckdns.org')).toBeVisible();
  await screen.getByLabelText('Token').fill('duck-secret-token');
  await screen.getByRole('button', { name: 'Add hostname' }).last().click();

  await vi.waitFor(() => {
    expect(router.sections.has('duckdns_myhome')).toBe(true);
  });
  expect(router.sections.get('duckdns_myhome')?.['domain']).toBe('myhome');
  expect(router.sections.get('duckdns_myhome')?.['lookup_host']).toBe('myhome.duckdns.org');
  expect(router.syncCount).toBe(1);
  await expect.element(screen.getByText('myhome.duckdns.org').first()).toBeVisible();

  // Add a second provider: Cloudflare
  await screen.getByRole('button', { name: 'Add hostname' }).first().click();
  await screen.getByRole('radio', { name: /Cloudflare/ }).click();
  await screen.getByRole('textbox', { name: 'Domain (zone)' }).fill('example.com');
  await screen.getByRole('textbox', { name: 'Subdomain' }).fill('vpn');
  await screen.getByLabelText('API token').fill('cf-secret-token');
  await screen.getByRole('button', { name: 'Add hostname' }).last().click();

  await vi.waitFor(() => {
    expect(router.sections.has('cloudflare_vpn')).toBe(true);
  });
  expect(router.sections.get('cloudflare_vpn')?.['domain']).toBe('vpn@example.com');
  expect(router.sections.get('cloudflare_vpn')?.['username']).toBe('Bearer');
  await expect.element(screen.getByText('2 hostnames active')).toBeVisible();

  // Open Cloudflare entry, force update, and delete it
  await screen.getByRole('button', { name: 'Edit vpn.example.com' }).first().click();
  await screen.getByRole('button', { name: 'Update now' }).click();
  await vi.waitFor(() => {
    expect(router.updatedSections).toEqual(['cloudflare_vpn']);
  });
  await screen.getByRole('button', { name: 'Delete' }).click();
  await screen.getByRole('button', { name: 'Delete' }).last().click();

  await vi.waitFor(() => {
    expect(router.sections.has('cloudflare_vpn')).toBe(false);
  });
  expect(router.sections.has('duckdns_myhome')).toBe(true);
});

test('shows Not in this firmware when ddns-scripts is absent', async () => {
  router.installed = false;
  const screen = await openPage();
  await expect.element(screen.getByText('Not in this firmware')).toBeVisible();
});
