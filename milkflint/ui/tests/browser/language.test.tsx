// The actual language chunks, with just the router's saved choice mocked.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { LanguagePicker } from '@/components/layout/language-picker';
import { LanguagePage } from '@/features/language/page';
import { activeLocale, I18nRoot, offeredLocales, setLanguage, syncLanguage } from '@/i18n';
import { locales } from '@/i18n/locales';
import { getLanguage, saveLanguage } from '@/lib/api/language';
import { renderWithProviders } from './render';

vi.mock('@/lib/api/language', () => ({ getLanguage: vi.fn(), saveLanguage: vi.fn() }));

const auto = { language: 'auto', luci: { lang: 'auto', languages: ['es'] } };

beforeEach(async () => {
  vi.spyOn(navigator, 'languages', 'get').mockReturnValue(['en-GB']);
  vi.mocked(getLanguage).mockResolvedValue(auto);
  vi.mocked(saveLanguage).mockResolvedValue('en');
  await syncLanguage();
});

afterEach(async () => {
  await cleanup();
  await syncLanguage();
  vi.resetAllMocks();
  vi.restoreAllMocks();
  window.location.hash = '';
});

test('explicit English and Automatic can be saved repeatedly even when the displayed language stays English', async () => {
  const screen = await renderWithProviders(
    <I18nRoot>
      <LanguagePicker side="bottom" />
      <LanguagePage />
    </I18nRoot>,
    { path: '/language' },
  );
  const picker = screen.getByRole('button', { name: 'Language: English' });
  await picker.click();
  await screen.getByRole('button', { name: 'English', exact: true }).click();
  await expect.element(picker).toHaveAttribute('aria-expanded', 'false');
  expect(saveLanguage).toHaveBeenCalledWith('en', ['en']);
  await expect.element(screen.getByRole('radio', { name: 'English' })).toHaveAttribute('aria-checked', 'true');
  expect(screen.getByRole('button', { name: 'Save & apply' }).query()).toBeNull();

  await picker.click();
  await expect.element(screen.getByRole('button', { name: 'Automatic' })).toBeEnabled();
  await screen.getByRole('link', { name: 'Language settings' }).click();
  await screen.getByRole('radio', { name: 'Automatic' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).not.toBeInTheDocument();
  expect(saveLanguage).toHaveBeenLastCalledWith('auto', []);
  expect(localStorage.getItem('milkflint.language')).toBeNull();
});

test('a failed save can be retried and the successful save loads the Spanish page and picker', async () => {
  const screen = await renderWithProviders(
    <I18nRoot>
      <LanguagePicker side="bottom" />
      <LanguagePage />
    </I18nRoot>,
    { path: '/language' },
  );
  vi.mocked(saveLanguage).mockRejectedValueOnce(new Error('Offline')).mockResolvedValueOnce('es');
  await screen.getByRole('radio', { name: 'Español' }).click();
  const save = screen.getByRole('button', { name: 'Save & apply' });
  await save.click();
  await expect.element(screen.getByRole('alert')).toHaveTextContent('Offline');
  expect(activeLocale()).toBe('en');
  await save.click();
  await expect.element(screen.getByRole('heading', { name: 'Idioma', exact: true })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Idioma: Español' })).toBeVisible();
  expect(saveLanguage).toHaveBeenLastCalledWith('es', ['es']);
  expect(document.documentElement.lang).toBe('es');
  expect(localStorage.getItem('milkflint.language')).toBe('es');
});

test('the picker loads both Chinese scripts and switches between Italian and Russian', async () => {
  const screen = await renderWithProviders(
    <I18nRoot>
      <LanguagePicker side="bottom" />
    </I18nRoot>,
    { path: '/language' },
  );
  for (const [label, tag, pack] of [
    ['繁體中文', 'zh-Hant', 'zh_tw'],
    ['简体中文', 'zh-Hans', 'zh_cn'],
    ['Italiano', 'it', 'it'],
    ['Русский', 'ru', 'ru'],
  ] as const) {
    await screen.getByRole('button').click();
    await screen.getByRole('button', { name: label, exact: true }).click();
    await expect.element(screen.getByRole('button', { name: new RegExp(label) })).toHaveAttribute('aria-expanded', 'false');
    expect(saveLanguage).toHaveBeenLastCalledWith(tag, [pack]);
    expect(document.documentElement.lang).toBe(tag);
  }
});

test('a router set to a language that isn’t offered shows Automatic, and neither list has it', async () => {
  const unfinished = locales.filter((l) => !offeredLocales.includes(l));
  vi.mocked(getLanguage).mockResolvedValue({ ...auto, language: unfinished[0]?.tag ?? 'xx' });
  await syncLanguage();
  expect(activeLocale()).toBe('en');
  const screen = await renderWithProviders(
    <I18nRoot>
      <LanguagePicker side="bottom" />
      <LanguagePage />
    </I18nRoot>,
    { path: '/language' },
  );
  await expect.element(screen.getByRole('radio', { name: 'Automatic' })).toHaveAttribute('aria-checked', 'true');
  expect(screen.getByRole('radio').all()).toHaveLength(offeredLocales.length + 1);
  await screen.getByRole('button', { name: 'Language: English' }).click();
  await expect.element(screen.getByRole('button', { name: 'Deutsch', exact: true })).toBeVisible();
  for (const l of unfinished) {
    expect(screen.getByRole('button', { name: l.name, exact: true }).query()).toBeNull();
    expect(screen.getByRole('radio', { name: l.name }).query()).toBeNull();
  }
  expect(saveLanguage).not.toHaveBeenCalled();
});

test('an old read cannot undo a choice made while the router was answering', async () => {
  const read = Promise.withResolvers<Awaited<ReturnType<typeof getLanguage>>>();
  vi.mocked(getLanguage).mockReturnValueOnce(read.promise);
  const pending = syncLanguage();
  await setLanguage('es');
  read.resolve(auto);
  await pending;
  expect(activeLocale()).toBe('es');
});
