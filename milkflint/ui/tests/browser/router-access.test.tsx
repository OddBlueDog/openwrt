// Router access in a real browser, against a pretend router with Dropbear
// as OpenWrt sets it, one Ed25519 key and a 1024-bit RSA key in
// authorized_keys, and OpenWrt's and MilkFlint's package keys: the answer
// says what SSH takes; the tabs are in the address; the keys' table with
// its suggestions (a weak key flagged, still signing in), keys added to the
// end of the file whatever their type (the lines before them as they were),
// the lockout caught on the SSH tab, and the package keys that came with the
// firmware kept.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { RouterAccessPage } from '@/features/admin-password/page';
import type * as Ubus from '@/lib/ubus';
import { EC, ED, P384, P521, PQ, RSA1024, SK } from '../ssh-key-fixtures';
import { renderWithProviders } from './render';

const PEM =
  '-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEF8Ix3XAfZCLt3hK8iZASAxfhFm\n-----END PUBLIC KEY-----\n';

const router = vi.hoisted(() => ({
  curves: '256 384 521',
  passwords: 'on',
  port: '22',
  https: { listen: '', own: true, der: '' },
  uci: [] as Record<string, unknown>[],
  renewals: 0,
  files: new Map<string, string>(),
  writes: [] as { path: string; data: string }[],
  removed: [] as string[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  const notFound = (o: string, m: string): Error => new real.UbusError(o, m, real.UbusStatus.notFound);
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      const path = String(params['path']);
      const section = (name: string, type: string, options: Record<string, string>): unknown => ({
        '.anonymous': false,
        '.type': type,
        '.name': name,
        '.index': 0,
        ...options,
      });
      let raw: unknown;
      switch (`${object} ${method}`) {
        case 'uci get':
          raw =
            params['config'] === 'dropbear'
              ? {
                  values: {
                    main: section('main', 'dropbear', {
                      enable: '1',
                      PasswordAuth: router.passwords,
                      RootPasswordAuth: 'on',
                      Port: router.port,
                    }),
                  },
                }
              : params['config'] === 'uhttpd'
                ? {
                    values: {
                      main: section('main', 'uhttpd', {
                        redirect_https: '0',
                        ...(router.https.listen !== '' && { listen_https: router.https.listen }),
                      }),
                    },
                  }
                : answer('busy', object, method, params);
          break;
        case 'file exec':
          if (
            params['command'] !== '/usr/bin/dropbearkey' ||
            JSON.stringify(params['params']) !== '["-h"]' ||
            router.curves === ''
          )
            throw notFound(object, method);
          raw = { code: 0, stderr: `           ECDSA has sizes ${router.curves} \n` };
          break;
        case 'file read': {
          const data = router.files.get(path);
          if (data === undefined) throw notFound(object, method);
          raw = { data };
          break;
        }
        case 'file list':
          raw = {
            entries: [...router.files.keys()]
              .filter((p) => p.startsWith(`${path}/`))
              .map((p) => ({ name: p.slice(path.length + 1), type: 'file' })),
          };
          break;
        case 'milkflint.https renew':
          router.renewals++;
          raw = { error: 'busy' };
          break;
        case 'milkflint.https status':
          raw = {
            tls: true,
            generator: true,
            own: router.https.own,
            cert: router.https.der !== '' ? { der: router.https.der } : null,
            running: true,
            https: [router.https.listen === '' ? '0.0.0.0:443' : router.https.listen],
            redirect: false,
          };
          break;
        default:
          raw = answer('busy', object, method, params);
      }
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      const path = String(params['path']);
      if (object === 'uci' && method === 'set') router.uci.push(params);
      if (`${object} ${method}` === 'file write') {
        router.files.set(path, String(params['data']));
        router.writes.push({ path, data: String(params['data']) });
      } else if (`${object} ${method}` === 'file remove') {
        router.files.delete(path);
        router.removed.push(path);
      }
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.curves = '256 384 521';
  router.passwords = 'on';
  router.port = '22';
  router.https = { listen: '', own: true, der: '' };
  router.renewals = 0;
  router.uci = [];
  router.files = new Map([
    ['/etc/dropbear/authorized_keys', `# added by hand\n${ED}\n${RSA1024}\n`],
    ['/etc/apk/keys/openwrt-25.12.pem', PEM],
    ['/etc/apk/keys/public-key.pem', PEM.replace('F8Ix', 'AAAA')],
    ['/etc/apk/keys/my-feed.pem', PEM.replace('F8Ix', 'BBBB')],
  ]);
  router.writes = [];
  router.removed = [];
});

afterEach(async () => {
  await cleanup();
});

async function draw(sub = ''): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = `#/admin-password${sub}`;
  return renderWithProviders(
    <TooltipProvider>
      <RouterAccessPage />
    </TooltipProvider>,
  );
}

test('the answer says SSH takes keys and the password; the password’s line says a key signs in without it', async () => {
  const screen = await draw();
  const answer = screen.getByRole('region', { name: 'Router access now' });
  await expect.element(answer.getByText('Keys and password')).toBeVisible();
  // the 1024-bit RSA key is weak, but it signs in
  await expect.element(answer.getByText(/On port 22, 2 keys of a supported type/)).toBeVisible();
  await expect.element(answer.getByText(/An SSH key signs in without it/)).toBeVisible();
});

test('SSH keys: the table with its suggestions; keys of any type added at the end of the file', async () => {
  const screen = await draw('/ssh-keys');
  await expect.element(screen.getByRole('tab', { name: 'SSH keys' })).toHaveAttribute('aria-selected', 'true');
  const table = screen.getByRole('table', { name: 'SSH keys' });
  await expect.element(table.getByText('SHA256:q1d8QJC72rqWrrhVYexlUbuOtPntwV6e+QFs4h9PcA0')).toBeVisible();
  await expect.element(table.getByText(/1024-bit RSA key is below/)).toBeVisible();
  await expect.element(table.getByText('Weak')).toBeVisible();
  await expect.element(table.getByText('Review')).toBeVisible();
  await expect.element(table.getByText(/Ed25519 still works/)).toBeVisible();

  const field = screen.getByRole('textbox', { name: 'A public key to add' });
  await field.fill('-----BEGIN OPENSSH PRIVATE KEY-----');
  await expect.element(screen.getByText(/That’s a private key/)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Add key' })).toBeDisabled();
  await field.fill(EC);
  await expect.element(screen.getByText(/P-256 still works/)).toBeVisible();
  await expect.element(screen.getByText('SHA256:L8cqOBRWDJqvsJ0mbtbiK7H1iQbZyb57jhmSqjv7Yv8')).toBeVisible();
  expect(router.writes).toEqual([]);
  await screen.getByRole('button', { name: 'Add key' }).click();
  await expect.element(table.getByText('SHA256:L8cqOBRWDJqvsJ0mbtbiK7H1iQbZyb57jhmSqjv7Yv8')).toBeVisible();
  await field.fill(SK);
  await screen.getByRole('button', { name: 'Add key' }).click();
  await expect.element(table.getByText('SHA256:nX0hpi5mKbTIJ10yBq5/sLQhiI1Y0RBAqN0drDdgJWs')).toBeVisible();
  expect(router.writes.map((w) => w.data)).toEqual([
    `# added by hand\n${ED}\n${RSA1024}\n${EC}\n`,
    `# added by hand\n${ED}\n${RSA1024}\n${EC}\n${SK}\n`,
  ]);
});

test('SSH: password logins off with no key that signs in can’t be saved', async () => {
  // a post-quantum key waits for a Dropbear that takes it: it doesn't sign in
  router.files.set('/etc/dropbear/authorized_keys', `${PQ}\n`);
  const screen = await draw('/ssh');
  await screen.getByRole('switch', { name: 'Password logins' }).click();
  await expect.element(screen.getByText(/Add an SSH key first/)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
});

test('Package keys: the firmware’s own can’t be removed; another can, after a confirm', async () => {
  const screen = await draw('/package-keys');
  const table = screen.getByRole('table', { name: 'Package keys' });
  await expect.element(table.getByText('my-feed.pem')).toBeVisible();
  expect(table.getByRole('button', { name: 'Remove openwrt-25.12.pem' }).elements()).toEqual([]);
  expect(table.getByRole('button', { name: 'Remove public-key.pem' }).elements()).toEqual([]);
  await table.getByRole('button', { name: 'Remove my-feed.pem' }).click();
  await screen.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
  await expect.poll(() => router.removed).toEqual(['/etc/apk/keys/my-feed.pem']);
});

test('the new key guide defaults to P-384 and uses the selected key on all three systems', async () => {
  router.files.set('/etc/dropbear/authorized_keys', `${P384}\n${P521}\n`);
  router.port = '2222';
  const screen = await draw('/ssh-keys');
  const table = screen.getByRole('table', { name: 'SSH keys' });
  await expect.element(table.getByRole('cell', { name: /ECDSA P-384\s*Recommended/ })).toBeVisible();
  await expect.element(table.getByRole('cell', { name: /ECDSA P-521\s*Recommended/ })).toBeVisible();
  const field = screen.getByRole('textbox', { name: 'A public key to add' });
  expect(field.element().getAttribute('placeholder')).toContain('ecdsa-sha2-nistp384');
  await screen.getByRole('radio', { name: 'Mac' }).click();
  await expect.element(screen.getByText('ssh-keygen -t ecdsa -b 384 -f ~/.ssh/milkflint_p384')).toBeVisible();
  await expect.element(screen.getByText('pbcopy < ~/.ssh/milkflint_p384.pub')).toBeVisible();
  await screen.getByRole('radio', { name: 'P-521' }).click();
  expect(field.element().getAttribute('placeholder')).toContain('ecdsa-sha2-nistp521');
  await expect.element(screen.getByRole('button', { name: 'Copy sign-in test command' })).toBeVisible();
  await screen.getByRole('button', { name: 'Check OpenSSH support' }).click();
  await expect.element(screen.getByText('ssh -Q key')).toBeVisible();
  await expect.element(screen.getByText('ecdsa-sha2-nistp521')).toBeVisible();
  await screen.getByRole('radio', { name: 'Linux' }).click();
  await expect.element(screen.getByText('cat ~/.ssh/milkflint_p521.pub')).toBeVisible();
  await screen.getByRole('radio', { name: 'Windows' }).click();
  await expect.element(screen.getByText('ssh-keygen -t ecdsa -b 521 -f "$HOME\\.ssh\\milkflint_p521"')).toBeVisible();
  await expect.element(screen.getByText('Get-Content "$HOME\\.ssh\\milkflint_p521.pub" | Set-Clipboard')).toBeVisible();
  await expect
    .element(screen.getByText(/IdentitiesOnly=yes.*PreferredAuthentications=publickey.*milkflint_p521" -p 2222 root@/))
    .toBeVisible();
  await screen.getByRole('radio', { name: 'Security key' }).click();
  expect(field.element().getAttribute('placeholder')).toContain('sk-ssh-ed25519@openssh.com');
  await expect.element(screen.getByText(/ssh-keygen -t ed25519-sk .*milkflint_ed25519_sk/)).toBeVisible();
  expect(router.writes).toEqual([]);
});

test('P-521 on a P-384 build is flagged and cannot replace the last supported key', async () => {
  router.curves = '256 384';
  router.passwords = 'off';
  router.files.set('/etc/dropbear/authorized_keys', `${P384}\n${P521}\n`);
  const screen = await draw('/ssh-keys');
  const table = screen.getByRole('table', { name: 'SSH keys' });
  await expect.element(table.getByText(/can’t use P-521/)).toBeVisible();
  await expect.element(table.getByText('Recommended')).toBeVisible();
  expect(screen.getByRole('radio', { name: 'P-521' }).elements()).toHaveLength(0);
  await table.getByRole('button', { name: 'Remove test384' }).click();
  await expect.element(screen.getByRole('dialog').getByRole('button', { name: 'Remove' })).toBeDisabled();
  expect(router.writes).toEqual([]);
});

test('a failed curve check still shows the SSH page and keeps password logins available', async () => {
  router.curves = '';
  router.files.set('/etc/dropbear/authorized_keys', `${P521}\n`);
  const screen = await draw('/ssh');
  await expect.element(screen.getByText('1 SSH key to review')).toBeVisible();
  await screen.getByRole('switch', { name: 'Password logins' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await screen.getByRole('link', { name: 'Review SSH keys' }).click();
  await expect.element(screen.getByRole('table', { name: 'SSH keys' }).getByText('Unverified')).toBeVisible();
  await expect.element(screen.getByText(/ssh-keygen -t rsa -b 4096/)).toBeVisible();
  expect(screen.getByRole('textbox', { name: 'A public key to add' }).element().getAttribute('placeholder')).toContain('ssh-rsa');
});

test('a phone shows the guidance inside each key card too', async () => {
  await page.viewport(390, 820);
  try {
    const screen = await draw('/ssh-keys');
    const list = screen.getByRole('list', { name: 'SSH keys' });
    await expect.element(list.getByText(/Ed25519 still works/)).toBeVisible();
    await expect.element(list.getByText(/1024-bit RSA key is below/)).toBeVisible();
  } finally {
    await page.viewport(1400, 1000);
  }
});

test('HTTPS redirect keeps custom listeners, links to the right port and leaves a custom certificate alone', async () => {
  router.https = { listen: '0.0.0.0:8443', own: false, der: '!invalid!' };
  const screen = await draw('/https');
  await expect.element(screen.getByText('Not a certificate this page can read')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Make a new one' }).elements()).toHaveLength(0);
  const redirect = screen.getByRole('switch', { name: 'Always use HTTPS' });
  await expect.element(redirect).not.toBeChecked();
  await redirect.click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByText('Saved: carry on over HTTPS')).toBeVisible();
  await expect
    .element(screen.getByRole('link', { name: /8443\/milkflint/ }))
    .toHaveAttribute('href', `https://${window.location.hostname}:8443/milkflint/#/https`);
  expect(router.uci).toEqual([{ config: 'uhttpd', section: 'main', values: { redirect_https: '1' } }]);
});

test('without HTTPS the redirect is unavailable, and renewal needs confirmation and reports refusal', async () => {
  const screen = await draw('/https');
  await expect.element(screen.getByRole('switch', { name: 'Always use HTTPS' })).toBeDisabled();
  await screen.getByRole('button', { name: 'Make a new one' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Make a new certificate?' });
  await expect.element(dialog).toBeVisible();
  expect(router.renewals).toBe(0);
  await dialog.getByRole('button', { name: 'Make a new one' }).click();
  await expect.element(screen.getByText('Couldn’t make a new certificate')).toBeVisible();
  expect(router.renewals).toBe(1);
  expect(router.uci).toHaveLength(0);
});
