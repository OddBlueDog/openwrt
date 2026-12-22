// The Themes page's import and export against a pretend router: a theme saved
// as a file and read back from it, a file that's refused, one whose id is
// taken, a full router, and one that's hard to read.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { ThemesPage } from '@/features/themes/page';
import { syncThemes } from '@/lib/theme';
import type * as Ubus from '@/lib/ubus';
import { type CustomTheme, MAX_CUSTOM, type ThemeSettings } from '@/theme/custom';
import { MAX_FILE_BYTES } from '@/theme/file';
import { renderWithProviders } from './render';

const router = vi.hoisted((): { kept: ThemeSettings; saves: number } => ({ kept: { theme: null, custom: [] }, saves: 0 }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object !== 'milkflint.themes') return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
      if (method === 'get') return Promise.resolve(schema.parse(structuredClone(router.kept)));
      router.saves++;
      const { theme, custom } = params as { theme: string; custom: CustomTheme[] };
      router.kept = structuredClone({ theme: theme === '' ? null : theme, custom });
      return Promise.resolve(schema.parse({ saved: true }));
    },
  };
});

const sea: CustomTheme = {
  id: 'custom-sea',
  name: 'Sea',
  base: 'okabe-ito',
  colors: { light: { primary: '#0a5f8e' }, dark: {} },
};

async function open(custom: CustomTheme[]) {
  router.kept = { theme: 'plain-milk', custom };
  router.saves = 0;
  await syncThemes();
  return renderWithProviders(<ThemesPage />, { path: '/themes' });
}

function themeFile(theme: Partial<CustomTheme>): File {
  const { name, base, colors } = { ...sea, ...theme };
  return new File([JSON.stringify({ format: 'milkflint-theme', version: 1, theme: { name, base, colors } })], 'theme.json');
}

let saved: { name: string; blob: Blob }[] = [];

beforeEach(() => {
  saved = [];
  let last: Blob | undefined;
  vi.spyOn(URL, 'createObjectURL').mockImplementation((blob) => {
    last = blob as Blob;
    return 'blob:theme';
  });
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    if (last !== undefined) saved.push({ name: this.download, blob: last });
  });
});

afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
  router.kept = { theme: null, custom: [] };
  await syncThemes();
  window.location.hash = '';
});

test('a theme exported, deleted and imported again is the same theme, and the one in use stays', async () => {
  const screen = await open([sea]);
  await screen.getByRole('button', { name: 'Export Sea' }).click();
  const exported = saved[0];
  expect(exported?.name).toBe('milkflint-theme-sea.json');
  if (exported === undefined) return;

  await screen.getByRole('button', { name: 'Delete Sea' }).click();
  await screen.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect.element(screen.getByText('Sea is gone from the router.')).toBeVisible();
  expect(router.kept.custom).toEqual([]);

  await userEvent.upload(screen.getByLabelText('Theme file'), new File([exported.blob], exported.name));
  await expect.element(screen.getByText('Sea is with your themes.')).toBeVisible();
  await expect.element(screen.getByRole('heading', { name: 'Sea' })).toBeVisible();
  expect(router.kept).toEqual({ theme: 'plain-milk', custom: [sea] });
});

test('the import button opens the file picker, and built-in themes have no export', async () => {
  const screen = await open([]);
  const picker = screen.getByLabelText('Theme file').element();
  const opened = vi.spyOn(picker as HTMLInputElement, 'click').mockImplementation(() => undefined);
  await screen.getByRole('button', { name: 'Import a theme' }).click();
  expect(opened).toHaveBeenCalledOnce();
  expect(screen.getByRole('button', { name: /^Export/ }).query()).toBeNull();
});

test('a file that can’t be a theme is refused, says why, and saves nothing', async () => {
  const screen = await open([]);
  for (const [file, why] of [
    [new File(['not json'], 'a.json'), /isn’t valid JSON/],
    [themeFile({ colors: { light: { card: '#fff;} body{display:none' }, dark: {} } }), /colours are written like/],
    [themeFile({ base: 'oat-milk' }), /which this version of MilkFlint doesn’t have/],
    [new File([' '.repeat(MAX_FILE_BYTES + 1)], 'big.json'), /too big to be a theme/],
  ] as const) {
    await userEvent.upload(screen.getByLabelText('Theme file'), file);
    await expect.element(screen.getByRole('alert')).toMatchTextContent('Couldn’t import that file');
    await expect.element(screen.getByRole('alert')).toMatchTextContent(why);
  }
  expect(router.saves).toBe(0);
});

test('a clashing id, even one made on another device meanwhile, gets a new one', async () => {
  const screen = await open([]);
  // not on this page yet
  router.kept = { theme: 'plain-milk', custom: [sea] };
  const other = { light: { primary: '#7a3b00' }, dark: {} };
  await userEvent.upload(screen.getByLabelText('Theme file'), themeFile({ colors: other }));
  await expect.element(screen.getByText('Sea is with your themes.')).toBeVisible();
  expect(router.kept.custom).toEqual([sea, { ...sea, id: 'custom-sea-2', colors: other }]);
});

test('a full router says so and keeps what it has', async () => {
  const full = Array.from({ length: MAX_CUSTOM }, (_, i) => ({ ...sea, id: `custom-t${String(i)}`, name: `T${String(i)}` }));
  const screen = await open(full);
  await userEvent.upload(screen.getByLabelText('Theme file'), themeFile({}));
  await expect.element(screen.getByRole('alert')).toMatchTextContent('24 themes of your own');
  expect(router.kept.custom).toEqual(full);
});

test('an imported theme that’s hard to read is added with a warning and a way to the editor', async () => {
  const screen = await open([]);
  await userEvent.upload(
    screen.getByLabelText('Theme file'),
    themeFile({ name: 'Pale', colors: { light: { 'muted-foreground': '#cccccc' }, dark: {} } }),
  );
  await expect.element(screen.getByText('Some text or lines in Pale are hard to see')).toBeVisible();
  expect(router.kept.custom.map((c) => c.id)).toEqual(['custom-pale']);
  await screen.getByRole('link', { name: 'Edit it' }).click();
  await expect.element(screen.getByRole('heading', { name: 'Edit Pale' })).toBeVisible();
});
