/** A motion token's length in ms (0 under reduced motion, where the theme's CSS sets them to 0). */
export function motionMs(name: 'fast' | 'base' | 'slow'): number {
  const v = getComputedStyle(document.documentElement).getPropertyValue(`--mf-duration-${name}`).trim();
  const n = Number.parseFloat(v);
  if (!Number.isFinite(n)) return 0;
  return v.endsWith('ms') ? n : v.endsWith('s') ? n * 1000 : n;
}
export function easing(): string {
  const v = getComputedStyle(document.documentElement).getPropertyValue('--mf-ease-standard').trim();
  return v === '' ? 'ease' : v;
}
