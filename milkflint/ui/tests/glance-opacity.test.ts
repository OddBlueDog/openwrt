// MilkGlance's opacity as this browser kept it: whatever is there, the glass is never clearer than 95%.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type * as opacity from '@/components/layout/glance/opacity';

type Opacity = typeof opacity;

test('MilkGlance opacity: a kept value is held to its limits, and anything else is the glass as it comes', async () => {
  const before = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  try {
    for (const [i, [kept, expected]] of (
      [
        [null, undefined],
        ['"40"', undefined],
        ['{', undefined],
        ['40', 40],
        ['0', 5],
        ['-300', 5],
        ['4.9', 5],
        ['900', 100],
      ] as const
    ).entries()) {
      Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => kept } });
      const { glassOpacity, glassStyle } = (await import(`../src/components/layout/glance/opacity.ts?${String(i)}`)) as Opacity;
      assert.equal(glassOpacity.get(), expected, `kept ${String(kept)}`);
      assert.deepEqual(glassStyle(glassOpacity.get()), expected === undefined ? undefined : { '--glance-opacity': expected });
    }
  } finally {
    if (before) Object.defineProperty(globalThis, 'localStorage', before);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  }
});

test('MilkGlance frost: only a kept "off" turns it off', async () => {
  const before = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  try {
    for (const [i, [kept, expected]] of (
      [
        [null, true],
        ['true', true],
        ['false', false],
        ['0', true],
        ['{', true],
      ] as const
    ).entries()) {
      Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => kept } });
      const { glassFrost } = (await import(`../src/components/layout/glance/opacity.ts?frost${String(i)}`)) as Opacity;
      assert.equal(glassFrost.get(), expected, `kept ${String(kept)}`);
    }
  } finally {
    if (before) Object.defineProperty(globalThis, 'localStorage', before);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  }
});
