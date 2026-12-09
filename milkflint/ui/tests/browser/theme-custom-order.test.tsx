// A custom theme's colours hold wherever its stylesheet sits beside the
// built-in one. index.html writes this browser's copy of the custom themes
// into <head> before the built-in stylesheet has loaded, so after a refresh
// the built-in one comes later; right after a save (or on a browser with no
// copy yet) the custom one does. The built-in sheet's answer for a page with
// no theme must not outweigh a theme that is set, in either order.
import { afterEach, expect, test } from 'vitest';
import { themeCss } from '@/theme/css';
import { resolveCustom } from '@/theme/custom';
import { themes } from '@/theme/themes';

const custom = resolveCustom(
  {
    id: 'custom-mine',
    name: 'Mine',
    base: 'honey-milk',
    colors: { light: { background: '#a4a08e' }, dark: { background: '#101820' } },
  },
  themes,
);
// one whose base isn't the first theme: its type and shape are its base's too
const fromPlain = resolveCustom(
  { id: 'custom-plain', name: 'Plain', base: 'plain-milk', colors: { light: { primary: '#0a5f8e' }, dark: {} } },
  themes,
);

const added: HTMLStyleElement[] = [];
function sheet(css: string): void {
  const el = document.createElement('style');
  el.textContent = css;
  document.head.append(el);
  added.push(el);
}

const root = document.documentElement;
function show(theme: string, dark: boolean): CSSStyleDeclaration {
  root.setAttribute('data-theme', theme);
  root.setAttribute('data-darkmode', dark ? 'true' : 'false');
  return getComputedStyle(root);
}

afterEach(() => {
  for (const el of added.splice(0)) el.remove();
  root.removeAttribute('data-theme');
  root.removeAttribute('data-darkmode');
});

const builtInCss = themeCss(themes);
const customCss = themeCss([custom, fromPlain], { root: false });

for (const [order, sheets] of [
  ['after a refresh: the custom themes first, the built-in ones after', [customCss, builtInCss]],
  ['after a save: the built-in themes first, the custom ones after', [builtInCss, customCss]],
] as const) {
  test(`a custom theme in use keeps its colours, ${order}`, () => {
    for (const css of sheets) sheet(css);
    expect(show('custom-mine', false).getPropertyValue('--background').trim()).toBe('#a4a08e');
    expect(show('custom-mine', true).getPropertyValue('--background').trim()).toBe('#101820');
    expect(show('custom-plain', false).getPropertyValue('--primary').trim()).toBe('#0a5f8e');
    // and what it took from its base, not from the first theme
    const plain = themes.find((t) => t.id === 'plain-milk');
    expect(show('custom-plain', false).getPropertyValue('--font-sans').trim()).toBe(plain?.type.sans);
  });
}

test('a page with no theme set, or one this browser has no colours for, still gets the first theme', () => {
  sheet(builtInCss);
  const first = themes[0];
  root.removeAttribute('data-theme');
  expect(getComputedStyle(root).getPropertyValue('--mf-space').trim()).toBe(first?.density.space);
  const light = show('custom-gone', false).getPropertyValue('--background');
  const dark = show('custom-gone', true).getPropertyValue('--background');
  expect(light).not.toBe('');
  expect(dark).not.toBe(light);
});
