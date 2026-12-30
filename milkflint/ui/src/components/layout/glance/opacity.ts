// How see-through MilkGlance is, and whether it's frosted: each browser's own choice.
import type { CSSProperties } from 'react';
import { storedValue } from '@/lib/stored';

/** At most 95% see-through: with less than this it's no longer a surface to read on. */
export const CLEAREST = 5;
export const SOLID = 100;

/** In percent; undefined is the glass as it comes, which differs between light and dark (glass.css). */
export const glassOpacity = storedValue<number | undefined>(
  'milkflint.glance-opacity',
  (raw) => (typeof raw === 'number' && Number.isFinite(raw) ? Math.min(SOLID, Math.max(CLEAREST, Math.round(raw))) : undefined),
  () => undefined,
);

/** Frosted glass blurs what's behind it; without the frost it's seen sharp. */
export const glassFrost = storedValue(
  'milkflint.glance-frost',
  (raw) => raw !== false,
  () => true,
);

/** The opacity as glass.css takes it. */
export const glassStyle = (opacity: number | undefined): CSSProperties | undefined =>
  opacity === undefined ? undefined : ({ '--glance-opacity': opacity } as CSSProperties);
