// MilkGlance is the one surface that isn't opaque (DESIGN.md, the Opaque Rule):
// what's behind it shows. So its contrast is worked out here from the shares in
// its stylesheet, over every colour a theme can put behind it.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { textMinimum } from '@/theme/checks';
import { luminance, mix, toLinearRgb } from '@/theme/color';
import { COLOR_TOKENS, type ColorToken } from '@/theme/contract';
import { schemesOf } from '@/theme/css';
import { themes } from '@/theme/themes';

type Rgb = readonly [number, number, number];
const css = readFileSync(new URL('../src/components/layout/glance/glass.css', import.meta.url), 'utf8');

/** A share as the stylesheet has it: `--glass-haze: 60%` in the rule for `selector`. */
function share(selector: string, pattern: RegExp): number {
  const rule = css.split('\n}').find((r) => r.trimEnd().includes(`${selector} {`) && pattern.test(r));
  const found = rule === undefined ? undefined : pattern.exec(rule)?.[1];
  assert.ok(found !== undefined, `${selector}: ${String(pattern)} isn't in glass.css`);
  return Number(found) / 100;
}

const encode = (v: number): number => (v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055);
const decode = (v: number): number => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
const each = (c: Rgb, f: (v: number, i: number) => number): Rgb => [f(c[0], 0), f(c[1], 1), f(c[2], 2)];
const srgb = (c: string): Rgb => each(toLinearRgb(c), encode);
/** `top` laid over `under`, as a browser composites: in sRGB. */
const over = (top: Rgb, under: Rgb, alpha: number): Rgb => each(top, (v, i) => v * alpha + (under[i] ?? 0) * (1 - alpha));
const light = (c: Rgb): number => luminance(each(c, decode));
const contrast = (a: Rgb, b: Rgb): number => (Math.max(light(a), light(b)) + 0.05) / (Math.min(light(a), light(b)) + 0.05);

const DARK = "[data-darkmode='true'] ";
/** Blurred this far, the page's strongest shapes (its round device icons) are about this much of what's behind any point. */
const SHAPE = 0.4;
/** How much more of the main ink the others take without the frost. */
const unfrosted = (): number =>
  share('.mf-glass', /--glass-more: calc\((\d+)% \* \(1 - var\(--glass-calm\)\)\)/) *
  (1 - share('.mf-glass', /--glass-calm: calc\(var\(--glass-part\) \* \(([\d.]+) \+/) * 100);

/** Frosted, or clear: what's behind is sharp then, with no milk over it, and every ink takes more of the main one. */
for (const frosted of [true, false])
  test(`milk glass: ${frosted ? 'as it comes' : 'without its frost'}, text on it keeps the theme’s contrast over anything a page can put behind it`, () => {
    const main = (ink: string): number =>
      share(
        '.mf-glass',
        new RegExp(`--glass-${ink}: color-mix\\(in oklab, var\\(--foreground\\) calc\\((\\d+)% \\+ var\\(--glass-more\\)`),
      ) + (frosted ? 0 : unfrosted());
    const inks: [ColorToken, number][] = [
      ['foreground', 0],
      ['muted-foreground', main('quiet')],
      ...(['success', 'warning', 'destructive'] as const).map((s): [ColorToken, number] => [s, main(s)]),
    ];
    const tint = share('.mf-glass', /--glass-tint: color-mix\(in oklab, var\(--foreground\) (\d+)%/);
    const failures: string[] = [];
    for (const theme of themes) {
      for (const [name, { color }] of Object.entries(schemesOf(theme))) {
        const at = name === 'dark' ? DARK : '';
        const veil = share(`${at}.mf-glass`, /--glass-own: (\d+);/);
        const haze = share(`${at}.mf-glass`, /--glass-haze: (\d+)%/);
        const scrim = Number(/\/ ([\d.]+)\)/.exec(color.scrim)?.[1] ?? 1);
        const scrimInk = srgb(color.scrim.replace(/ \/ [\d.]+/, ''));
        for (const behind of COLOR_TOKENS.filter((c) => c !== 'scrim')) {
          const plain = over(srgb(color[behind]), srgb(color.background), frosted ? SHAPE : 1);
          // the page as it is, and dimmed by the phone's menu, when it's opened over that
          for (const page of [plain, over(scrimInk, plain, scrim)]) {
            const glass = over(srgb(color.card), page, veil);
            // with no milk over it and with the most; plain, and under the pointer
            for (const milky of frosted ? [glass, over(srgb(color['brand-milk']), glass, haze)] : [glass]) {
              for (const surface of [milky, over(srgb(color.foreground), milky, tint)]) {
                for (const [ink, some] of inks) {
                  const ratio = contrast(srgb(mix(color[ink], color.foreground, some)), surface);
                  if (ratio < textMinimum(theme))
                    failures.push(
                      `${theme.id} ${name}: ${ink} over ${behind} is ${ratio.toFixed(2)}:1 (needs ${String(textMinimum(theme))})`,
                    );
                }
              }
            }
          }
        }
      }
    }
    assert.deepEqual(failures, []);
  });

test('milk glass: opaque for anyone who asks for less transparency or more contrast, and where it can’t blur', () => {
  const opaque = /\.mf-glass::before,[^{]*\.mf-glance-head,[^{]*\{\s*background(?:-color)?: var\(--card\);/;
  const blocks = css.split(/\n(?=@)/);
  const asked = blocks.find((b) =>
    b.startsWith('@media (prefers-reduced-transparency: reduce), (prefers-contrast: more), (forced-colors: active)'),
  );
  assert.match(asked ?? '', opaque);
  assert.match(asked ?? '', /backdrop-filter: none/);
  assert.match(blocks.find((b) => b.startsWith('@supports not')) ?? '', opaque);
});
