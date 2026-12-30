// A text the router's web server would refuse whole (a request over 64 KB,
// with nothing but an unknown error): your own rules, or a list pasted or
// from a file, is refused before it is sent, in plain words; a list by its
// address is sent as before. The sheet for a list of your own says so as
// soon as its text is too long, and doesn't try it.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type { z } from 'zod';
import { setRules, tryList } from '@/features/dnsfilter/api';
import { Lists } from '@/features/dnsfilter/lists';
import { type Catalog, formSchema, SEND_MOST, toForm } from '@/features/dnsfilter/model';
import { useSettingsForm } from '@/lib/form/use-settings-form';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router: { asked: string[] } = vi.hoisted(() => ({ asked: [] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (_object: string, method: string, _params: unknown, schema: z.ZodType): Promise<unknown> => {
      router.asked.push(method);
      if (method === 'rules_set') return Promise.resolve(schema.parse({ ok: true, check: { rules: 1, lines: 1, problems: [] } }));
      return Promise.resolve(
        schema.parse({ ok: true, result: { lines: 1, rules: 1, not_understood: 0 }, failed: null, skipped: [], memory_kb: 4100 }),
      );
    },
  };
});

afterEach(async () => {
  await cleanup();
});

const choice = { id: 'mine', role: 'block', plain: 'host', tlds: false } as const;
const tooLong = 'a'.repeat(SEND_MOST);

test('too long to send: refused before it goes, in plain words; an address goes as before', async () => {
  router.asked = [];
  await expect(setRules(tooLong)).rejects.toThrow('Too long to send to the router: your own rules can be about 60 KB at most.');
  await expect(tryList({ ...choice, text: tooLong })).rejects.toThrow(/Give its address instead\.$/);
  expect(router.asked).toEqual([]);
  // under the limit, and a list by its address
  await expect(setRules('||ads.example^\n')).resolves.toEqual({ rules: 1, lines: 1, problems: [] });
  await tryList({ ...choice, url: 'https://example.org/list.txt' });
  expect(router.asked).toEqual(['rules_set', 'import']);
});

const catalog: Catalog = { lists: [], own: [] };

function Sheet(): ReactElement {
  const { form } = useSettingsForm({ schema: formSchema(catalog), saved: toForm([], catalog), onSave: () => undefined });
  return <Lists form={form} catalog={catalog} status={undefined} theirs={new Map()} />;
}

test('a list of your own too long to send: said under its text, and not tried', async () => {
  router.asked = [];
  const screen = await renderWithProviders(<Sheet />);
  await screen.getByRole('button', { name: 'A list of your own', exact: true }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'A short name' }).fill('mine');
  await sheet.getByRole('radio', { name: 'Pasted or a file' }).click();
  const text = sheet.getByRole('textbox', { name: 'Its text' });
  await text.fill('||ads.example^');
  await expect.element(sheet.getByRole('button', { name: 'Try it' })).toBeEnabled();
  await text.fill(tooLong);
  await expect.element(text).toHaveAccessibleDescription(/^Too long to send to the router/);
  await expect.element(sheet.getByRole('button', { name: 'Try it' })).toBeDisabled();
  expect(router.asked).toEqual([]);
});
